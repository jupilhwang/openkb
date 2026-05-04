//! Tool parameter structs for MCP server tools.
//!
//! These structs define the JSON schema for tool inputs.

use rmcp::schemars;

/// Parameters for the `search` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SearchParams {
    /// Search query text.
    #[schemars(description = "Search query text")]
    pub query: Option<String>,
    /// Collection to search: 'documents', 'memory', or 'all'.
    #[schemars(description = "Collection: 'documents' (default), 'memory', or 'all'")]
    pub collection: Option<String>,
    /// Search mode: 'hybrid', 'bm25', or 'semantic'.
    #[schemars(description = "Mode: 'hybrid' (default), 'bm25', or 'semantic'")]
    pub mode: Option<String>,
    /// Maximum results to return.
    #[schemars(description = "Maximum results (default 5)")]
    pub limit: Option<i64>,
    /// Retrieve a specific document by ID.
    #[schemars(description = "Retrieve specific document by ID")]
    pub doc_id: Option<String>,
    /// Filter by tags.
    #[schemars(description = "Filter by tags")]
    pub tags: Option<Vec<String>>,
    /// Minimum importance threshold.
    #[schemars(description = "Minimum importance threshold")]
    pub min_importance: Option<f64>,
    /// Maximum age in days.
    #[schemars(description = "Maximum age in days")]
    pub max_age_days: Option<i64>,
    /// Enable decay-aware scoring.
    #[schemars(description = "Enable decay-aware scoring")]
    pub decay_aware: Option<bool>,
    /// Path patterns to exclude.
    #[schemars(description = "Path patterns to exclude from results")]
    pub path_excludes: Option<Vec<String>>,
    /// Filter by project name.
    #[schemars(description = "Filter by project name")]
    pub project: Option<String>,
}

/// Parameters for the `memory` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct MemoryParams {
    /// Action to perform.
    #[schemars(
        description = "Action: get, set, delete, list, search, update, replace, consolidate, stats, related, unarchive, recall, handoff, distill, promote"
    )]
    pub action: String,
    /// Block label.
    #[schemars(description = "Memory block label")]
    pub label: Option<String>,
    /// Block content.
    #[schemars(description = "Block content")]
    pub content: Option<String>,
    /// Scope: 'global', 'project', or 'all'.
    #[schemars(description = "Scope: 'global', 'project', or 'all'")]
    pub scope: Option<String>,
    /// Project name.
    #[schemars(description = "Project name")]
    pub project: Option<String>,
    /// Block description.
    #[schemars(description = "Block description")]
    pub description: Option<String>,
    /// Character limit for block content.
    #[schemars(description = "Character limit")]
    pub limit: Option<i64>,
    /// Tags for filtering or assignment.
    #[schemars(description = "Tags")]
    pub tags: Option<Vec<String>>,
    /// Search query (for search action).
    #[schemars(description = "Search query")]
    pub query: Option<String>,
    /// Old string for replace action.
    #[schemars(description = "Old string to replace")]
    pub old_str: Option<String>,
    /// New string for replace action.
    #[schemars(description = "New string replacement")]
    pub new_str: Option<String>,
    /// Clear project assignment.
    #[schemars(description = "Clear project assignment")]
    pub clear_project: Option<bool>,
    /// Importance value (0.0-1.0).
    #[schemars(description = "Importance (0.0-1.0)")]
    pub importance: Option<f64>,
    /// Enable decay-aware scoring.
    #[schemars(description = "Enable decay-aware scoring")]
    pub decay_aware: Option<bool>,
    /// Minimum importance threshold.
    #[schemars(description = "Minimum importance threshold")]
    pub min_importance: Option<f64>,
    /// Include archived blocks.
    #[schemars(description = "Include archived blocks")]
    pub include_archived: Option<bool>,
    /// Related block references.
    #[schemars(description = "Related block references")]
    pub related_to: Option<Vec<serde_json::Value>>,
    /// Memory type classification.
    #[schemars(description = "Memory type")]
    pub memory_type: Option<String>,
    /// Durability level.
    #[schemars(description = "Durability: transient, candidate, durable")]
    pub durability: Option<String>,
    /// Include event-log blocks.
    #[schemars(description = "Include event-log blocks")]
    pub include_event_logs: Option<bool>,
    /// Recall trigger name.
    #[schemars(
        description = "Recall trigger: session_start, before_task, before_delegate, on_failure"
    )]
    pub trigger: Option<String>,
    /// Title (deprecated, kept for backwards compat).
    #[schemars(description = "Title (deprecated)")]
    pub title: Option<String>,
    /// Body (deprecated, kept for backwards compat).
    #[schemars(description = "Body (deprecated)")]
    pub body: Option<String>,
    /// Top-K events for recall (1-100, default 10). Merged from ctx_resume.
    #[schemars(description = "Top-K events for recall (1-100, default 10)")]
    pub k: Option<u32>,
    /// RFC3339 timestamp filter for recall. Merged from ctx_resume.
    #[schemars(description = "RFC3339 timestamp filter for recall")]
    pub since: Option<String>,
}

/// Parameters for the `system` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SystemParams {
    /// Action to perform.
    #[schemars(
        description = "Action: 'index', 'onboarding', 'check_onboarding', 'maintenance', 'status', 'compress', 'doctor', or 'stats'"
    )]
    pub action: String,
    /// Path for index/onboarding actions.
    #[schemars(description = "Directory path")]
    pub path: Option<String>,
    /// Project name.
    #[schemars(description = "Project name")]
    pub project: Option<String>,
    /// JSON source for compress action. Merged from ctx_meta.
    #[schemars(description = "JSON source value (for compress action)")]
    pub source: Option<serde_json::Value>,
    /// Max chars for compress summary (default 120). Merged from ctx_meta.
    #[schemars(description = "Max chars for summary (compress action, default 120)")]
    pub max_chars: Option<u32>,
}

/// Parameters for the `ctx_execute` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CtxExecuteParams {
    /// Script language: 'bash' or 'python'.
    #[schemars(description = "Script language: 'bash' or 'python'")]
    pub lang: String,
    /// Script body to execute in the sandbox.
    #[schemars(description = "Script body to execute (must be non-empty)")]
    pub script: String,
    /// Wall-clock timeout in milliseconds (default 30000, max 300000).
    #[schemars(description = "Timeout in ms (default 30000, max 300000)")]
    pub timeout_ms: Option<u64>,
}

/// Parameters for the `ctx_fetch` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct CtxFetchParams {
    /// Execution artifact handle in `sha256:<64-hex>` format.
    #[schemars(description = "Execution artifact handle: sha256:<64 lowercase hex chars>")]
    pub handle: String,
}
