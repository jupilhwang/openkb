//! System tool handlers.
//!
//! Implements the `memory_system` tool functionality.

use std::sync::atomic::Ordering;

use crate::indexer::FileIndexer;
use crate::memory_blocks::MemoryBlock;
use crate::onboarding;
use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};

use super::super::format::status;
use super::super::params::SystemParams;
use super::super::McpServer;

impl McpServer {
    /// Handle the memory_system tool.
    pub async fn handle_system(&self, params: SystemParams) -> String {
        match params.action.as_str() {
            "index" => self.system_index(params).await,
            "onboarding" => self.system_onboarding(params).await,
            "check_onboarding" => self.system_check_onboarding().await,
            "maintenance" => self.system_maintenance().await,
            "status" => self.system_status().await,
            other => status(
                "❌",
                "Error",
                &format!(
                    "invalid action: '{other}'. Use 'index', 'onboarding', \
                     'check_onboarding', 'maintenance', or 'status'"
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

        // Index the directory using the canonical path
        let indexer = FileIndexer::new(canonical.clone());
        let docs = indexer.index();
        let doc_count = docs.len();

        // Store documents
        let mut doc_map = self.state.documents.lock().await;
        for doc in docs {
            doc_map.insert(doc.id.clone(), doc);
        }

        status(
            "✅",
            "Indexed",
            &format!("directory '{}' ({doc_count} documents)", canonical.display()),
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
            Ok(Some(_)) => {
                status("✅", "Onboarding complete", "project-overview block exists")
            }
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
                        status("✅", "Maintenance complete", &format!("{consolidation} | {health}"))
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
}
