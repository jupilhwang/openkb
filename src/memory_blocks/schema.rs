//! SQL schema for memory blocks table.

/// SQL schema for creating the memory_blocks table.
pub(crate) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS memory_blocks (
    label TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    description TEXT DEFAULT '',
    scope TEXT NOT NULL DEFAULT 'global',
    project TEXT,
    tags TEXT DEFAULT '[]',
    "limit" INTEGER DEFAULT 5000,
    read_only INTEGER DEFAULT 0,
    created_at TEXT,
    updated_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_memory_scope ON memory_blocks(scope);
CREATE INDEX IF NOT EXISTS idx_memory_project ON memory_blocks(project);
"#;

/// Migration columns to add to existing tables.
pub(crate) const MIGRATION_COLUMNS: &[(&str, &str)] = &[
    ("importance", "REAL DEFAULT 0.5"),
    ("frequency", "INTEGER DEFAULT 0"),
    ("last_accessed", "TEXT"),
    ("archived", "INTEGER DEFAULT 0"),
    ("related_to", "TEXT"),
    ("archived_at", "TEXT"),
    ("memory_type", "TEXT DEFAULT 'general'"),
    ("durability", "TEXT DEFAULT 'transient'"),
    ("prediction", "TEXT"),
    ("verify_by", "TEXT"),
    ("outcome", "TEXT"),
];

/// Tags that protect a block from automatic archival.
pub(crate) const PROTECTED_TAGS: &[&str] = &["user-preference", "protected", "pinned"];
