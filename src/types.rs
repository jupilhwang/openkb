/// Core types, constants, and data structures for openkb.
///
/// Ported from the Python `types.py` module. All constants match
/// the Python implementation exactly.
use serde::{Deserialize, Serialize};
use std::fmt;

// ---------------------------------------------------------------------------
// Search & ranking constants
// ---------------------------------------------------------------------------

/// Reciprocal Rank Fusion smoothing constant.
pub const RRF_K: f64 = 60.0;

/// Maximum results to pass through reranker.
pub const RERANK_TOP_N: usize = 20;

/// Exponential decay rate for memory recency scoring.
pub const DECAY_LAMBDA: f64 = 0.03;

/// Divisor for frequency-based bonus calculation.
pub const FREQ_DIVISOR: f64 = 20.0;

/// Maximum frequency bonus.
pub const FREQ_BONUS_CAP: f64 = 0.3;

/// Hard ceiling for importance values.
pub const IMPORTANCE_CAP: f64 = 0.95;

/// Default importance for new memory blocks.
pub const DEFAULT_IMPORTANCE: f64 = 0.5;

/// Default maximum memory blocks returned.
pub const DEFAULT_BLOCK_LIMIT: i32 = 5000;

// ---------------------------------------------------------------------------
// BM25 parameters
// ---------------------------------------------------------------------------

/// BM25 term-frequency saturation parameter.
pub const BM25_K1: f64 = 1.5;

/// BM25 document-length normalization parameter.
pub const BM25_B: f64 = 0.75;

// ---------------------------------------------------------------------------
// Display / snippet constants
// ---------------------------------------------------------------------------

/// Maximum characters for search result snippets.
pub const SNIPPET_MAX_LEN: usize = 300;

/// Maximum characters for block preview text.
pub const PREVIEW_MAX_CHARS: usize = 200;

// ---------------------------------------------------------------------------
// Semantic / embedding constants
// ---------------------------------------------------------------------------

/// Batch size for embedding requests.
pub const SEMANTIC_BATCH_SIZE: usize = 32;

/// Maximum content chars sent to embedding model.
pub const SEMANTIC_MAX_CONTENT_CHARS: usize = 4000;

// ---------------------------------------------------------------------------
// Chunker constants
// ---------------------------------------------------------------------------

/// Default maximum characters per text chunk.
pub const CHUNKER_MAX_CHARS: usize = 2000;

/// Default overlap between adjacent chunks.
pub const CHUNKER_OVERLAP_CHARS: usize = 200;

/// Batch size for JSON tree walking.
pub const JSON_BATCH_SIZE: usize = 4096;

/// Maximum recursion depth for JSON walking.
pub const JSON_MAX_DEPTH: usize = 50;

// ---------------------------------------------------------------------------
// Embedding client constants
// ---------------------------------------------------------------------------

/// HTTP timeout for embedding requests (seconds).
pub const EMBEDDING_TIMEOUT_SECS: u64 = 120;

/// Maximum concurrent HTTP connections for embeddings.
pub const EMBEDDING_MAX_CONNECTIONS: usize = 10;

// ---------------------------------------------------------------------------
// Fuzzy correction constants
// ---------------------------------------------------------------------------

/// Max edit distance for short words (<=4 chars).
pub const FUZZY_MAX_EDIT_SHORT: usize = 1;

/// Max edit distance for medium words (<=12 chars).
pub const FUZZY_MAX_EDIT_MEDIUM: usize = 2;

/// Max edit distance for long words (>12 chars).
pub const FUZZY_MAX_EDIT_LONG: usize = 3;

// ---------------------------------------------------------------------------
// Memory capacity constants
// ---------------------------------------------------------------------------

/// Default maximum number of memory entries.
pub const MEMORY_MAX_ENTRIES_DEFAULT: usize = 2000;

/// Default maximum total bytes for memory (10 MB).
pub const MEMORY_MAX_BYTES_DEFAULT: usize = 10_485_760;

/// Default grace period before purging archived blocks (days).
pub const MEMORY_PURGE_GRACE_DAYS_DEFAULT: u64 = 30;

/// Default interval between maintenance runs (minutes).
pub const MAINTENANCE_INTERVAL_MINUTES_DEFAULT: u64 = 30;

// ---------------------------------------------------------------------------
// Consolidation constants
// ---------------------------------------------------------------------------

/// Decay score below which blocks become archive candidates.
pub const CONSOLIDATION_DECAY_THRESHOLD: f64 = 0.1;

/// Similarity threshold for merging duplicate blocks.
pub const CONSOLIDATION_SIMILARITY_THRESHOLD: f64 = 0.8;

// ---------------------------------------------------------------------------
// Auto-promote constants
// ---------------------------------------------------------------------------

/// Minimum importance for auto-promote criterion.
pub const AUTO_PROMOTE_MIN_IMPORTANCE: f64 = 0.8;

/// Minimum frequency (recall appearances) for auto-promote criterion.
pub const AUTO_PROMOTE_MIN_FREQUENCY: u32 = 3;

/// Minimum age in days for auto-promote criterion.
pub const AUTO_PROMOTE_MIN_AGE_DAYS: i64 = 7;

// ---------------------------------------------------------------------------
// Recall constants
// ---------------------------------------------------------------------------

/// Per-section limit when building recall packs.
pub const RECALL_PER_SECTION_LIMIT: usize = 50;

/// Display limit for recall results.
pub const RECALL_DISPLAY_LIMIT: usize = 5;

/// Character truncation for reranker input text.
pub const RERANKER_TEXT_TRUNCATION: usize = 512;

// ---------------------------------------------------------------------------
// Importance escalation thresholds: (frequency_threshold, bump_amount)
// ---------------------------------------------------------------------------

/// Frequency thresholds that trigger importance bumps.
pub const IMPORTANCE_ESCALATION: &[(u32, f64)] = &[(10, 0.05), (25, 0.05), (50, 0.05)];

// ---------------------------------------------------------------------------
// File indexing constants
// ---------------------------------------------------------------------------

/// File extensions eligible for indexing.
pub const INDEXED_EXTENSIONS: &[&str] = &[
    ".md",
    ".ts",
    ".tsx",
    ".js",
    ".json",
    ".py",
    // Systems languages
    ".go",
    ".rs",
    ".c",
    ".cpp",
    ".h",
    ".hpp",
    // JVM languages
    ".java",
    ".kt",
    ".scala",
    // Web
    ".html",
    ".css",
    ".scss",
    ".less",
    ".graphql",
    ".vue",
    ".svelte",
    // Config/Data
    ".yaml",
    ".yml",
    ".toml",
    ".xml",
    ".ini",
    ".cfg",
    // Scripting
    ".sh",
    ".bash",
    ".zsh",
    ".fish",
    ".rb",
    ".php",
    ".lua",
    ".r",
    ".pl",
    // Swift/Dart
    ".swift",
    ".dart",
    // Infrastructure
    ".tf",
    ".hcl",
    ".dockerfile",
    // Protocol/Schema
    ".proto",
    ".sql",
    // Docs
    ".rst",
    ".txt",
    ".csv",
    // Makefile variants
    ".mk",
    ".makefile",
];

/// Path patterns excluded from search results.
pub const SEARCH_EXCLUDED_PATH_PATTERNS: &[&str] = &["/skills/", "/agents/"];

/// Directory names excluded during file scanning.
pub const EXCLUDED_DIRS: &[&str] = &[
    "node_modules",
    "dist",
    "build",
    "coverage",
    ".git",
    "__pycache__",
    ".venv",
];

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

/// Memory block type taxonomy.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MemoryType {
    ErrorPattern,
    Reflexion,
    SessionSnapshot,
    UserPreference,
    Analysis,
    Handoff,
    EventLog,
    ReasoningTrace,
    General,
}

impl MemoryType {
    /// All valid memory type values.
    pub const ALL: &[MemoryType] = &[
        MemoryType::ErrorPattern,
        MemoryType::Reflexion,
        MemoryType::SessionSnapshot,
        MemoryType::UserPreference,
        MemoryType::Analysis,
        MemoryType::Handoff,
        MemoryType::EventLog,
        MemoryType::ReasoningTrace,
        MemoryType::General,
    ];
}

impl fmt::Display for MemoryType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemoryType::ErrorPattern => write!(f, "error-pattern"),
            MemoryType::Reflexion => write!(f, "reflexion"),
            MemoryType::SessionSnapshot => write!(f, "session-snapshot"),
            MemoryType::UserPreference => write!(f, "user-preference"),
            MemoryType::Analysis => write!(f, "analysis"),
            MemoryType::Handoff => write!(f, "handoff"),
            MemoryType::EventLog => write!(f, "event-log"),
            MemoryType::ReasoningTrace => write!(f, "reasoning-trace"),
            MemoryType::General => write!(f, "general"),
        }
    }
}

impl std::str::FromStr for MemoryType {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "error-pattern" => Ok(MemoryType::ErrorPattern),
            "reflexion" => Ok(MemoryType::Reflexion),
            "session-snapshot" => Ok(MemoryType::SessionSnapshot),
            "user-preference" => Ok(MemoryType::UserPreference),
            "analysis" => Ok(MemoryType::Analysis),
            "handoff" => Ok(MemoryType::Handoff),
            "event-log" => Ok(MemoryType::EventLog),
            "reasoning-trace" => Ok(MemoryType::ReasoningTrace),
            "general" => Ok(MemoryType::General),
            other => Err(format!("unknown memory type: {other}")),
        }
    }
}

/// Durability level for memory blocks (ordered: transient < candidate < durable).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Durability {
    Transient,
    Candidate,
    Durable,
}

impl fmt::Display for Durability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Durability::Transient => write!(f, "transient"),
            Durability::Candidate => write!(f, "candidate"),
            Durability::Durable => write!(f, "durable"),
        }
    }
}

impl std::str::FromStr for Durability {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "transient" => Ok(Durability::Transient),
            "candidate" => Ok(Durability::Candidate),
            "durable" => Ok(Durability::Durable),
            other => Err(format!("unknown durability: {other}")),
        }
    }
}

/// Search mode for hybrid search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    Hybrid,
    Bm25,
    Semantic,
}

impl fmt::Display for SearchMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchMode::Hybrid => write!(f, "hybrid"),
            SearchMode::Bm25 => write!(f, "bm25"),
            SearchMode::Semantic => write!(f, "semantic"),
        }
    }
}

impl std::str::FromStr for SearchMode {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "hybrid" => Ok(SearchMode::Hybrid),
            "bm25" => Ok(SearchMode::Bm25),
            "semantic" => Ok(SearchMode::Semantic),
            other => Err(format!("unknown search mode: {other}")),
        }
    }
}

/// Collection target for search operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Collection {
    Documents,
    Memory,
    All,
}

impl fmt::Display for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Collection::Documents => write!(f, "documents"),
            Collection::Memory => write!(f, "memory"),
            Collection::All => write!(f, "all"),
        }
    }
}

impl std::str::FromStr for Collection {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s {
            "documents" => Ok(Collection::Documents),
            "memory" => Ok(Collection::Memory),
            "all" => Ok(Collection::All),
            other => Err(format!("unknown collection: {other}")),
        }
    }
}

/// Document freshness classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FreshnessBucket {
    Fresh,
    Recent,
    Aging,
    Stale,
}

impl fmt::Display for FreshnessBucket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FreshnessBucket::Fresh => write!(f, "fresh"),
            FreshnessBucket::Recent => write!(f, "recent"),
            FreshnessBucket::Aging => write!(f, "aging"),
            FreshnessBucket::Stale => write!(f, "stale"),
        }
    }
}

/// Document retention classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionSignal {
    Active,
    Review,
    ArchiveCandidate,
}

impl fmt::Display for RetentionSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RetentionSignal::Active => write!(f, "active"),
            RetentionSignal::Review => write!(f, "review"),
            RetentionSignal::ArchiveCandidate => write!(f, "archive_candidate"),
        }
    }
}

// ---------------------------------------------------------------------------
// Data structures
// ---------------------------------------------------------------------------

/// An indexed document (file chunk or JSON fragment).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub content: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub modified_at: i64,
    #[serde(default)]
    pub indexed_at: i64,
    #[serde(default)]
    pub freshness_bucket: String,
    #[serde(default)]
    pub retention_signal: String,
    /// Empty string means this IS the parent/root document.
    #[serde(default)]
    pub parent_id: Option<String>,
    /// "code", "prose", or empty.
    #[serde(default)]
    pub content_type: String,
}

/// A single search result with relevance score.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResult {
    pub id: String,
    pub score: f64,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub path: String,
}

/// Extended search result with per-engine scores and snippet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridResult {
    pub id: String,
    pub score: f64,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub bm25_score: f64,
    #[serde(default)]
    pub fts5_score: f64,
    #[serde(default)]
    pub semantic_score: f64,
    #[serde(default)]
    pub rerank_score: f64,
    #[serde(default)]
    pub snippet: Option<String>,
    #[serde(default)]
    pub matched_queries: Vec<String>,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- Enum round-trip tests --

    #[test]
    fn memory_type_display_and_parse() {
        for mt in MemoryType::ALL {
            let s = mt.to_string();
            let parsed: MemoryType = s.parse().unwrap();
            assert_eq!(&parsed, mt);
        }
    }

    #[test]
    fn memory_type_parse_unknown_returns_err() {
        let result = "bogus".parse::<MemoryType>();
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("unknown memory type"));
    }

    #[test]
    fn durability_ordering() {
        assert!(Durability::Transient < Durability::Candidate);
        assert!(Durability::Candidate < Durability::Durable);
    }

    #[test]
    fn durability_display_and_parse() {
        for d in &[
            Durability::Transient,
            Durability::Candidate,
            Durability::Durable,
        ] {
            let s = d.to_string();
            let parsed: Durability = s.parse().unwrap();
            assert_eq!(&parsed, d);
        }
    }

    #[test]
    fn search_mode_display_and_parse() {
        for m in &[SearchMode::Hybrid, SearchMode::Bm25, SearchMode::Semantic] {
            let s = m.to_string();
            let parsed: SearchMode = s.parse().unwrap();
            assert_eq!(&parsed, m);
        }
    }

    #[test]
    fn collection_display_and_parse() {
        for c in &[Collection::Documents, Collection::Memory, Collection::All] {
            let s = c.to_string();
            let parsed: Collection = s.parse().unwrap();
            assert_eq!(&parsed, c);
        }
    }

    #[test]
    fn freshness_bucket_display() {
        assert_eq!(FreshnessBucket::Fresh.to_string(), "fresh");
        assert_eq!(FreshnessBucket::Stale.to_string(), "stale");
    }

    #[test]
    fn retention_signal_display() {
        assert_eq!(RetentionSignal::Active.to_string(), "active");
        assert_eq!(
            RetentionSignal::ArchiveCandidate.to_string(),
            "archive_candidate"
        );
    }

    // -- Struct serialization tests --

    #[test]
    fn document_serializes_to_json() {
        let doc = Document {
            id: "doc_1".into(),
            content: "hello world".into(),
            path: "/tmp/test.md".into(),
            modified_at: 1000,
            indexed_at: 2000,
            freshness_bucket: "fresh".into(),
            retention_signal: "active".into(),
            parent_id: None,
            content_type: "prose".into(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        assert!(json.contains("\"id\":\"doc_1\""));
        assert!(json.contains("\"content\":\"hello world\""));
    }

    #[test]
    fn document_deserializes_with_defaults() {
        let json = r#"{"id":"d1","content":"text"}"#;
        let doc: Document = serde_json::from_str(json).unwrap();
        assert_eq!(doc.id, "d1");
        assert_eq!(doc.path, "");
        assert_eq!(doc.modified_at, 0);
        assert!(doc.parent_id.is_none());
    }

    #[test]
    fn search_result_serializes() {
        let sr = SearchResult {
            id: "sr_1".into(),
            score: 0.95,
            content: "match".into(),
            path: "/a.md".into(),
        };
        let json = serde_json::to_string(&sr).unwrap();
        assert!(json.contains("0.95"));
    }

    #[test]
    fn hybrid_result_default_scores_are_zero() {
        let json = r#"{"id":"h1","score":1.0}"#;
        let hr: HybridResult = serde_json::from_str(json).unwrap();
        assert_eq!(hr.bm25_score, 0.0);
        assert_eq!(hr.fts5_score, 0.0);
        assert_eq!(hr.semantic_score, 0.0);
        assert_eq!(hr.rerank_score, 0.0);
        assert!(hr.snippet.is_none());
    }

    // -- Constant value tests --

    #[test]
    fn constants_match_python_values() {
        assert!((RRF_K - 60.0).abs() < f64::EPSILON);
        assert_eq!(RERANK_TOP_N, 20);
        assert!((DECAY_LAMBDA - 0.03).abs() < f64::EPSILON);
        assert!((FREQ_DIVISOR - 20.0).abs() < f64::EPSILON);
        assert!((FREQ_BONUS_CAP - 0.3).abs() < f64::EPSILON);
        assert!((IMPORTANCE_CAP - 0.95).abs() < f64::EPSILON);
        assert!((DEFAULT_IMPORTANCE - 0.5).abs() < f64::EPSILON);
        assert_eq!(DEFAULT_BLOCK_LIMIT, 5000);
        assert!((BM25_K1 - 1.5).abs() < f64::EPSILON);
        assert!((BM25_B - 0.75).abs() < f64::EPSILON);
        assert_eq!(SNIPPET_MAX_LEN, 300);
        assert_eq!(PREVIEW_MAX_CHARS, 200);
        assert_eq!(SEMANTIC_BATCH_SIZE, 32);
        assert_eq!(SEMANTIC_MAX_CONTENT_CHARS, 4000);
        assert_eq!(CHUNKER_MAX_CHARS, 2000);
        assert_eq!(CHUNKER_OVERLAP_CHARS, 200);
        assert_eq!(JSON_BATCH_SIZE, 4096);
        assert_eq!(JSON_MAX_DEPTH, 50);
        assert_eq!(EMBEDDING_TIMEOUT_SECS, 120);
        assert_eq!(EMBEDDING_MAX_CONNECTIONS, 10);
        assert_eq!(FUZZY_MAX_EDIT_SHORT, 1);
        assert_eq!(FUZZY_MAX_EDIT_MEDIUM, 2);
        assert_eq!(FUZZY_MAX_EDIT_LONG, 3);
        assert_eq!(MEMORY_MAX_ENTRIES_DEFAULT, 2000);
        assert_eq!(MEMORY_MAX_BYTES_DEFAULT, 10_485_760);
        assert_eq!(MEMORY_PURGE_GRACE_DAYS_DEFAULT, 30);
        assert_eq!(MAINTENANCE_INTERVAL_MINUTES_DEFAULT, 30);
    }

    #[test]
    fn importance_escalation_thresholds_match_python() {
        assert_eq!(IMPORTANCE_ESCALATION.len(), 3);
        assert_eq!(IMPORTANCE_ESCALATION[0], (10, 0.05));
        assert_eq!(IMPORTANCE_ESCALATION[1], (25, 0.05));
        assert_eq!(IMPORTANCE_ESCALATION[2], (50, 0.05));
    }

    #[test]
    fn indexed_extensions_contains_expected() {
        assert!(INDEXED_EXTENSIONS.contains(&".md"));
        assert!(INDEXED_EXTENSIONS.contains(&".rs"));
        assert!(INDEXED_EXTENSIONS.contains(&".py"));
        assert!(INDEXED_EXTENSIONS.contains(&".ts"));
        assert!(INDEXED_EXTENSIONS.contains(&".go"));
        assert!(!INDEXED_EXTENSIONS.contains(&".exe"));
    }

    #[test]
    fn excluded_dirs_contains_expected() {
        assert!(EXCLUDED_DIRS.contains(&"node_modules"));
        assert!(EXCLUDED_DIRS.contains(&".git"));
        assert!(EXCLUDED_DIRS.contains(&"__pycache__"));
    }

    #[test]
    fn memory_type_serde_roundtrip() {
        let mt = MemoryType::ErrorPattern;
        let json = serde_json::to_string(&mt).unwrap();
        assert_eq!(json, "\"error-pattern\"");
        let parsed: MemoryType = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, MemoryType::ErrorPattern);
    }

    #[test]
    fn durability_serde_roundtrip() {
        let d = Durability::Candidate;
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(json, "\"candidate\"");
        let parsed: Durability = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, Durability::Candidate);
    }
}
