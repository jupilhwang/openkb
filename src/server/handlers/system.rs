//! System tool handlers.
//!
//! Implements the `system` tool functionality including actions merged from ctx_meta.

use std::sync::atomic::Ordering;

use crate::ctx_meta::{self, CompressRequest};
use crate::indexer::FileIndexer;
use crate::memory_blocks::MemoryBlock;
use crate::onboarding;
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

use super::super::format::status;
use super::super::params::SystemParams;
use super::super::McpServer;

impl McpServer {
    /// Handle the system tool.
    pub async fn handle_system(&self, params: SystemParams) -> String {
        match params.action.as_str() {
            "index" => self.system_index(params).await,
            "onboarding" => self.system_onboarding(params).await,
            "check_onboarding" => self.system_check_onboarding().await,
            "maintenance" => self.system_maintenance().await,
            "status" => self.system_status().await,
            "compress" => self.system_compress(params).await,
            "doctor" => self.system_doctor().await,
            "stats" => self.system_stats().await,
            other => status(
                "❌",
                "Error",
                &format!(
                    "invalid action: '{other}'. Use 'index', 'onboarding', \
                     'check_onboarding', 'maintenance', 'status', 'compress', \
                     'doctor', or 'stats'"
                ),
            ),
        }
    }

    async fn system_index(&self, params: SystemParams) -> String {
        let path = match &params.path {
            Some(p) if !p.is_empty() => p,
            _ => return status("❌", "Error", "path is required for 'index' action"),
        };

        // Security: Canonicalize path to resolve symlinks and ".." components
        let canonical = match std::fs::canonicalize(path) {
            Ok(p) => p,
            Err(_) => return status("❌", "Error", "invalid or inaccessible path"),
        };

        if !canonical.is_dir() {
            return status("❌", "Error", "path is not a directory");
        }

        // Security: Validate path is within allowed scope (search_root)
        let allowed_root = &self.state.config.search_root;
        let allowed_canonical = match std::fs::canonicalize(allowed_root) {
            Ok(p) => p,
            Err(_) => {
                // If search_root can't be canonicalized, use it as-is
                allowed_root.clone()
            }
        };

        if !canonical.starts_with(&allowed_canonical) {
            return status("❌", "Error", "path is outside allowed scope");
        }

        if !self.state.indexing_complete.load(Ordering::Relaxed) {
            return status(
                "⏳",
                "Indexing",
                "initial indexing still in progress, please try again shortly",
            );
        }

        // Prevent concurrent reindex calls
        if self
            .state
            .indexing_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return status(
                "⏳",
                "Indexing",
                "indexing already in progress, please try again shortly",
            );
        }

        // Mark BM25 as stale before reindex
        self.state.bm25_ready.store(false, Ordering::Release);

        // Index the directory on a blocking thread
        let canonical_clone = canonical.clone();
        let start = std::time::Instant::now();
        let docs =
            match tokio::task::spawn_blocking(move || FileIndexer::new(canonical_clone).index())
                .await
            {
                Ok(docs) => docs,
                Err(e) => {
                    self.state
                        .indexing_in_progress
                        .store(false, Ordering::Release);
                    eprintln!("[openkb] Reindex spawn_blocking failed: {e}");
                    return status("❌", "Error", "indexing task failed unexpectedly");
                }
            };

        let doc_count = docs.len();
        let keep: std::collections::HashSet<&str> = docs.iter().map(|d| d.id.as_str()).collect();
        let stale: Vec<String> = self
            .state
            .documents
            .lock()
            .await
            .values()
            .filter(|d| {
                std::path::Path::new(&d.path).starts_with(&canonical)
                    && !keep.contains(d.id.as_str())
            })
            .map(|d| d.id.clone())
            .collect();

        if let Some(db) = self.state.doc_db.clone() {
            let conn = db.lock().await;
            if let Err(e) = crate::server::delete_docs_from_db(
                &conn,
                &self.state.config.embedding_model,
                &stale,
            ) {
                eprintln!("[openkb] stale document delete failed: {e}");
            }
            crate::server::fts_backfill_blocking(&conn, &docs);
        }
        {
            let store = self.state.memory_store.lock().await;
            if let Err(e) = store.remove_document_graph_nodes(&stale) {
                eprintln!("[openkb] stale graph delete failed: {e}");
            }
            if let Err(e) = store.sync_document_graph(&docs, false) {
                eprintln!("[openkb] document graph sync failed: {e}");
            }
        }

        // Store documents and rebuild BM25 index
        {
            let mut doc_map = self.state.documents.lock().await;
            for id in &stale {
                doc_map.remove(id);
            }
            for doc in &docs {
                doc_map.insert(doc.id.clone(), doc.clone());
            }

            // Rebuild BM25 index from all current documents
            let mut bm25 = self.state.bm25_index.lock().await;
            *bm25 = crate::bm25::BM25Search::new();
            for (id, doc) in doc_map.iter() {
                let tokens = crate::tokenizer::tokenize(&doc.content);
                bm25.add_document(id, &tokens);
            }
        }
        crate::server::index_embeddings(self.state.clone()).await;

        // Invariant: bm25_ready=true iff bm25_index reflects current documents
        self.state.bm25_ready.store(true, Ordering::Release);
        self.state
            .indexing_in_progress
            .store(false, Ordering::Release);

        eprintln!(
            "[openkb] Reindexed {} documents in {:?}",
            doc_count,
            start.elapsed()
        );

        status(
            "✅",
            "Indexed",
            &format!(
                "directory '{}' ({doc_count} documents)",
                canonical.display()
            ),
        )
    }

    async fn system_onboarding(&self, _params: SystemParams) -> String {
        let root = &self.state.config.search_root;
        if !root.exists() {
            return status("❌", "Error", "search root not configured");
        }

        let info = onboarding::scan_project_structure(root);

        // Create onboarding memory blocks
        let overview_content = format!(
            "# Project Overview\n\
             **Name**: {}\n\
             **Type**: {}\n\
             **Key dirs**: {}\n\
             **Config files**: {}",
            info.name,
            info.project_type,
            info.key_dirs.join(", "),
            info.config_files.join(", ")
        );

        let store = self.state.memory_store.lock().await;
        let overview_block = MemoryBlock {
            label: "project-overview".to_string(),
            content: overview_content,
            scope: "project".to_string(),
            project: Some(self.state.project_name.clone()),
            description: "Auto-generated project overview from onboarding scan".to_string(),
            tags: vec!["onboarding".to_string(), "project".to_string()],
            ..Default::default()
        };
        let _ = store.set_block(&overview_block);

        status(
            "✅",
            "Onboarding complete",
            &format!(
                "project '{}' ({}, {} key dirs, {} config files)",
                info.name,
                info.project_type,
                info.key_dirs.len(),
                info.config_files.len()
            ),
        )
    }

    async fn system_check_onboarding(&self) -> String {
        let store = self.state.memory_store.lock().await;
        match store.get_block("project-overview") {
            Ok(Some(_)) => status("✅", "Onboarding complete", "project-overview block exists"),
            _ => status(
                "ℹ️",
                "Onboarding not performed yet",
                "run 'onboarding' to set up",
            ),
        }
    }

    async fn system_maintenance(&self) -> String {
        let store = self.state.memory_store.lock().await;
        match store.consolidate(
            CONSOLIDATION_DECAY_THRESHOLD,
            CONSOLIDATION_SIMILARITY_THRESHOLD,
            true,
        ) {
            Ok(result) => {
                let consolidation = format!(
                    "Consolidation: {} archived, {} purged, {} merged",
                    result.archived_count, result.purged_count, result.merge_count
                );
                match store.get_stats() {
                    Ok(stats) => {
                        let health = format!(
                            "Health: {}/{} active, capacity {}/{} entries, {}/{} bytes",
                            stats.active,
                            stats.total,
                            stats.capacity_entries_used,
                            stats.capacity_entries_max,
                            stats.capacity_bytes_used,
                            stats.capacity_bytes_max
                        );
                        status(
                            "✅",
                            "Maintenance complete",
                            &format!("{consolidation} | {health}"),
                        )
                    }
                    Err(e) => status(
                        "✅",
                        "Maintenance complete",
                        &format!("{consolidation} | Health check failed: {e}"),
                    ),
                }
            }
            Err(e) => status("❌", "Error", &format!("Consolidation failed: {e}")),
        }
    }

    pub(crate) async fn system_status(&self) -> String {
        let mut lines = vec![status("🔧", "Server Status", "")];
        lines.push(format!("**Project**: {}", self.state.project_name));
        lines.push(format!(
            "**Search root**: {}",
            self.state.config.search_root.display()
        ));
        lines.push(format!(
            "**Indexing complete**: {}",
            self.state.indexing_complete.load(Ordering::Relaxed)
        ));
        lines.push(format!(
            "**BM25 ready**: {}",
            self.state.bm25_ready.load(Ordering::Relaxed)
        ));

        let doc_count = self.state.documents.lock().await.len();
        lines.push(format!("**Documents indexed**: {doc_count}"));

        lines.join("\n")
    }

    // -----------------------------------------------------------------------
    // Actions merged from ctx_meta
    // -----------------------------------------------------------------------

    async fn system_compress(&self, params: SystemParams) -> String {
        let source = match params.source {
            Some(v) => v,
            None => {
                return "❌ 'source' is required for compress action.".to_string();
            }
        };

        let req = CompressRequest {
            source,
            max_chars: params.max_chars.map(|c| c as usize),
        };

        let origin = self.make_origin("system_compress");

        match ctx_meta::ctx_compress(req, origin) {
            Ok(envelope) => {
                let summary = &envelope.payload.summary;
                let data = envelope
                    .payload
                    .data
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| "[no data]".to_string());
                format!("✅ {summary}\n\n{data}")
            }
            Err(e) => format!("❌ compress error: {e}"),
        }
    }

    async fn system_doctor(&self) -> String {
        let event_store = match &self.state.event_store {
            Some(store) => store,
            None => {
                return "❌ doctor not configured: event store not initialized.".to_string();
            }
        };

        let origin = self.make_origin("system_doctor");
        let memory_store = self.state.memory_store.lock().await;
        let event_guard = event_store.lock().await;

        match ctx_meta::ctx_doctor(&*memory_store, &*event_guard, origin) {
            Ok(envelope) => {
                let summary = &envelope.payload.summary;
                let data = envelope
                    .payload
                    .data
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| "[no data]".to_string());
                format!("✅ {summary}\n\n{data}")
            }
            Err(e) => format!("❌ doctor error: {e}"),
        }
    }

    async fn system_stats(&self) -> String {
        let event_store = match &self.state.event_store {
            Some(store) => store,
            None => {
                return "❌ stats not configured: event store not initialized.".to_string();
            }
        };

        let origin = self.make_origin("system_stats");
        let memory_store = self.state.memory_store.lock().await;
        let event_guard = event_store.lock().await;

        match ctx_meta::ctx_stats(&*memory_store, &*event_guard, origin) {
            Ok(envelope) => {
                let summary = &envelope.payload.summary;
                let data = envelope
                    .payload
                    .data
                    .as_ref()
                    .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                    .unwrap_or_else(|| "[no data]".to_string());
                format!("✅ {summary}\n\n{data}")
            }
            Err(e) => format!("❌ stats error: {e}"),
        }
    }
}
