//! Initialization helpers for the MCP server.
//!
//! Contains startup sequence functions for creating AppState
//! and seeding default memory blocks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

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
    let memory_store = MemoryBlockStore::new(&memory_db)?;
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
    if let Err(e) = conn.busy_timeout(std::time::Duration::from_secs(5)) {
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
    Some(conn)
}

/// Perform boot-time document indexing and BM25 index construction.
///
/// This function is designed to be called from a background task (`tokio::spawn`).
/// It indexes all documents under `search_root`, stores them in `AppState.documents`,
/// builds the BM25 index, and sets the readiness flags.
///
/// Used by tests to validate the indexing logic. The actual boot wiring
/// is in `main.rs` (inlined in the `tokio::spawn` block).
/// Perform boot-time document indexing and BM25 + FTS5 index construction.
pub async fn boot_index(state: Arc<AppState>) {
    let search_root = state.config.search_root.clone();
    let search_root_display = search_root.display().to_string();
    let start = std::time::Instant::now();

    // Run file indexing (blocking I/O) on a blocking thread
    let mut docs = tokio::task::spawn_blocking(move || {
        crate::indexer::FileIndexer::new(search_root).index()
    })
    .await
    .unwrap_or_default();
    for vfs_doc in crate::indexer::index_vfs_resources(&state.config.vfs_root) {
        if let Some(existing) = docs.iter_mut().find(|d| d.id == vfs_doc.id) {
            *existing = vfs_doc;
        } else {
            docs.push(vfs_doc);
        }
    }

    let doc_count = docs.len();

    // Store documents and build BM25 index
    {
        let mut doc_map = state.documents.lock().await;
        let mut bm25 = state.bm25_index.lock().await;

        for doc in &docs {
            doc_map.insert(doc.id.clone(), doc.clone());
            let tokens = crate::tokenizer::tokenize(&doc.content);
            bm25.add_document(&doc.id, &tokens);
        }
    }

    // Populate FTS5 when a document DB is available
    if let Some(db) = &state.doc_db {
        let conn = db.lock().await;
        if let Ok(fts) = crate::fts5::FTS5Search::new("") {
            for doc in &docs {
                if let Err(e) = fts.upsert(
                    &conn,
                    &doc.id,
                    &doc.content,
                    &doc.path,
                    doc.modified_at,
                    &doc.content_type,
                ) {
                    eprintln!("[openkb] FTS5 upsert failed for {}: {e}", doc.id);
                    break;
                }
            }
        }
    }

    // Signal readiness
    state
        .indexing_complete
        .store(true, std::sync::atomic::Ordering::Release);
    state
        .bm25_ready
        .store(true, std::sync::atomic::Ordering::Release);

    eprintln!(
        "[openkb] Indexed {doc_count} documents from {search_root_display} in {:?}",
        start.elapsed()
    );
}

/// Sync VFS resource documents into the FTS5/vector index (best-effort embeddings).
pub async fn sync_vfs_index(config: &Config) -> anyhow::Result<usize> {
    let docs = crate::indexer::index_vfs_resources(&config.vfs_root);
    let Some(conn) = open_doc_db(&config.db_path, &config.embedding_model) else {
        return Ok(0);
    };
    let fts = crate::fts5::FTS5Search::new("")?;
    for doc in &docs {
        fts.upsert(
            &conn,
            &doc.id,
            &doc.content,
            &doc.path,
            doc.modified_at,
            &doc.content_type,
        )?;
    }
    let key = crate::config::resolve_api_key(&config.embedding_base_url);
    let client = crate::semantic::OllamaEmbeddingClient::new(
        &config.embedding_base_url,
        &config.embedding_model,
    )
    .with_api_key(key);
    let store = crate::vector_store::VectorStore::new(&config.embedding_model);
    let semantic = crate::semantic::SemanticSearch::new(client, store);
    let pairs: Vec<(String, String)> = docs
        .iter()
        .map(|d| (d.id.clone(), d.content.clone()))
        .collect();
    let pending = match semantic.pending_documents(&conn, &pairs) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[openkb] embedding cache check failed: {e}");
            return Ok(docs.len());
        }
    };
    for chunk in pending.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
        let texts: Vec<String> = chunk.iter().map(|(_, c)| c.clone()).collect();
        let embeddings = match semantic.embed_batch(texts).await {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[openkb] embeddings skipped (service unavailable): {e}");
                return Ok(docs.len());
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
    Ok(docs.len())
}

/// Embed indexed documents into the vector cache (best-effort; degrades gracefully).
pub async fn index_embeddings(state: Arc<AppState>) {
    let Some(db) = state.doc_db.clone() else {
        return;
    };
    let docs: Vec<(String, String)> = {
        let map = state.documents.lock().await;
        map.values().map(|d| (d.id.clone(), d.content.clone())).collect()
    };
    if docs.is_empty() {
        return;
    }
    let key = crate::config::resolve_api_key(&state.config.embedding_base_url);
    let client = crate::semantic::OllamaEmbeddingClient::new(
        &state.config.embedding_base_url,
        &state.config.embedding_model,
    )
    .with_api_key(key);
    let store = crate::vector_store::VectorStore::new(&state.config.embedding_model);
    let semantic = crate::semantic::SemanticSearch::new(client, store);
    let pending = {
        let conn = db.lock().await;
        match semantic.pending_documents(&conn, &docs) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("[openkb] Embedding cache check failed: {e}");
                return;
            }
        }
    };
    let mut indexed = 0;
    for chunk in pending.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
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
        let conn = db.lock().await;
        if let Err(e) = semantic.store_batch(&conn, &items) {
            eprintln!("[openkb] Embedding store failed: {e}");
            return;
        }
        indexed += items.len();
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
        assert!(!results.is_empty(), "BM25 should find 'hello' in indexed docs");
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
        let state = Arc::new(AppState::new(config, MemoryBlockStore::in_memory().unwrap()));
        boot_index(state.clone()).await;
        let docs = state.documents.lock().await;
        assert!(docs.values().any(|d| d.content.contains("vfs unique_token")));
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
    }

}
