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

use std::path::Path;

use rusqlite::Connection;

use crate::error::Result;
use crate::types::{
    MEMORY_MAX_BYTES_DEFAULT, MEMORY_MAX_ENTRIES_DEFAULT, MEMORY_PURGE_GRACE_DAYS_DEFAULT,
};

// Submodules
mod consolidation;
mod helpers;
mod recall;
mod retention;
mod schema;
mod stats;
mod store;
pub mod types;

// Re-export public types
pub use types::{
    BlockUpdates, ConsolidationResult, ListFilters, MemoryBlock, MemoryStats, RecallPack,
    RelatedBlock,
};

// Re-export helpers for testing
#[cfg(test)]
pub(crate) use helpers::{
    extract_label_prefix, infer_memory_type, similarity_ratio, validate_label,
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
        };
        store.init_tables()?;
        store.run_migrations()?;
        Ok(store)
    }

    fn init_tables(&self) -> Result<()> {
        self.conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        self.conn.execute_batch(schema::SCHEMA)?;
        // Phase 2: co-locate the event_log schema in the same DB file. The
        // event log has its own `EventStore` but shares storage with memory
        // blocks, so initializing both here keeps a single DB file coherent.
        // Additive — does not touch any existing memory_blocks behavior.
        crate::event_log::schema::init(&self.conn)?;
        Ok(())
    }

    fn run_migrations(&self) -> Result<()> {
        for (col_name, col_def) in schema::MIGRATION_COLUMNS {
            let sql = format!("ALTER TABLE memory_blocks ADD COLUMN {col_name} {col_def}");
            // Ignore "duplicate column" errors
            let _ = self.conn.execute_batch(&sql);
        }
        Ok(())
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
}
