//! Application state for the MCP server.
//!
//! Contains the shared mutable state used by all tool handlers.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::bm25::BM25Search;
use crate::config::Config;
use crate::ctx_fetch::HandleStore;
use crate::event_log::EventStore;
use crate::memory_blocks::{DedupConfig, MemoryBlockStore};
use crate::types::Document;

/// Shared application state for the MCP server.
///
/// All mutable fields are behind `Mutex` for async-safe concurrent access.
/// Atomic booleans are used for lightweight status flags.
pub struct AppState {
    pub config: Config,
    pub memory_store: Mutex<MemoryBlockStore>,
    pub documents: Mutex<HashMap<String, Document>>,
    pub bm25_index: Mutex<BM25Search>,
    pub indexing_complete: AtomicBool,
    pub bm25_ready: AtomicBool,
    /// Guards against concurrent reindex calls.
    pub indexing_in_progress: AtomicBool,
    pub project_name: String,
    /// Event log store for ctx_resume, ctx_doctor, ctx_stats.
    pub event_store: Option<Mutex<EventStore>>,
    /// Handle store for ctx_fetch and ctx_execute.
    pub handle_store: Option<Arc<dyn HandleStore>>,
    /// Document index DB (FTS5 + vector cache) for hybrid search.
    pub doc_db: Option<Arc<Mutex<rusqlite::Connection>>>,
    /// Serializes write-time dedup (candidate read → score → write), so two
    /// concurrent writes of near-identical blocks cannot both come out as new.
    /// The store lock is not held while this one is, because embedding is slow.
    pub dedup_lock: Mutex<()>,
    /// Validated `[memory.dedup]` settings, read once at startup.
    pub dedup: DedupConfig,
    /// Until when dedup skips the embedding server (set after a failure or timeout).
    pub embed_backoff_until: std::sync::Mutex<Option<std::time::Instant>>,
}

impl AppState {
    /// Create a new AppState with the given config and memory store.
    pub fn new(config: Config, memory_store: MemoryBlockStore) -> Self {
        let project_name = config
            .search_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown".to_string());

        Self {
            config,
            memory_store: Mutex::new(memory_store),
            documents: Mutex::new(HashMap::new()),
            bm25_index: Mutex::new(BM25Search::new()),
            indexing_complete: AtomicBool::new(false),
            bm25_ready: AtomicBool::new(false),
            indexing_in_progress: AtomicBool::new(false),
            project_name,
            event_store: None,
            handle_store: None,
            doc_db: None,
            dedup_lock: Mutex::new(()),
            dedup: DedupConfig::load(),
            embed_backoff_until: std::sync::Mutex::new(None),
        }
    }

    /// Attach an opened document index DB (FTS5 + vector cache).
    pub fn with_doc_db(mut self, conn: rusqlite::Connection) -> Self {
        self.doc_db = Some(Arc::new(Mutex::new(conn)));
        self
    }

    /// Create AppState with all optional stores configured.
    pub fn with_stores(
        config: Config,
        memory_store: MemoryBlockStore,
        event_store: EventStore,
        handle_store: Arc<dyn HandleStore>,
    ) -> Self {
        let project_name = config
            .search_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "unknown".to_string());

        Self {
            config,
            memory_store: Mutex::new(memory_store),
            documents: Mutex::new(HashMap::new()),
            bm25_index: Mutex::new(BM25Search::new()),
            indexing_complete: AtomicBool::new(false),
            bm25_ready: AtomicBool::new(false),
            indexing_in_progress: AtomicBool::new(false),
            project_name,
            event_store: Some(Mutex::new(event_store)),
            handle_store: Some(handle_store),
            doc_db: None,
            dedup_lock: Mutex::new(()),
            dedup: DedupConfig::load(),
            embed_backoff_until: std::sync::Mutex::new(None),
        }
    }
}


