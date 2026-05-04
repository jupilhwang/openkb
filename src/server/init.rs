//! Initialization helpers for the MCP server.
//!
//! Contains startup sequence functions for creating AppState
//! and seeding default memory blocks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::Config;
use crate::error::RememError;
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
                "[remem] Could not migrate cache dir: {} → {}",
                old_path.display(),
                new_path.display()
            );
        } else {
            eprintln!(
                "[remem] Migrated cache: {} → {}",
                old_path.display(),
                new_path.display()
            );
        }
    } else if old_path.is_dir() && new_path.is_dir() {
        eprintln!(
            "[remem] Both old ({}) and new ({}) cache dirs exist. Using new.",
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
pub fn init_app_state(config: Config) -> std::result::Result<Arc<AppState>, RememError> {
    // Migrate old cache dir
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let old_cache = PathBuf::from(&home).join(".cache/opencode-mcp-memory");
    let new_cache = PathBuf::from(&home).join(".cache/opencode-remem");
    migrate_cache_dir(&old_cache, &new_cache);

    // Ensure cache dir exists
    std::fs::create_dir_all(&config.cache_dir)?;

    // Init memory store
    let memory_db = config.cache_dir.join("memory.sqlite");
    let memory_store = MemoryBlockStore::new(&memory_db)?;
    seed_default_blocks(&memory_store);

    Ok(Arc::new(AppState::new(config, memory_store)))
}
