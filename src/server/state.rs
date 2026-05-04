//! Application state for the MCP server.
//!
//! Contains the shared mutable state used by all tool handlers.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use tokio::sync::Mutex;

use crate::config::Config;
use crate::memory_blocks::MemoryBlockStore;
use crate::types::Document;

/// Shared application state for the MCP server.
///
/// All mutable fields are behind `Mutex` for async-safe concurrent access.
/// Atomic booleans are used for lightweight status flags.
pub struct AppState {
    pub config: Config,
    pub memory_store: Mutex<MemoryBlockStore>,
    pub documents: Mutex<HashMap<String, Document>>,
    pub indexing_complete: AtomicBool,
    pub bm25_ready: AtomicBool,
    pub project_name: String,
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
            indexing_complete: AtomicBool::new(false),
            bm25_ready: AtomicBool::new(false),
            project_name,
        }
    }
}
