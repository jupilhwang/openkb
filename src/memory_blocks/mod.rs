//! Memory block storage with SQLite backend.
//!
//! Ported from Python `memory_blocks.py`. Provides CRUD operations,
//! retention scoring, capacity enforcement, consolidation, and recall packs
//! for the self-improving memory system.
//!
//! # Module Structure
//!
//! - `types` - Data structures (MemoryBlock, ListFilters, etc.)
//! - `schema` - SQL schema and migration definitions
//! - `helpers` - Utility functions (validation, scoring, conversion)
//! - `store` - CRUD operations
//! - `retention` - Frequency tracking, retention scoring, archival
//! - `consolidation` - Deduplication and cleanup
//! - `recall` - Recall pack building
//! - `stats` - Statistics and related blocks

use std::cell::Cell;
use std::path::Path;

use rusqlite::Connection;

use crate::error::Result;
use crate::types::{
    MEMORY_MAX_BYTES_DEFAULT, MEMORY_MAX_ENTRIES_DEFAULT, MEMORY_PURGE_GRACE_DAYS_DEFAULT,
};

// Submodules
mod consolidation;
mod dedup;
mod doc_graph;
mod embedding_cache;
mod graph;
mod helpers;
pub mod improve;
mod recall;
mod retention;
mod schema;
mod stats;
mod store;
pub mod trace;
pub mod types;

// Re-export public types
pub use types::{
    BlockUpdates, ConsolidationResult, ListFilters, MemoryBlock, MemoryStats, RecallPack,
    RelatedBlock,
};

pub use consolidation::AutoPromoteResult;
pub use dedup::{
    canonical_key, lexical_score, lexical_scores, DedupConfig, DedupThresholds, WriteOutcome,
};
pub use graph::{REL_NOT_DUPLICATE, REL_POSSIBLE_DUPLICATE, REL_SUPERSEDED_BY};
pub use trace::ReasoningTrace;

// Re-export helpers for testing
#[cfg(test)]
pub(crate) use helpers::{
    extract_label_prefix, extract_wiki_links, infer_memory_type, similarity_ratio,
    similarity_ratio_thresholded, validate_label,
};

// ---------------------------------------------------------------------------
// MemoryBlockStore
// ---------------------------------------------------------------------------

/// SQLite-backed memory block storage.
///
/// Provides CRUD operations, retention scoring, capacity enforcement,
/// consolidation, and recall packs.
pub struct MemoryBlockStore {
    conn: Connection,
    pub(crate) max_entries: usize,
    pub(crate) max_bytes: usize,
    pub(crate) purge_grace_days: u64,
    /// Timestamp (ms since epoch) of the last Wiki index rebuild.
    last_index_update_at: Cell<u64>,
    /// A debounced Wiki write still needs to be flushed before the index is read.
    wiki_index_dirty: Cell<bool>,
}

impl MemoryBlockStore {
    /// Open or create a memory block store at the given path.
    pub fn new(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        // Wait on contended locks (SQLITE_BUSY) rather than relying on
        // rusqlite's implicit 5s default — mirrors EventStore::open.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Self {
            conn,
            max_entries: MEMORY_MAX_ENTRIES_DEFAULT,
            max_bytes: MEMORY_MAX_BYTES_DEFAULT,
            purge_grace_days: MEMORY_PURGE_GRACE_DAYS_DEFAULT,
            last_index_update_at: Cell::new(0),
            wiki_index_dirty: Cell::new(false),
        };
        store.init_tables()?;
        store.run_migrations()?;
        Ok(store)
    }

    /// Create an in-memory store (for testing).
    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn,
            max_entries: MEMORY_MAX_ENTRIES_DEFAULT,
            max_bytes: MEMORY_MAX_BYTES_DEFAULT,
            purge_grace_days: MEMORY_PURGE_GRACE_DAYS_DEFAULT,
            last_index_update_at: Cell::new(0),
            wiki_index_dirty: Cell::new(false),
        };
        store.init_tables()?;
        store.run_migrations()?;
        Ok(store)
    }

    fn init_tables(&self) -> Result<()> {
        self.conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        self.conn.execute_batch(schema::SCHEMA)?;
        graph::init(&self.conn)?;
        self.conn.execute_batch(embedding_cache::CACHE_SCHEMA)?;
        // Phase 2: co-locate the event_log schema in the same DB file. The
        // event log has its own `EventStore` but shares storage with memory
        // blocks, so initializing both here keeps a single DB file coherent.
        // Additive — does not touch any existing memory_blocks behavior.
        crate::event_log::schema::init(&self.conn)?;
        Ok(())
    }

    fn run_migrations(&self) -> Result<()> {
        let existing: std::collections::HashSet<String> = {
            let mut stmt = self.conn.prepare("PRAGMA table_info(memory_blocks)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for (col_name, col_def) in schema::MIGRATION_COLUMNS {
            if existing.contains(*col_name) {
                continue;
            }
            let sql = format!("ALTER TABLE memory_blocks ADD COLUMN {col_name} {col_def}");
            if let Err(e) = self.conn.execute_batch(&sql) {
                // Another process may add the same column between startup checks.
                if !e.to_string().contains("duplicate column name") {
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }

    /// Apply configured capacity and retention limits.
    pub fn configure_limits(
        &mut self,
        max_entries: usize,
        max_bytes: usize,
        purge_grace_days: u64,
    ) {
        self.max_entries = max_entries;
        self.max_bytes = max_bytes;
        self.purge_grace_days = purge_grace_days;
    }

    /// Override capacity limits (for testing).
    #[cfg(test)]
    pub fn set_capacity(&mut self, max_entries: usize, max_bytes: usize) {
        self.max_entries = max_entries;
        self.max_bytes = max_bytes;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CONSOLIDATION_DECAY_THRESHOLD, CONSOLIDATION_SIMILARITY_THRESHOLD};
    use chrono::Utc;

    fn make_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store")
    }

    fn make_block(label: &str, content: &str) -> MemoryBlock {
        MemoryBlock {
            label: label.to_string(),
            content: content.to_string(),
            ..Default::default()
        }
    }

    // -- Connection configuration --

    #[test]
    fn new_sets_busy_timeout_to_5000ms() {
        // Regression guard: a file-backed MemoryBlockStore connection must
        // wait on contended locks (5s) rather than failing immediately with
        // SQLITE_BUSY. rusqlite sets this 5s default today and new() also sets
        // it explicitly; this test fails if either guarantee regresses (e.g. a
        // SQLite binding swap or an explicit busy_timeout(0)).
        let dir = tempfile::TempDir::new().expect("temp dir");
        let db_path = dir.path().join("memory.sqlite");
        let store = MemoryBlockStore::new(&db_path).expect("file-backed store");

        let timeout_ms: i64 = store
            .conn
            .query_row("PRAGMA busy_timeout;", [], |row| row.get(0))
            .expect("query busy_timeout");

        assert_eq!(
            timeout_ms, 5000,
            "busy_timeout must be 5000ms, got {timeout_ms}"
        );
    }

    // -- CRUD tests --

    #[test]
    fn set_and_get_block() {
        let store = make_store();
        let block = make_block("test_block", "hello world");
        store.set_block(&block).unwrap();

        let retrieved = store.get_block("test_block").unwrap().unwrap();
        assert_eq!(retrieved.label, "test_block");
        assert_eq!(retrieved.content, "hello world");
    }

    #[test]
    fn set_wiki_block_creates_index() {
        let store = make_store();
        let page = make_block(
            "Wiki/ErrorPattern/Test",
            "test content for error pattern wiki page",
        );
        store.set_block(&page).unwrap();

        let index = store.get_block("Wiki/Index").unwrap();
        assert!(index.is_some(), "Wiki/Index should be auto-created");
        let index = index.unwrap();
        assert!(index.content.contains("ErrorPattern"));
        assert!(index.content.contains("Wiki/ErrorPattern/Test"));
        assert!(index.tags.contains(&"wiki".to_string()));
        assert!(index.tags.contains(&"index".to_string()));
        assert!((index.importance - 0.9).abs() < f64::EPSILON);
    }

    #[test]
    fn get_nonexistent_returns_none() {
        let store = make_store();
        let result = store.get_block("nonexistent").unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn delete_block_removes_it() {
        let store = make_store();
        store
            .set_block(&make_block("to_delete", "content"))
            .unwrap();
        store.delete_block("to_delete").unwrap();
        assert!(store.get_block("to_delete").unwrap().is_none());
    }

    #[test]
    fn delete_read_only_block_rejected() {
        let store = make_store();
        let mut block = make_block("readonly", "content");
        block.read_only = true;
        store.set_block(&block).unwrap();

        let result = store.delete_block("readonly");
        assert!(result.is_err());
    }

    #[test]
    fn delete_nonexistent_returns_error() {
        let store = make_store();
        let result = store.delete_block("nonexistent");
        assert!(result.is_err());
    }

    #[test]
    fn set_read_only_block_rejected() {
        let store = make_store();
        let mut block = make_block("readonly", "original");
        block.read_only = true;
        store.set_block(&block).unwrap();

        let mut updated = make_block("readonly", "modified");
        updated.read_only = true;
        let result = store.set_block(&updated);
        assert!(result.is_err());
    }

    // -- List with filters --

    #[test]
    fn list_blocks_by_scope() {
        let store = make_store();
        let mut b1 = make_block("b1", "content1");
        b1.scope = "project".to_string();
        let b2 = make_block("b2", "content2"); // default: global
        store.set_block(&b1).unwrap();
        store.set_block(&b2).unwrap();

        let results = store
            .list_blocks(&ListFilters {
                scope: Some("global".to_string()),
                include_event_logs: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "b2");
    }

    #[test]
    fn list_blocks_by_project() {
        let store = make_store();
        let mut b1 = make_block("b1", "c1");
        b1.project = Some("proj-a".to_string());
        let mut b2 = make_block("b2", "c2");
        b2.project = Some("proj-b".to_string());
        store.set_block(&b1).unwrap();
        store.set_block(&b2).unwrap();

        let results = store
            .list_blocks(&ListFilters {
                project: Some("proj-a".to_string()),
                include_event_logs: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "b1");
    }

    #[test]
    fn list_blocks_by_tags() {
        let store = make_store();
        let mut b1 = make_block("b1", "c1");
        b1.tags = vec!["error-pattern".to_string()];
        let mut b2 = make_block("b2", "c2");
        b2.tags = vec!["reflexion".to_string()];
        store.set_block(&b1).unwrap();
        store.set_block(&b2).unwrap();

        let results = store
            .list_blocks(&ListFilters {
                tags: Some(vec!["error-pattern".to_string()]),
                include_event_logs: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "b1");
    }

    #[test]
    fn list_blocks_by_memory_type() {
        let store = make_store();
        let mut b1 = make_block("ErrorPattern_001_test", "c1");
        b1.memory_type = "error-pattern".to_string();
        let mut b2 = make_block("Reflexion_001_test", "c2");
        b2.memory_type = "reflexion".to_string();
        store.set_block(&b1).unwrap();
        store.set_block(&b2).unwrap();

        let results = store
            .list_blocks(&ListFilters {
                memory_type: Some("error-pattern".to_string()),
                include_event_logs: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].label, "ErrorPattern_001_test");
    }

    // -- Update block --

    #[test]
    fn update_block_metadata() {
        let store = make_store();
        store.set_block(&make_block("upd", "content")).unwrap();

        store
            .update_block(
                "upd",
                &BlockUpdates {
                    description: Some("new desc".to_string()),
                    tags: Some(vec!["tag1".to_string()]),
                    ..Default::default()
                },
            )
            .unwrap();

        let block = store.get_block("upd").unwrap().unwrap();
        assert_eq!(block.description, "new desc");
        assert_eq!(block.tags, vec!["tag1"]);
    }

    // -- Replace content --

    #[test]
    fn replace_content_works() {
        let store = make_store();
        store.set_block(&make_block("rep", "hello world")).unwrap();

        store.replace_content("rep", "world", "rust").unwrap();

        let block = store.get_block("rep").unwrap().unwrap();
        assert_eq!(block.content, "hello rust");
    }

    #[test]
    fn replace_content_not_found_errors() {
        let store = make_store();
        store.set_block(&make_block("rep", "hello world")).unwrap();

        let result = store.replace_content("rep", "missing", "new");
        assert!(result.is_err());
    }

    // -- Frequency & auto-escalation --

    #[test]
    fn increment_frequency_updates_count() {
        let store = make_store();
        store.set_block(&make_block("freq", "content")).unwrap();

        store.increment_frequency("freq").unwrap();
        store.increment_frequency("freq").unwrap();

        let block = store.get_block("freq").unwrap().unwrap();
        assert_eq!(block.frequency, 2);
        assert!(block.last_accessed.is_some());
    }

    #[test]
    fn auto_escalation_at_threshold() {
        let store = make_store();
        let mut block = make_block("esc", "content");
        block.importance = 0.5;
        store.set_block(&block).unwrap();

        // Increment to exactly 10 (first threshold)
        for _ in 0..10 {
            store.increment_frequency("esc").unwrap();
        }

        let block = store.get_block("esc").unwrap().unwrap();
        assert!(
            (block.importance - 0.55).abs() < 0.01,
            "Expected ~0.55, got {}",
            block.importance
        );
    }

    // -- Retention & decay scores --

    #[test]
    fn retention_score_for_new_block() {
        let store = make_store();
        let block = MemoryBlock {
            importance: 0.8,
            frequency: 10,
            created_at: Some(Utc::now().to_rfc3339()),
            ..Default::default()
        };
        let score = store.retention_score(&block);
        // importance * ~1.0 + min(10/20, 0.3) = 0.8 + 0.3 = ~1.1
        // (recency factor ≈ 1.0 for just-created block)
        assert!(score > 0.8, "Expected > 0.8, got {score}");
        assert!(score < 1.2, "Expected < 1.2, got {score}");
    }

    #[test]
    fn decay_score_decreases_with_age() {
        let store = make_store();
        let recent = MemoryBlock {
            importance: 0.5,
            created_at: Some(Utc::now().to_rfc3339()),
            ..Default::default()
        };
        let old = MemoryBlock {
            importance: 0.5,
            created_at: Some((Utc::now() - chrono::Duration::days(100)).to_rfc3339()),
            ..Default::default()
        };
        let recent_score = store.decay_score(&recent);
        let old_score = store.decay_score(&old);
        assert!(recent_score > old_score, "Recent should score higher");
    }

    // -- Archive & unarchive --

    #[test]
    fn archive_and_unarchive_block() {
        let store = make_store();
        store.set_block(&make_block("arch", "content")).unwrap();

        store.archive_block("arch").unwrap();
        let block = store.get_block("arch").unwrap().unwrap();
        assert!(block.archived);

        let unarchived = store.unarchive_block("arch").unwrap().unwrap();
        assert!(!unarchived.archived);
        assert!(unarchived.last_accessed.is_some());
    }

    #[test]
    fn unarchive_non_archived_returns_none() {
        let store = make_store();
        store.set_block(&make_block("active", "content")).unwrap();
        let result = store.unarchive_block("active").unwrap();
        assert!(result.is_none());
    }

    // -- Capacity enforcement --

    #[test]
    fn enforce_capacity_archives_lowest_retention() {
        let mut store = make_store();
        store.set_capacity(2, usize::MAX);

        // Create 4 blocks with different importance
        for (i, imp) in [(1, 0.1), (2, 0.2), (3, 0.9), (4, 0.8)] {
            let mut block = make_block(&format!("cap_{i}"), "content");
            block.importance = imp;
            store.set_block(&block).unwrap();
        }

        let archived = store.enforce_capacity().unwrap();
        assert_eq!(archived, 2);

        // The two lowest-importance blocks should be archived
        let active = store
            .list_blocks(&ListFilters {
                include_event_logs: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(active.len(), 2);
    }

    #[test]
    fn protected_blocks_not_archived() {
        let mut store = make_store();
        store.set_capacity(1, usize::MAX);

        let mut protected = make_block("prot", "content");
        protected.tags = vec!["user-preference".to_string()];
        protected.importance = 0.01; // very low importance
        store.set_block(&protected).unwrap();

        let mut normal = make_block("norm", "content");
        normal.importance = 0.9;
        store.set_block(&normal).unwrap();

        let archived = store.enforce_capacity().unwrap();
        // Only normal can be archived, but it has higher retention
        // Protected block can't be archived even though it has lower retention
        // Since we need to get to 1 entry and protected can't be archived,
        // the normal one gets archived
        assert_eq!(archived, 1);

        let prot = store.get_block("prot").unwrap().unwrap();
        assert!(!prot.archived, "Protected block should not be archived");
    }

    #[test]
    fn durable_blocks_not_archived() {
        let mut store = make_store();
        store.set_capacity(1, usize::MAX);

        let mut durable = make_block("dur", "content");
        durable.durability = "durable".to_string();
        durable.importance = 0.01;
        store.set_block(&durable).unwrap();

        let mut normal = make_block("norm", "content");
        normal.importance = 0.9;
        store.set_block(&normal).unwrap();

        store.enforce_capacity().unwrap();

        let dur = store.get_block("dur").unwrap().unwrap();
        assert!(!dur.archived, "Durable block should not be archived");
    }

    // -- Consolidation --

    #[test]
    fn consolidation_archives_low_retention() {
        let store = make_store();
        let mut block = make_block("low_ret", "content");
        block.importance = 0.001;
        block.created_at = Some((Utc::now() - chrono::Duration::days(365)).to_rfc3339());
        store.set_block(&block).unwrap();

        let result = store
            .consolidate(
                CONSOLIDATION_DECAY_THRESHOLD,
                CONSOLIDATION_SIMILARITY_THRESHOLD,
                true,
            )
            .unwrap();

        assert!(result.archived_count > 0);
    }

    #[test]
    fn consolidation_dedup_similar_blocks() {
        let store = make_store();
        let mut b1 = make_block("ErrorPattern_001_login", "Login failed for user");
        b1.memory_type = "error-pattern".to_string();
        b1.importance = 0.8;
        let mut b2 = make_block("ErrorPattern_002_login", "Login failed for user");
        b2.memory_type = "error-pattern".to_string();
        b2.importance = 0.5;
        store.set_block(&b1).unwrap();
        store.set_block(&b2).unwrap();

        let result = store.consolidate(0.0, 0.8, true).unwrap();
        assert!(
            result.dedup_archived_count > 0 || result.merge_count > 0,
            "Should dedup similar blocks"
        );
    }

    // -- Recall packs --

    #[test]
    fn recall_session_start_returns_sections() {
        let store = make_store();
        let mut ep = make_block("ErrorPattern_001_test", "error content");
        ep.memory_type = "error-pattern".to_string();
        store.set_block(&ep).unwrap();

        let mut pref = make_block("UserPref_001_test", "preference content");
        pref.memory_type = "user-preference".to_string();
        store.set_block(&pref).unwrap();

        let pack = store.recall("session_start", None).unwrap();
        assert!(pack.contains_key("error_patterns"));
        assert!(pack.contains_key("preferences"));
        assert!(pack.contains_key("snapshots"));
        assert!(pack.contains_key("reflexions"));
        assert!(pack.contains_key("analyses"));
    }

    #[test]
    fn recall_snapshots_are_newest_first() {
        let store = make_store();
        for (label, updated) in [
            ("Session_p_aaaa", "2026-12-01 10:00:00"),
            ("Session_p_zzzz", "2026-12-18 10:00:00"),
            ("Session_p_mmmm", "2026-12-10 10:00:00"),
        ] {
            let mut b = make_block(label, "snapshot");
            b.memory_type = "session-snapshot".to_string();
            b.updated_at = Some(updated.to_string());
            store.set_block(&b).unwrap();
        }
        let pack = store.recall("session_start", None).unwrap();
        let labels: Vec<&str> = pack["snapshots"].iter().map(|b| b.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Session_p_zzzz", "Session_p_mmmm", "Session_p_aaaa"]
        );
    }

    #[test]
    fn recall_session_start_includes_wiki_pages() {
        let store = make_store();
        let page = make_block("Wiki/Guide/TestPage", "This is a guide for testing");
        store.set_block(&page).unwrap();

        let pack = store.recall("session_start", None).unwrap();
        assert!(pack.contains_key("wiki_pages"));
        let pages = pack.get("wiki_pages").unwrap();
        assert!(!pages.is_empty());
        assert!(pages.iter().any(|b| b.label == "Wiki/Guide/TestPage"));
    }

    #[test]
    fn recall_before_task_returns_sections() {
        let pack = make_store().recall("before_task", None).unwrap();
        assert!(pack.contains_key("error_patterns"));
        assert!(pack.contains_key("analyses"));
        assert!(pack.contains_key("preferences"));
    }

    #[test]
    fn recall_before_delegate_returns_sections() {
        let pack = make_store().recall("before_delegate", None).unwrap();
        assert!(pack.contains_key("snapshots"));
        assert!(pack.contains_key("handoffs"));
    }

    #[test]
    fn recall_on_failure_returns_sections() {
        let pack = make_store().recall("on_failure", None).unwrap();
        assert!(pack.contains_key("error_patterns"));
        assert!(pack.contains_key("reflexions"));
    }

    #[test]
    fn recall_unknown_trigger_returns_empty() {
        let pack = make_store().recall("unknown", None).unwrap();
        assert!(pack.is_empty());
    }

    // -- Stats --

    #[test]
    fn get_stats_returns_correct_counts() {
        let store = make_store();
        store.set_block(&make_block("s1", "content1")).unwrap();
        store.set_block(&make_block("s2", "content2")).unwrap();
        store.archive_block("s2").unwrap();

        let stats = store.get_stats().unwrap();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.active, 1);
        assert_eq!(stats.archived, 1);
    }

    // -- Label inference --

    #[test]
    fn infer_error_pattern_from_label() {
        assert_eq!(
            infer_memory_type("ErrorPattern_001_test", &[]),
            "error-pattern"
        );
    }

    #[test]
    fn infer_reflexion_from_label() {
        assert_eq!(infer_memory_type("Reflexion_001_test", &[]), "reflexion");
    }

    #[test]
    fn infer_session_snapshot_from_label() {
        assert_eq!(
            infer_memory_type("SessionSnapshot_latest", &[]),
            "session-snapshot"
        );
    }

    #[test]
    fn infer_user_preference_from_label() {
        assert_eq!(
            infer_memory_type("UserPref_001_test", &[]),
            "user-preference"
        );
        assert_eq!(
            infer_memory_type("UserPreference_001_test", &[]),
            "user-preference"
        );
    }

    #[test]
    fn infer_event_log_from_tags() {
        assert_eq!(
            infer_memory_type("some_label", &["event-log".to_string()]),
            "event-log"
        );
    }

    #[test]
    fn infer_general_as_default() {
        assert_eq!(infer_memory_type("random_label", &[]), "general");
    }

    // -- Label validation --

    #[test]
    fn validate_empty_label_rejected() {
        assert!(validate_label("").is_err());
        assert!(validate_label("   ").is_err());
    }

    #[test]
    fn validate_label_with_slash_rejected() {
        assert!(validate_label("path/label").is_err());
    }

    #[test]
    fn validate_wiki_label_accepted() {
        assert!(validate_label("Wiki/ErrorPattern/AutoTrigger").is_ok());
        assert!(validate_label("Wiki/Index").is_ok());
        assert!(validate_label("Wiki/Guide/McpClientUsage").is_ok());
    }

    #[test]
    fn validate_label_with_dot_prefix_rejected() {
        assert!(validate_label(".hidden").is_err());
    }

    #[test]
    fn validate_normal_label_accepted() {
        assert!(validate_label("ErrorPattern_001_test").is_ok());
    }

    // -- Label prefix extraction --

    #[test]
    fn extract_prefix_from_timestamped_label() {
        assert_eq!(
            extract_label_prefix("ErrorPattern_2603281000_login"),
            Some("ErrorPattern".to_string())
        );
    }

    #[test]
    fn extract_prefix_returns_none_for_no_match() {
        assert_eq!(extract_label_prefix("simple_label"), None);
    }

    // -- Related blocks --

    #[test]
    fn get_related_forward_and_reverse() {
        let store = make_store();
        let mut b1 = make_block("parent", "content");
        b1.related_to = vec![serde_json::json!({"label": "child", "relation": "references"})];
        store.set_block(&b1).unwrap();

        let mut b2 = make_block("child", "content");
        b2.related_to = vec![serde_json::json!({"label": "parent", "relation": "referenced_by"})];
        store.set_block(&b2).unwrap();

        let related = store.get_related("parent").unwrap();
        assert!(related
            .iter()
            .any(|r| r.label == "child" && r.direction == "outgoing"));
        assert!(related
            .iter()
            .any(|r| r.label == "child" && r.direction == "incoming"));
    }

    // -- Similarity ratio --

    #[test]
    fn similarity_identical_strings() {
        let ratio = similarity_ratio("hello world", "hello world");
        assert!((ratio - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn similarity_completely_different() {
        let ratio = similarity_ratio("aaa", "zzz");
        assert!(ratio < 0.5);
    }

    #[test]
    fn similarity_thresholded_early_exit_on_length_gap() {
        // |len diff| = 37 > (1 - 0.8) * 38 = 7.6 → can never reach 0.8 → must return 0
        let ratio = similarity_ratio_thresholded("a", "a very long string that differs a lot", 0.8);
        assert_eq!(ratio, 0.0);
    }

    #[test]
    fn similarity_thresholded_similar_still_high() {
        let ratio = similarity_ratio_thresholded("hello world", "hello world", 0.8);
        assert!((ratio - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn similarity_thresholded_unicode_multibyte_not_false_negative() {
        // Both strings are 120 chars, but `a` uses 20 multibyte "中" (3 bytes
        // each → 160 bytes) while `b` uses 20 ASCII "b" (120 bytes). True ratio
        // = 1 - 20/120 ≈ 0.833 ≥ 0.8. A byte-length guard would wrongly return
        // 0.0 because |160 - 120| = 40 > (1 - 0.8) * 160 = 32.
        let a = format!("{}{}", "a".repeat(100), "中".repeat(20));
        let b = format!("{}{}", "a".repeat(100), "b".repeat(20));
        let ratio = similarity_ratio_thresholded(&a, &b, 0.8);
        assert!(ratio > 0.0, "expected non-zero ratio, got {ratio}");
    }

    // -- Content truncation --

    #[test]
    fn truncate_respects_limit() {
        let store = make_store();
        let mut block = make_block("trunc", &"x".repeat(10000));
        block.limit = 100;
        store.set_block(&block).unwrap();

        let retrieved = store.get_block("trunc").unwrap().unwrap();
        assert_eq!(retrieved.content.len(), 100);
    }

    // -- WikiLink extraction (pure helper) --

    #[test]
    fn extract_wiki_links_simple() {
        let links = extract_wiki_links("See [[OtherPage]] for info");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/OtherPage");
        assert_eq!(links[0].1, "references");
    }

    #[test]
    fn extract_wiki_links_display_text() {
        let links = extract_wiki_links("See [[PageName|Display Text]]");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/PageName");
        assert_eq!(links[0].1, "references");
    }

    #[test]
    fn extract_wiki_links_multiple() {
        let links = extract_wiki_links("Links: [[A]] and [[B|bee]] and [[C]]");
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].0, "Wiki/A");
        assert_eq!(links[1].0, "Wiki/B");
        assert_eq!(links[2].0, "Wiki/C");
    }

    #[test]
    fn extract_wiki_links_empty_brackets_skipped() {
        let links = extract_wiki_links("Empty [[]] here");
        assert!(links.is_empty());
    }

    #[test]
    fn extract_wiki_links_nested_brackets() {
        let links = extract_wiki_links("Outer [[Page [[Nested]] stuff]]");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/Page [[Nested]] stuff");
    }

    #[test]
    fn extract_wiki_links_no_links() {
        let links = extract_wiki_links("Just plain text without brackets");
        assert!(links.is_empty());
    }

    #[test]
    fn extract_wiki_links_empty_content() {
        let links = extract_wiki_links("");
        assert!(links.is_empty());
    }

    // -- External reference syntax (#42, #PRD/xxx, #Arch/xxx) --

    #[test]
    fn extract_wiki_links_issue_ref() {
        let links = extract_wiki_links("Fixed in #42");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/Issue/42");
        assert_eq!(links[0].1, "references");
    }

    #[test]
    fn extract_wiki_links_prd_ref() {
        let links = extract_wiki_links("Per #PRD/feature-auth");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/PRD/feature-auth");
        assert_eq!(links[0].1, "references");
    }

    #[test]
    fn extract_wiki_links_arch_ref() {
        let links = extract_wiki_links("See #Arch/auth-system");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/Architecture/auth-system");
        assert_eq!(links[0].1, "references");
    }

    #[test]
    fn extract_wiki_links_mixed_syntax() {
        let links = extract_wiki_links("See [[MyPage]] and #42 and #PRD/doc");
        assert_eq!(links.len(), 3);
        assert_eq!(links[0].0, "Wiki/MyPage");
        assert_eq!(links[1].0, "Wiki/Issue/42");
        assert_eq!(links[2].0, "Wiki/PRD/doc");
    }

    #[test]
    fn extract_wiki_links_multiple_issues() {
        let links = extract_wiki_links("Fixes #10 and #20");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].0, "Wiki/Issue/10");
        assert_eq!(links[1].0, "Wiki/Issue/20");
    }

    #[test]
    fn extract_wiki_links_markdown_header_not_matched() {
        // # Heading should NOT be parsed as an issue reference
        let links = extract_wiki_links("# Heading\nJust text");
        assert!(links.is_empty());
    }

    #[test]
    fn extract_wiki_links_issue_at_line_start() {
        let links = extract_wiki_links("#42 is the fix");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/Issue/42");
    }

    #[test]
    fn extract_wiki_links_prd_underscore_name() {
        let links = extract_wiki_links("#PRD/my_feature_v2");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/PRD/my_feature_v2");
    }

    // -- WikiLink integration in set_block --

    #[test]
    fn set_wiki_block_parses_wikilinks() {
        let store = make_store();
        let page = make_block("Wiki/MyPage", "See [[OtherPage]] for more info");
        store.set_block(&page).unwrap();

        let my_page = store.get_block("Wiki/MyPage").unwrap().unwrap();
        assert!(
            !my_page.related_to.is_empty(),
            "MyPage should have related_to entries"
        );
        let has_link = my_page.related_to.iter().any(|r| {
            r.get("label").and_then(|v| v.as_str()) == Some("Wiki/OtherPage")
                && r.get("relation").and_then(|v| v.as_str()) == Some("references")
        });
        assert!(has_link, "MyPage should link to Wiki/OtherPage");
    }

    #[test]
    fn set_wiki_block_self_reference_skipped() {
        let store = make_store();
        let page = make_block("Wiki/SamePage", "See [[SamePage]] for self-ref");
        store.set_block(&page).unwrap();

        let my_page = store.get_block("Wiki/SamePage").unwrap().unwrap();
        let self_ref = my_page
            .related_to
            .iter()
            .any(|r| r.get("label").and_then(|v| v.as_str()) == Some("Wiki/SamePage"));
        assert!(!self_ref, "Self reference should be skipped");
    }

    #[test]
    fn set_wiki_block_backlink_created() {
        let store = make_store();
        // Create target first
        let target = make_block("Wiki/OtherPage", "target content");
        store.set_block(&target).unwrap();

        // Create a page that links to target
        let page = make_block("Wiki/MyPage", "See [[OtherPage]] for info");
        store.set_block(&page).unwrap();

        // Target should have a backlink to MyPage
        let retrieved = store.get_block("Wiki/OtherPage").unwrap().unwrap();
        let has_backlink = retrieved.related_to.iter().any(|r| {
            r.get("label").and_then(|v| v.as_str()) == Some("Wiki/MyPage")
                && r.get("relation").and_then(|v| v.as_str()) == Some("referenced_by")
        });
        assert!(has_backlink, "Target should have backlink from MyPage");
    }

    #[test]
    fn set_wiki_block_no_wikilinks_untouched() {
        let store = make_store();
        let page = make_block("Wiki/NoLinks", "Just plain wiki content");
        store.set_block(&page).unwrap();

        let retrieved = store.get_block("Wiki/NoLinks").unwrap().unwrap();
        assert!(
            retrieved.related_to.is_empty(),
            "No WikiLinks means related_to stays empty"
        );
    }

    #[test]
    fn set_wiki_block_display_text_link() {
        let store = make_store();
        let page = make_block("Wiki/MyPage", "Visit [[OtherPage|click here]]");
        store.set_block(&page).unwrap();

        let my_page = store.get_block("Wiki/MyPage").unwrap().unwrap();
        let has_link = my_page
            .related_to
            .iter()
            .any(|r| r.get("label").and_then(|v| v.as_str()) == Some("Wiki/OtherPage"));
        assert!(
            has_link,
            "Display text should still create correct link target"
        );
    }

    #[test]
    fn set_wiki_block_index_and_category_skipped() {
        let store = make_store();
        // Wiki/Index should not have WikiLink extraction
        let index = make_block("Wiki/Index", "See [[SomePage]]");
        store.set_block(&index).unwrap();
        let retrieved = store.get_block("Wiki/Index").unwrap().unwrap();
        assert!(
            retrieved.related_to.is_empty(),
            "Wiki/Index should not have link extraction"
        );

        // Wiki/Category pages should not have WikiLink extraction
        let cat = make_block("Wiki/Category/Test", "See [[SomePage]]");
        store.set_block(&cat).unwrap();
        let retrieved = store.get_block("Wiki/Category/Test").unwrap().unwrap();
        assert!(
            retrieved.related_to.is_empty(),
            "Wiki/Category pages should not have link extraction"
        );
    }

    #[test]
    fn set_wiki_block_backlink_only_on_existing_target() {
        let store = make_store();
        // Create a page that links to a non-existent target
        let page = make_block("Wiki/MyPage", "See [[NonExistent]] for info");
        store.set_block(&page).unwrap();

        // NonExistent doesn't exist, but MyPage should still have its related_to set
        let my_page = store.get_block("Wiki/MyPage").unwrap().unwrap();
        let has_link = my_page
            .related_to
            .iter()
            .any(|r| r.get("label").and_then(|v| v.as_str()) == Some("Wiki/NonExistent"));
        assert!(
            has_link,
            "Link to non-existent target should still be recorded"
        );

        // But no backlink block should have been created
        let non_existent = store.get_block("Wiki/NonExistent").unwrap();
        assert!(
            non_existent.is_none(),
            "Non-existent target should not be auto-created"
        );
    }

    #[test]
    fn verification_fields_roundtrip_and_normalize() {
        let store = make_store();
        let mut block = make_block("prediction_1", "claim");
        block.prediction = Some("  latency drops  ".to_string());
        block.verify_by = Some("2026-01-02".to_string());
        block.outcome = Some(" pending ".to_string());
        store.set_block(&block).unwrap();

        let got = store.get_block("prediction_1").unwrap().unwrap();
        assert_eq!(got.prediction.as_deref(), Some("latency drops"));
        assert_eq!(got.verify_by.as_deref(), Some("2026-01-02T23:59:59+00:00"));
        assert_eq!(got.outcome.as_deref(), Some("pending"));
    }

    #[test]
    fn invalid_verify_by_is_rejected() {
        let store = make_store();
        let mut block = make_block("bad_deadline", "claim");
        block.verify_by = Some("not-a-date".to_string());
        assert!(store.set_block(&block).is_err());

        store.set_block(&make_block("valid", "claim")).unwrap();
        let updates = BlockUpdates {
            verify_by: Some("not-a-date".to_string()),
            ..Default::default()
        };
        assert!(store.update_block("valid", &updates).is_err());
    }

    #[test]
    fn update_can_clear_verification_fields() {
        let store = make_store();
        let mut block = make_block("clearable", "claim");
        block.prediction = Some("p".to_string());
        block.verify_by = Some("2020-01-01".to_string());
        block.outcome = Some("pending".to_string());
        store.set_block(&block).unwrap();

        let updates = BlockUpdates {
            prediction: Some(String::new()),
            verify_by: Some(String::new()),
            outcome: Some("confirmed".to_string()),
            ..Default::default()
        };
        store.update_block("clearable", &updates).unwrap();
        let got = store.get_block("clearable").unwrap().unwrap();
        assert!(got.prediction.is_none());
        assert!(got.verify_by.is_none());
        assert_eq!(got.outcome.as_deref(), Some("confirmed"));
    }

    #[test]
    fn list_due_verifications_returns_only_open_past_deadlines() {
        let store = make_store();
        let mut due = make_block("due_a", "claim");
        due.verify_by = Some("2020-01-01".to_string());
        store.set_block(&due).unwrap();

        let mut explicit_pending = make_block("due_b", "claim");
        explicit_pending.verify_by = Some("2020-01-02".to_string());
        explicit_pending.outcome = Some("pending".to_string());
        store.set_block(&explicit_pending).unwrap();

        let mut resolved = make_block("resolved", "claim");
        resolved.verify_by = Some("2020-01-01".to_string());
        resolved.outcome = Some("confirmed".to_string());
        store.set_block(&resolved).unwrap();

        let mut future = make_block("future", "claim");
        future.verify_by = Some("2999-01-01".to_string());
        store.set_block(&future).unwrap();

        let due_blocks = store.list_due_verifications(Utc::now()).unwrap();
        let labels: Vec<&str> = due_blocks.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels, ["due_a", "due_b"]);
    }

    // -- WikiLink extraction re-exported for direct testing --

    #[test]
    fn extract_wiki_links_re_exported() {
        let links = extract_wiki_links("[[Test]]");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].0, "Wiki/Test");
    }

    #[test]
    fn consolidation_does_not_archive_when_merge_would_truncate() {
        let store = make_store();
        let content = "Login failed because the token expired";
        let mut survivor = make_block("ErrorPattern_001_login", content);
        survivor.memory_type = "error-pattern".to_string();
        survivor.importance = 0.9;
        survivor.limit = content.len() as i32;
        let mut duplicate =
            make_block("ErrorPattern_002_login", &format!("{content}\nretry later"));
        duplicate.memory_type = "error-pattern".to_string();
        duplicate.importance = 0.1;
        store.set_block(&survivor).unwrap();
        store.set_block(&duplicate).unwrap();

        let result = store.consolidate(0.0, 0.8, true).unwrap();
        assert_eq!(result.merge_count, 0);
        assert!(store
            .get_block(&survivor.label)
            .unwrap()
            .is_some_and(|b| !b.archived));
        assert!(store
            .get_block(&duplicate.label)
            .unwrap()
            .is_some_and(|b| !b.archived));
    }
}
