//! Initialization helpers for the MCP server.
//!
//! Contains startup sequence functions for creating AppState
//! and seeding default memory blocks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::error::OpenkbError;
use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

use super::state::AppState;

/// Seed default memory blocks if they don't exist.
pub fn seed_default_blocks(store: &MemoryBlockStore) {
    if store.get_block("a2a_queue").ok().flatten().is_none() {
        let block = MemoryBlock {
            label: "a2a_queue".to_string(),
            content: "[]".to_string(),
            scope: "global".to_string(),
            description: "A2A 에이전트 간 통신 큐".to_string(),
            ..Default::default()
        };
        let _ = store.set_block(&block);
    }
}

/// Migrate cache directory from old name to new.
pub fn migrate_cache_dir(old_path: &Path, new_path: &Path) {
    if old_path.is_dir() && !new_path.exists() {
        if std::fs::rename(old_path, new_path).is_err() {
            // Cross-device fallback: just log, don't fail
            eprintln!(
                "[openkb] Could not migrate cache dir: {} → {}",
                old_path.display(),
                new_path.display()
            );
        } else {
            eprintln!(
                "[openkb] Migrated cache: {} → {}",
                old_path.display(),
                new_path.display()
            );
        }
    } else if old_path.is_dir() && new_path.is_dir() {
        eprintln!(
            "[openkb] Both old ({}) and new ({}) cache dirs exist. Using new.",
            old_path.display(),
            new_path.display()
        );
    }
}

/// Initialize the full server state from config.
///
/// Performs the startup sequence:
/// 1. Detect project name
/// 2. Migrate cache dir
/// 3. Create cache dir
/// 4. Init MemoryBlockStore
/// 5. Seed default blocks
/// 6. Create AppState
pub fn init_app_state(config: Config) -> std::result::Result<Arc<AppState>, OpenkbError> {
    // Migrate old cache dir
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let old_cache = PathBuf::from(&home).join(".cache/opencode-mcp-memory");
    let new_cache = PathBuf::from(&home).join(".cache/openkb");
    migrate_cache_dir(&old_cache, &new_cache);

    // Ensure cache dir exists
    std::fs::create_dir_all(&config.cache_dir)?;

    // Init memory store
    let memory_db = config.cache_dir.join("memory.sqlite");
    let mut memory_store = MemoryBlockStore::new(&memory_db)?;
    memory_store.configure_limits(
        config.memory_max_entries,
        config.memory_max_bytes,
        config.memory_purge_grace_days,
    );
    seed_default_blocks(&memory_store);

    // Init event store
    let event_db = config.cache_dir.join("event_log.sqlite");
    let event_store = crate::event_log::EventStore::open(&event_db)
        .map_err(|e| OpenkbError::MemoryBlock(e.to_string()))?;

    // Init handle store
    let handle_store = Arc::new(crate::ctx_fetch::InMemoryHandleStore::new());

    let doc_db = open_doc_db(&config.db_path, &config.embedding_model);
    let mut state = AppState::with_stores(config, memory_store, event_store, handle_store);
    if let Some(conn) = doc_db {
        state = state.with_doc_db(conn);
    }
    Ok(Arc::new(state))
}

/// Open the document index DB and ensure FTS5 + vector tables exist.
pub fn open_doc_db(db_path: &Path, embedding_model: &str) -> Option<rusqlite::Connection> {
    if let Some(parent) = db_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = rusqlite::Connection::open(db_path).ok()?;
    if let Err(e) = conn.busy_timeout(std::time::Duration::from_secs(30)) {
        eprintln!("[openkb] doc db busy_timeout failed: {e}");
        return None;
    }
    let mut fts = crate::fts5::FTS5Search::new("").ok()?;
    if let Err(e) = fts.init_tables(&conn) {
        eprintln!("[openkb] FTS5 init failed: {e}");
        return None;
    }
    let vectors = crate::vector_store::VectorStore::new(embedding_model);
    if let Err(e) = vectors.init_tables(&conn) {
        eprintln!("[openkb] vector table init failed: {e}");
        return None;
    }
    let _ = conn.busy_timeout(std::time::Duration::from_secs(30));
    Some(conn)
}

/// Exclusive file lock guard for background index/embedding backfill.
pub struct BackfillLeader {
    _file: std::fs::File,
}

pub fn try_acquire_backfill_leader(cache_dir: &Path) -> Option<BackfillLeader> {
    std::fs::create_dir_all(cache_dir).ok()?;
    let file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(cache_dir.join("backfill.lock"))
        .ok()?;
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Some(BackfillLeader { _file: file })
    } else {
        None
    }
}

pub fn delete_docs_from_db(
    conn: &rusqlite::Connection,
    embedding_model: &str,
    doc_ids: &[String],
) -> crate::error::Result<()> {
    let fts = crate::fts5::FTS5Search::new("")?;
    let vectors = crate::vector_store::VectorStore::new(embedding_model);
    for id in doc_ids {
        fts.delete(conn, id)?;
        vectors.remove(conn, id)?;
    }
    Ok(())
}

pub fn fts_backfill_blocking(conn: &rusqlite::Connection, docs: &[crate::types::Document]) {
    let Ok(fts) = crate::fts5::FTS5Search::new("") else {
        return;
    };
    let mut failed = 0usize;
    for doc in docs {
        let mut ok = false;
        for attempt in 0..3 {
            match fts.upsert(
                conn,
                &doc.id,
                &doc.content,
                &doc.path,
                doc.modified_at,
                &doc.content_type,
            ) {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) => {
                    if attempt == 2 {
                        eprintln!("[openkb] FTS5 upsert failed for {}: {e}", doc.id);
                    } else {
                        std::thread::sleep(Duration::from_millis(150));
                    }
                }
            }
        }
        if !ok {
            failed += 1;
            if failed >= 3 {
                eprintln!("[openkb] FTS5 backfill stopped after 3 failures");
                break;
            }
        }
    }
}

async fn boot_index_core(state: Arc<AppState>, write_fts: bool, sync_graph: bool) -> usize {
    let search_root = state.config.search_root.clone();
    let vfs_root = state.config.vfs_root.clone();
    let db = state.doc_db.clone();
    let start = Instant::now();
    let search_root_display = search_root.display().to_string();
    let embedding_model = state.config.embedding_model.clone();

    let result = match tokio::task::spawn_blocking(move || {
        let mut docs = crate::indexer::FileIndexer::new(search_root).index();
        for vfs_doc in crate::indexer::index_vfs_resources(&vfs_root) {
            if let Some(existing) = docs.iter_mut().find(|d| d.id == vfs_doc.id) {
                *existing = vfs_doc;
            } else {
                docs.push(vfs_doc);
            }
        }
        if write_fts {
            if let Some(db) = db {
                let conn = db.blocking_lock();
                let keep: std::collections::HashSet<&str> =
                    docs.iter().map(|d| d.id.as_str()).collect();
                let stale: Vec<String> = conn
                    .prepare("SELECT id FROM documents")
                    .and_then(|mut stmt| {
                        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
                        Ok(rows.filter_map(|r| r.ok()).collect())
                    })
                    .map(|ids: Vec<String>| {
                        ids.into_iter()
                            .filter(|id| !keep.contains(id.as_str()))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Err(e) = delete_docs_from_db(&conn, &embedding_model, &stale) {
                    eprintln!("[openkb] stale document delete failed: {e}");
                }
                fts_backfill_blocking(&conn, &docs);
            }
        }
        let mut doc_map = HashMap::new();
        let mut bm25 = crate::bm25::BM25Search::new();
        for doc in &docs {
            let tokens = crate::tokenizer::tokenize(&doc.content);
            bm25.add_document(&doc.id, &tokens);
            doc_map.insert(doc.id.clone(), doc.clone());
        }
        (doc_map, bm25, docs.len(), docs)
    })
    .await
    {
        Ok(result) => result,
        Err(e) => {
            eprintln!("[openkb] document indexing failed: {e}");
            return 0;
        }
    };

    let (doc_map, bm25, doc_count, docs) = result;
    if sync_graph {
        if let Err(e) = state
            .memory_store
            .lock()
            .await
            .sync_document_graph(&docs, true)
        {
            eprintln!("[openkb] document graph sync failed: {e}");
        }
    }
    *state.documents.lock().await = doc_map;
    *state.bm25_index.lock().await = bm25;
    state.indexing_complete.store(true, Ordering::Release);
    state.bm25_ready.store(true, Ordering::Release);
    eprintln!(
        "[openkb] Indexed {doc_count} documents from {search_root_display} in {:?}",
        start.elapsed()
    );
    doc_count
}

/// Perform boot-time document indexing and BM25 + FTS5 index construction.
pub async fn boot_index(state: Arc<AppState>) {
    let leader = try_acquire_backfill_leader(&state.config.cache_dir);
    let is_leader = leader.is_some();
    boot_index_core(state, is_leader, is_leader).await;
}

/// Index documents in memory without writing the shared document DB.
/// Short-lived CLI processes use this: their `SEARCH_ROOT` defaults to the
/// shell cwd, which must not leak into the index the daemon serves.
pub async fn boot_index_readonly(state: Arc<AppState>) {
    boot_index_core(state, false, false).await;
}

/// Load indexed documents from the document DB into memory (shared daemon index).
pub async fn load_docs_from_db(state: Arc<AppState>) -> bool {
    let Some(db) = state.doc_db.clone() else {
        return false;
    };
    let vfs_root = state.config.vfs_root.clone();
    let start = Instant::now();
    let result = tokio::task::spawn_blocking(move || {
        let mut docs: Vec<crate::types::Document> = {
            let conn = db.blocking_lock();
            let Ok(mut stmt) = conn.prepare(
                "SELECT id, content, path, indexed_at, modified_at, content_type FROM documents",
            ) else {
                return None;
            };
            let rows = stmt
                .query_map([], |row| {
                    Ok(crate::types::Document {
                        id: row.get(0)?,
                        content: row.get(1)?,
                        path: row.get(2)?,
                        indexed_at: row.get(3)?,
                        modified_at: row.get(4)?,
                        content_type: row.get(5)?,
                        freshness_bucket: String::new(),
                        retention_signal: String::new(),
                        parent_id: None,
                    })
                })
                .ok()?;
            rows.filter_map(|r| r.ok()).collect()
        };
        if docs.is_empty() {
            return None;
        }
        for vfs_doc in crate::indexer::index_vfs_resources(&vfs_root) {
            if let Some(existing) = docs.iter_mut().find(|d| d.id == vfs_doc.id) {
                *existing = vfs_doc;
            } else {
                docs.push(vfs_doc);
            }
        }
        let mut doc_map = HashMap::new();
        let mut bm25 = crate::bm25::BM25Search::new();
        for doc in &docs {
            let tokens = crate::tokenizer::tokenize(&doc.content);
            bm25.add_document(&doc.id, &tokens);
            doc_map.insert(doc.id.clone(), doc.clone());
        }
        Some((doc_map, bm25, docs.len(), docs))
    })
    .await
    .ok()
    .flatten();
    let Some((doc_map, bm25, count, docs)) = result else {
        return false;
    };
    if let Err(e) = state
        .memory_store
        .lock()
        .await
        .sync_document_graph(&docs, true)
    {
        eprintln!("[openkb] document graph sync failed: {e}");
    }
    *state.documents.lock().await = doc_map;
    *state.bm25_index.lock().await = bm25;
    state.indexing_complete.store(true, Ordering::Release);
    state.bm25_ready.store(true, Ordering::Release);
    eprintln!(
        "[openkb] Loaded {count} documents from index db in {:?}",
        start.elapsed()
    );
    true
}

/// Background index/embedding backfill: only one leader process performs writes.
pub async fn background_backfill(state: Arc<AppState>, prefer_db: bool) {
    let leader = try_acquire_backfill_leader(&state.config.cache_dir);
    if leader.is_some() {
        if prefer_db {
            if !load_docs_from_db(state.clone()).await {
                boot_index_core(state.clone(), true, true).await;
            }
            let _ = sync_vfs_index(&state.config).await;
        } else {
            boot_index_core(state.clone(), true, true).await;
        }
        index_embeddings(state).await;
    } else if !load_docs_from_db(state.clone()).await {
        boot_index_core(state.clone(), false, false).await;
    }
}

/// Result of an incremental VFS sync.
pub struct VfsSyncOutcome {
    pub total: usize,
    pub changed: Vec<crate::types::Document>,
    pub stale: Vec<String>,
}

/// Sync changed VFS resource documents into FTS5/vector/graph (best-effort).
async fn sync_vfs_index_details(config: &Config) -> anyhow::Result<VfsSyncOutcome> {
    let metas = crate::indexer::scan_vfs_resource_metadata(&config.vfs_root);
    let Some(conn) = open_doc_db(&config.db_path, &config.embedding_model) else {
        return Ok(VfsSyncOutcome {
            total: metas.len(),
            changed: Vec::new(),
            stale: Vec::new(),
        });
    };
    let keep: std::collections::HashSet<&str> = metas.iter().map(|m| m.id.as_str()).collect();
    let resource_root = config.vfs_root.join("resources");
    let existing: Vec<(String, String, i64, String)> = conn
        .prepare("SELECT id, path, modified_at, content_type FROM documents")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
        .unwrap_or_default();
    let metadata: std::collections::HashMap<String, (String, i64, String)> = existing
        .iter()
        .map(|(id, path, modified, content_type)| {
            (id.clone(), (path.clone(), *modified, content_type.clone()))
        })
        .collect();
    let stale: Vec<String> = existing
        .into_iter()
        .filter(|(id, path, _, _)| {
            std::path::Path::new(path).starts_with(&resource_root) && !keep.contains(id.as_str())
        })
        .map(|(id, _, _, _)| id)
        .collect();
    let changed_metas: Vec<_> = metas
        .iter()
        .filter(|meta| {
            metadata
                .get(&meta.id)
                .map(|(path, modified, content_type)| {
                    path != &meta.path
                        || *modified != meta.modified_at
                        || content_type != &meta.content_type
                })
                .unwrap_or(true)
        })
        .collect();
    let changed: Vec<crate::types::Document> = changed_metas
        .iter()
        .filter_map(|meta| crate::indexer::load_vfs_resource_document(meta))
        .collect();
    let total = metas.len();
    if stale.is_empty() && changed.is_empty() {
        return Ok(VfsSyncOutcome {
            total,
            changed,
            stale,
        });
    }
    if !stale.is_empty() {
        if let Err(e) = delete_docs_from_db(&conn, &config.embedding_model, &stale) {
            eprintln!("[openkb] stale VFS document delete failed: {e}");
        }
    }
    fts_backfill_blocking(&conn, &changed);
    if let Ok(store) =
        crate::memory_blocks::MemoryBlockStore::new(&config.cache_dir.join("memory.sqlite"))
    {
        if !stale.is_empty() {
            if let Err(e) = store.remove_document_graph_nodes(&stale) {
                eprintln!("[openkb] stale VFS graph delete failed: {e}");
            }
        }
        if !changed.is_empty() {
            if let Err(e) = store.sync_document_graph_changed(&changed) {
                eprintln!("[openkb] document graph sync failed: {e}");
            }
        }
    }
    let key = crate::config::resolve_api_key(&config.embedding_base_url);
    let client = crate::semantic::OllamaEmbeddingClient::new(
        &config.embedding_base_url,
        &config.embedding_model,
    )
    .with_api_key(key);
    let store = crate::vector_store::VectorStore::new(&config.embedding_model);
    let semantic = crate::semantic::SemanticSearch::new(client, store);
    let pairs: Vec<(String, String)> = changed
        .iter()
        .map(|d| (d.id.clone(), d.content.clone()))
        .collect();
    let pending = match semantic.pending_documents(&conn, &pairs) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[openkb] embedding cache check failed: {e}");
            return Ok(VfsSyncOutcome { total, changed: changed.clone(), stale: stale.clone() });
        }
    };
    for chunk in pending.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
        let texts: Vec<String> = chunk.iter().map(|(_, c)| c.clone()).collect();
        let embeddings = match semantic.embed_batch(texts).await {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[openkb] embeddings skipped (service unavailable): {e}");
                return Ok(VfsSyncOutcome { total, changed: changed.clone(), stale: stale.clone() });
            }
        };
        let items: Vec<(String, String, Vec<f32>)> = chunk
            .iter()
            .zip(embeddings)
            .filter(|(_, emb)| !emb.is_empty())
            .map(|((id, content), emb)| (id.clone(), content.clone(), emb))
            .collect();
        if !items.is_empty() {
            if let Err(e) = semantic.store_batch(&conn, &items) {
                eprintln!("[openkb] embedding store failed: {e}");
            }
        }
    }
    Ok(VfsSyncOutcome {
        total,
        changed,
        stale,
    })
}



/// Sync VFS resource documents into the FTS5/vector index (best-effort embeddings).
pub async fn sync_vfs_index(config: &Config) -> anyhow::Result<usize> {
    let outcome = sync_vfs_index_details(config).await?;
    // Embeddings are handled by the caller/sync bundle in the async path below.
    Ok(outcome.total)
}


/// Sync VFS resource documents into the database index and refresh the
/// daemon's in-memory document map and BM25 index incrementally.
pub async fn sync_vfs_bundle(state: Arc<AppState>) -> anyhow::Result<usize> {
    let outcome = sync_vfs_index_details(&state.config).await?;
    if !outcome.stale.is_empty() || !outcome.changed.is_empty() {
        {
            let mut bm25 = state.bm25_index.lock().await;
            for id in &outcome.stale {
                bm25.remove_document(id);
            }
            for doc in &outcome.changed {
                let tokens = crate::tokenizer::tokenize(&doc.content);
                bm25.add_document(&doc.id, &tokens);
            }
        }
        {
            let mut doc_map = state.documents.lock().await;
            for id in outcome.stale {
                doc_map.remove(&id);
            }
            for doc in outcome.changed {
                doc_map.insert(doc.id.clone(), doc);
            }
        }
    }
    state.bm25_ready.store(true, Ordering::Release);
    Ok(outcome.total)
}

/// Embed indexed documents into the vector cache (best-effort; degrades gracefully).
pub async fn index_embeddings(state: Arc<AppState>) {
    let Some(db) = state.doc_db.clone() else {
        return;
    };
    let docs: Vec<(String, String)> = {
        let map = state.documents.lock().await;
        map.values()
            .map(|d| (d.id.clone(), d.content.clone()))
            .collect()
    };
    if docs.is_empty() {
        return;
    }
    let model = state.config.embedding_model.clone();
    let key = crate::config::resolve_api_key(&state.config.embedding_base_url);
    let client =
        crate::semantic::OllamaEmbeddingClient::new(&state.config.embedding_base_url, &model)
            .with_api_key(key);
    let store = crate::vector_store::VectorStore::new(&model);
    let semantic = crate::semantic::SemanticSearch::new(client, store);
    let pending = {
        let db = db.clone();
        let docs = docs.clone();
        let store = crate::vector_store::VectorStore::new(&model);
        tokio::task::spawn_blocking(move || {
            let conn = db.blocking_lock();
            crate::semantic::pending_documents_with_store(&store, &conn, &docs).ok()
        })
        .await
        .ok()
        .flatten()
    };
    let Some(pending) = pending else {
        eprintln!("[openkb] Embedding cache check failed");
        return;
    };
    let budget_secs = std::env::var("OPENKB_EMBED_BACKFILL_BUDGET_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(60);
    let started = Instant::now();
    let mut indexed = 0usize;
    for chunk in pending.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
        if started.elapsed() >= Duration::from_secs(budget_secs) {
            eprintln!(
                "[openkb] embedding backfill paused at time budget ({budget_secs}s, {indexed} embedded)"
            );
            return;
        }
        let texts: Vec<String> = chunk.iter().map(|(_, c)| c.clone()).collect();
        let embeddings = match semantic.embed_batch(texts).await {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[openkb] Embedding skipped (service unavailable): {e}");
                return;
            }
        };
        let items: Vec<(String, String, Vec<f32>)> = chunk
            .iter()
            .zip(embeddings)
            .filter(|(_, emb)| !emb.is_empty())
            .map(|((id, content), emb)| (id.clone(), content.clone(), emb))
            .collect();
        if items.is_empty() {
            continue;
        }
        let db = db.clone();
        let model = model.clone();
        let items_for_store = items.clone();
        let store_result = tokio::task::spawn_blocking(move || {
            let store = crate::vector_store::VectorStore::new(&model);
            let conn = db.blocking_lock();
            store.store_batch(&conn, &items_for_store)
        })
        .await;
        match store_result {
            Ok(Ok(())) => indexed += items.len(),
            Ok(Err(e)) => {
                eprintln!("[openkb] Embedding store failed: {e}");
                return;
            }
            Err(_) => return,
        }
    }
    eprintln!("[openkb] Embedded {indexed} documents");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn test_config(dir: &Path) -> Config {
        Config {
            search_root: dir.to_path_buf(),
            db_path: dir.join("index.sqlite"),
            cache_dir: dir.to_path_buf(),
            vfs_root: dir.join("vfs"),
            embedding_model: "test-model".to_string(),
            embedding_base_url: "http://localhost:11434/v1".to_string(),
            rerank_base_url: "http://localhost:11434/v1".to_string(),
            rerank_model: "test-rerank".to_string(),
            query_expansion_base_url: "http://localhost:11434/v1".to_string(),
            query_expansion_model: "test-expand".to_string(),
            query_expansion_enabled: false,
            use_reranker: true,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        }
    }

    #[tokio::test]
    async fn boot_index_sets_flags_and_indexes_documents() {
        let dir = tempfile::TempDir::new().unwrap();
        // Create test files
        std::fs::write(dir.path().join("hello.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("readme.md"), "# Hello World").unwrap();

        let config = test_config(dir.path());
        let store = MemoryBlockStore::in_memory().unwrap();
        let state = Arc::new(AppState::new(config, store));

        // Before boot_index: flags are false, no documents
        assert!(!state.indexing_complete.load(Ordering::Acquire));
        assert!(!state.bm25_ready.load(Ordering::Acquire));
        assert!(state.documents.lock().await.is_empty());

        // Run boot_index
        boot_index(state.clone()).await;

        // After boot_index: flags are true, documents are indexed
        assert!(state.indexing_complete.load(Ordering::Acquire));
        assert!(state.bm25_ready.load(Ordering::Acquire));

        let docs = state.documents.lock().await;
        assert_eq!(docs.len(), 2);

        // BM25 index should have documents
        let bm25 = state.bm25_index.lock().await;
        let results = bm25.search(&[String::from("hello")], 5);
        assert!(
            !results.is_empty(),
            "BM25 should find 'hello' in indexed docs"
        );
    }

    #[tokio::test]
    async fn boot_index_handles_empty_directory() {
        let dir = tempfile::TempDir::new().unwrap();

        let config = test_config(dir.path());
        let store = MemoryBlockStore::in_memory().unwrap();
        let state = Arc::new(AppState::new(config, store));

        boot_index(state.clone()).await;

        assert!(state.indexing_complete.load(Ordering::Acquire));
        assert!(state.bm25_ready.load(Ordering::Acquire));
        assert!(state.documents.lock().await.is_empty());
    }

    #[tokio::test]
    async fn boot_index_includes_vfs_resources() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let resource_dir = config.vfs_root.join("resources");
        std::fs::create_dir_all(&resource_dir).unwrap();
        std::fs::write(resource_dir.join("note.md"), "vfs unique_token here").unwrap();
        let state = Arc::new(AppState::new(
            config,
            MemoryBlockStore::in_memory().unwrap(),
        ));
        boot_index(state.clone()).await;
        let docs = state.documents.lock().await;
        assert!(docs
            .values()
            .any(|d| d.content.contains("vfs unique_token")));
        let doc_id = docs
            .values()
            .find(|d| d.content.contains("vfs unique_token"))
            .unwrap()
            .id
            .clone();
        drop(docs);
        assert!(state
            .memory_store
            .lock()
            .await
            .doc_node_exists(&doc_id)
            .unwrap());
        let bm25 = state.bm25_index.lock().await;
        let results = bm25.search(&["unique_token".to_string()], 5);
        assert!(!results.is_empty());
    }

    #[tokio::test]
    async fn sync_vfs_index_updates_fts5() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut config = test_config(dir.path());
        config.embedding_base_url = "http://127.0.0.1:1/v1".to_string();
        let resource_dir = config.vfs_root.join("resources");
        std::fs::create_dir_all(&resource_dir).unwrap();
        std::fs::write(resource_dir.join("a.md"), "synced unique_term").unwrap();
        let n = sync_vfs_index(&config).await.unwrap();
        assert_eq!(n, 1);
        let conn = rusqlite::Connection::open(&config.db_path).unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
        let fts = crate::fts5::FTS5Search::new("").unwrap();
        let results = fts.search(&conn, "unique_term", 5).unwrap();
        assert!(!results.is_empty(), "fts results empty");
        let doc_id = crate::indexer::index_vfs_resources(&config.vfs_root)
            .remove(0)
            .id;
        let store =
            crate::memory_blocks::MemoryBlockStore::new(&config.cache_dir.join("memory.sqlite"))
                .unwrap();
        assert!(store.doc_node_exists(&doc_id).unwrap());
    }

    #[test]
    fn backfill_leader_is_exclusive() {
        let dir = tempfile::TempDir::new().unwrap();
        let first = try_acquire_backfill_leader(dir.path());
        assert!(first.is_some());
        let second = try_acquire_backfill_leader(dir.path());
        assert!(second.is_none());
        drop(first);
        let third = try_acquire_backfill_leader(dir.path());
        assert!(third.is_some());
    }

    #[tokio::test]
    async fn load_docs_from_db_hydrates_index() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let conn = open_doc_db(&config.db_path, &config.embedding_model).unwrap();
        let fts = crate::fts5::FTS5Search::new("").unwrap();
        fts.upsert(
            &conn,
            "dbdoc",
            "database hydrated content",
            "/tmp/x.md",
            0,
            "prose",
        )
        .unwrap();
        drop(conn);
        let state = Arc::new(
            AppState::new(config.clone(), MemoryBlockStore::in_memory().unwrap())
                .with_doc_db(open_doc_db(&config.db_path, &config.embedding_model).unwrap()),
        );
        assert!(load_docs_from_db(state.clone()).await);
        assert!(state.indexing_complete.load(Ordering::Acquire));
        let docs = state.documents.lock().await;
        assert!(docs.contains_key("dbdoc"));
        let bm25 = state.bm25_index.lock().await;
        assert!(!bm25.search(&["hydrated".to_string()], 5).is_empty());
    }

    #[tokio::test]
    async fn background_backfill_skips_writes_when_not_leader() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        std::fs::write(dir.path().join("a.md"), "hello leader test").unwrap();
        let store = MemoryBlockStore::in_memory().unwrap();
        let state = Arc::new(AppState::new(config.clone(), store));
        let _leader = try_acquire_backfill_leader(&config.cache_dir).unwrap();
        background_backfill(state.clone(), false).await;
        assert!(state.indexing_complete.load(Ordering::Acquire));
        assert!(state
            .documents
            .lock()
            .await
            .values()
            .any(|d| d.content.contains("hello")));
    }
}
