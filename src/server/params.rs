//! Tool parameter structs for MCP server tools.
//!
//! These structs define the JSON schema for tool inputs.

use rmcp::schemars;

/// Custom deserialization for fields that should be strings but may arrive as
/// objects from MCP clients. Extracts a string from common keys, or falls back
/// to the JSON representation.
mod coerce {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    /// Deserialize a field that should be a string.
    /// Accepts: string (direct), object (extracts from common keys), or null/missing.
    pub fn string_or_none<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let val = Option::<Value>::deserialize(deserializer)?;

        match val {
            Some(Value::String(s)) => Ok(Some(s)),
            Some(Value::Object(map)) => {
                // Try common key names to extract the string value
                for key in &[
                    "filePath", "name", "path", "value", "label", "trigger", "project",
                ] {
                    if let Some(Value::String(s)) = map.get(*key) {
                        return Ok(Some(s.clone()));
                    }
                }
                // Serialize the object as a string representation
                Ok(Some(serde_json::to_string(&map).unwrap_or_default()))
            }
            Some(Value::Number(n)) => Ok(Some(n.to_string())),
            Some(Value::Bool(b)) => Ok(Some(b.to_string())),
            Some(Value::Array(a)) => Ok(Some(serde_json::to_string(&a).unwrap_or_default())),
            None => Ok(None),
            _ => Ok(None),
        }
    }
}

/// Parameters for the `search` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct SearchParams {
    /// Search query text.
    #[schemars(description = "Search query text")]
    pub query: Option<String>,
    /// Collection to search: 'documents', 'memory', or 'all'.
    #[schemars(description = "Collection: 'documents' (default), 'memory', or 'all'")]
    pub collection: Option<String>,
    /// Search mode: 'hybrid' (default), 'bm25', 'relevance', 'fts', 'semantic', or 'expanded'.
    #[schemars(
        description = "Mode: 'hybrid' (default), 'bm25', 'relevance', 'fts', 'semantic', or 'expanded'"
    )]
    pub mode: Option<String>,
    /// Enable query expansion (2 variants, RRF).
    #[schemars(description = "Enable query expansion (default from config)")]
    pub expand: Option<bool>,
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
        description = "Action: get, set, delete, list, search, update, replace, consolidate, stats, related, unarchive, recall, handoff, distill, promote, auto-promote, supersede, review, dismiss"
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
    #[serde(default, deserialize_with = "coerce::string_or_none")]
    pub project: Option<String>,
    /// Block description.
    #[schemars(description = "Block description")]
    pub description: Option<String>,
    /// Positive byte limit for block content.
    #[schemars(description = "Positive byte limit")]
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
    #[schemars(
        description = "Related block references",
        schema_with = "schema_overrides::related_to_schema"
    )]
    pub related_to: Option<Vec<serde_json::Value>>,
    /// Memory type classification.
    #[schemars(description = "Memory type")]
    pub memory_type: Option<String>,
    /// Durability level.
    #[schemars(description = "Durability: transient, candidate, durable")]
    pub durability: Option<String>,
    /// Prediction or claim to verify later.
    #[schemars(description = "Prediction or claim to verify later")]
    pub prediction: Option<String>,
    /// Verification deadline (YYYY-MM-DD or RFC 3339).
    #[schemars(description = "Verification deadline: YYYY-MM-DD or RFC 3339 timestamp")]
    pub verify_by: Option<String>,
    /// Observed verification outcome; unset or 'pending' stays open.
    #[schemars(description = "Observed verification outcome; unset or 'pending' stays open")]
    pub outcome: Option<String>,
    /// Dry-run mode for auto-promote.
    #[schemars(description = "Dry-run mode (evaluate but don't promote)")]
    pub dry_run: Option<bool>,
    /// Include event-log blocks.
    #[schemars(description = "Include event-log blocks")]
    pub include_event_logs: Option<bool>,
    /// Recall trigger name.
    #[schemars(
        description = "Recall trigger: session_start, before_task, before_delegate, on_failure"
    )]
    #[serde(default, deserialize_with = "coerce::string_or_none")]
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
    #[schemars(
        description = "JSON source value (for compress action)",
        schema_with = "schema_overrides::any_value_schema"
    )]
    pub source: Option<serde_json::Value>,
    /// Max chars for compress summary (default 120). Merged from ctx_meta.
    #[schemars(description = "Max chars for summary (compress action, default 120)")]
    pub max_chars: Option<u32>,
}

/// Parameters for the `openkb_search` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AgentSearchParams {
    /// Natural-language or keyword query.
    #[schemars(description = "Search query text")]
    pub query: Option<String>,
    /// Collection: documents, memory, or all (default all).
    #[schemars(description = "Collection: documents, memory, or all (default all)")]
    pub collection: Option<String>,
    /// Filter by kind/source/content type (e.g. document, memory, md, db).
    #[schemars(description = "Filter by kind/source/content type")]
    pub kind: Option<String>,
    /// Filter by tags (ALL must match).
    #[schemars(description = "Filter by tags")]
    pub tags: Option<Vec<String>>,
    /// Filter memory blocks by project.
    #[schemars(description = "Project filter for memory")]
    pub project: Option<String>,
    /// Mode: bm25, relevance, fts, semantic, hybrid (default), expanded.
    #[schemars(
        description = "Search mode: bm25, relevance, fts, semantic, hybrid (default), expanded"
    )]
    pub mode: Option<String>,
    /// Maximum results to return.
    #[schemars(description = "Top K results (default 5)")]
    pub top_k: Option<i64>,
    /// Alias for top_k.
    #[schemars(description = "Alias for top_k")]
    pub limit: Option<i64>,
    /// Enable query expansion (default true for hybrid when services available).
    #[schemars(description = "Enable query expansion (auto with graceful fallback)")]
    pub expand: Option<bool>,
    /// Minimum memory importance threshold.
    #[schemars(description = "Minimum memory importance")]
    pub min_importance: Option<f64>,
    /// Maximum memory age in days.
    #[schemars(description = "Maximum memory age in days")]
    pub max_age_days: Option<i64>,
    /// Enable decay-aware memory scoring.
    #[schemars(description = "Decay-aware memory scoring")]
    pub decay_aware: Option<bool>,
    /// Path patterns to exclude from document results.
    #[schemars(description = "Path patterns to exclude")]
    pub path_excludes: Option<Vec<String>>,
}

/// Parameters for the `openkb_query` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AgentQueryParams {
    /// Original query text.
    #[schemars(description = "Original query text")]
    pub query: String,
    /// Collection: documents, memory, or all (default all).
    #[schemars(description = "Collection: documents, memory, or all (default all)")]
    pub collection: Option<String>,
    /// Maximum results.
    #[schemars(description = "Top K results (default 5)")]
    pub top_k: Option<i64>,
    /// Enable lex/vec/hyde query expansion (default true).
    #[schemars(description = "Enable query expansion (default true)")]
    pub expand: Option<bool>,
    /// Weight applied to the original query lists (default 2.0).
    #[schemars(description = "Weight for original query (default 2.0)")]
    pub query_weight: Option<f64>,
    /// Minimum memory importance.
    #[schemars(description = "Minimum memory importance")]
    pub min_importance: Option<f64>,
    /// Maximum memory age in days.
    #[schemars(description = "Maximum memory age in days")]
    pub max_age_days: Option<i64>,
    /// Filter by tags.
    #[schemars(description = "Filter by tags")]
    pub tags: Option<Vec<String>>,
    /// Filter memory by project.
    #[schemars(description = "Project filter for memory")]
    pub project: Option<String>,
}

/// Parameters for the `openkb_get` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AgentGetParams {
    /// Document id, file path (~/path, file:// URI), or memory label.
    #[schemars(description = "Document id, file path (~/path or file:// URI), or memory label")]
    pub target: Option<String>,
    /// Explicit URI (alias for target).
    #[schemars(description = "URI to fetch")]
    pub uri: Option<String>,
    /// Explicit document id (alias for target).
    #[schemars(description = "Document id to fetch")]
    pub id: Option<String>,
    /// Memory block label.
    #[schemars(description = "Memory block label")]
    pub label: Option<String>,
    /// Line range A:B (1-based inclusive).
    #[schemars(description = "Line range A:B (1-based inclusive)")]
    pub lines: Option<String>,
    /// Chunk index (0-based) using ~900-token structured chunking.
    #[schemars(description = "Chunk index (0-based)")]
    pub chunk: Option<usize>,
}

/// Parameters for the `openkb_add` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AgentAddParams {
    /// Source path, URL, sqlite://, or postgres:// URL.
    #[schemars(description = "Source path, URL, sqlite:// or postgres:// URL")]
    pub source: Option<String>,
    /// Local path alias.
    #[schemars(description = "Local path alias for source")]
    pub path: Option<String>,
    /// Target path under resources.
    #[schemars(description = "Target URI")]
    pub to: Option<String>,
    /// Description metadata.
    #[schemars(description = "Description metadata")]
    pub description: Option<String>,
    /// Tags metadata.
    #[schemars(description = "Tags metadata")]
    pub tags: Option<Vec<String>>,
    /// Watch interval in minutes.
    #[schemars(description = "Watch interval in minutes")]
    pub watch_interval: Option<f64>,
    /// Crawl a website starting from source URL.
    #[schemars(description = "Crawl a website")]
    pub site: Option<bool>,
    /// Crawl depth.
    #[schemars(description = "Crawl depth")]
    pub depth: Option<u32>,
    /// Maximum pages.
    #[schemars(description = "Maximum pages")]
    pub max_pages: Option<usize>,
    /// Delay between crawl requests in ms.
    #[schemars(description = "Crawl delay in ms")]
    pub delay_ms: Option<u64>,
    /// Path prefix restriction for crawling.
    #[schemars(description = "Crawl path prefix restriction")]
    pub same_prefix: Option<String>,
    /// Use sitemap.xml when crawling.
    #[schemars(description = "Use sitemap.xml when crawling")]
    pub sitemap: Option<bool>,
    /// Read-only SQL SELECT query for db sources.
    #[schemars(description = "Read-only SQL SELECT query")]
    pub query: Option<String>,
    /// Table name for db sources.
    #[schemars(description = "Table name for db sources")]
    pub table: Option<String>,
    /// Env var name containing a database URL.
    #[schemars(description = "Env var holding database URL")]
    pub url_env: Option<String>,
    /// Database URL (sqlite:// or postgres://).
    #[schemars(description = "Database URL")]
    pub db_url: Option<String>,
    /// File/directory names to skip during directory ingest (repeatable).
    #[schemars(description = "File or directory names to exclude (repeatable)")]
    pub exclude: Option<Vec<String>>,
    /// Connector id (built-in or external plugin).
    #[schemars(description = "Connector id (built-in or external plugin)")]
    pub connector: Option<String>,
    /// Connector-specific options as a JSON object.
    #[schemars(
        description = "Connector-specific options (JSON object)",
        schema_with = "schema_overrides::any_value_schema"
    )]
    pub params: Option<serde_json::Value>,
}

/// Parameters for the `openkb_list` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct AgentListParams {
    /// Kind: resources (default), docs, memory, or all.
    #[schemars(description = "Kind: resources (default), docs, memory, or all")]
    pub kind: Option<String>,
    /// Alias for kind.
    #[schemars(description = "Alias for kind")]
    pub collection: Option<String>,
    /// Maximum entries.
    #[schemars(description = "Maximum entries (default 20)")]
    pub limit: Option<i64>,
    /// Filter memory by project.
    #[schemars(description = "Project filter")]
    pub project: Option<String>,
    /// Filter by tags.
    #[schemars(description = "Tag filter")]
    pub tags: Option<Vec<String>>,
}

/// Parameters for the `workspace` tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct WorkspaceParams {
    /// Action to perform.
    #[schemars(
        description = "Action: list, tree, read, write, glob, grep, find, ingest, resources, watches, cancel_watch, refresh, skills, skill, skill_search, peers, peer_get, peer_set, peer_delete, peer_classify"
    )]
    pub action: String,
    /// VFS path (e.g. 'resources/docs/a.md').
    #[schemars(description = "VFS path")]
    pub uri: Option<String>,
    /// Local filesystem path (alias for uri on reads).
    #[schemars(description = "Local filesystem path")]
    pub path: Option<String>,
    /// Content to write.
    #[schemars(description = "Content to write")]
    pub content: Option<String>,
    /// Glob or regex pattern.
    #[schemars(description = "Glob or regex pattern")]
    pub pattern: Option<String>,
    /// Search query.
    #[schemars(description = "Search query")]
    pub query: Option<String>,
    /// Resource source (local path, URL, or git URL).
    #[schemars(description = "Resource source")]
    pub source: Option<String>,
    /// Target URI for ingestion.
    #[schemars(description = "Target URI")]
    pub to: Option<String>,
    /// Description metadata.
    #[schemars(description = "Description")]
    pub description: Option<String>,
    /// Tags metadata.
    #[schemars(description = "Tags")]
    pub tags: Option<Vec<String>>,
    /// Crawl whole site for URL ingestion.
    #[schemars(description = "Crawl whole site (URL sources)")]
    pub site: Option<bool>,
    /// Watch interval in minutes (0 = no watch).
    #[schemars(description = "Watch interval in minutes")]
    pub watch_interval: Option<f64>,
    /// Maximum tree depth.
    #[schemars(description = "Maximum tree depth")]
    pub max_depth: Option<usize>,
    /// Maximum results.
    #[schemars(description = "Maximum results")]
    pub limit: Option<usize>,
    /// Skill or peer name.
    #[schemars(description = "Skill or peer name")]
    pub name: Option<String>,
    /// Peer identifier.
    #[schemars(description = "Peer identifier")]
    pub peer_id: Option<String>,
    /// Peer namespace.
    #[schemars(description = "Peer namespace")]
    pub namespace: Option<String>,
    /// Crawl depth (0 = single page).
    #[schemars(description = "Crawl depth for site ingestion")]
    pub depth: Option<u32>,
    /// Maximum pages to crawl/fetch.
    #[schemars(description = "Maximum pages for crawl/feed/sitemap ingestion")]
    pub max_pages: Option<usize>,
    /// Delay between crawl requests in ms (default 1000).
    #[schemars(description = "Delay between crawl requests in milliseconds")]
    pub delay_ms: Option<u64>,
    /// Restrict crawling to a URL path prefix.
    #[schemars(description = "Restrict crawl to URL path prefix")]
    pub same_prefix: Option<String>,
    /// Use sitemap.xml when crawling (default true).
    #[schemars(description = "Use sitemap.xml when crawling (default true)")]
    pub sitemap: Option<bool>,
    /// Table name for database sources.
    #[schemars(description = "Table name for db sources")]
    pub table: Option<String>,
    /// Environment variable holding a database URL.
    #[schemars(description = "Env var name containing the database URL")]
    pub url_env: Option<String>,
    /// Database URL (sqlite:// or postgres://).
    #[schemars(description = "Database URL (sqlite:// or postgres://)")]
    pub db_url: Option<String>,
    /// File/directory names to skip during directory ingest (repeatable).
    #[schemars(description = "File or directory names to exclude (repeatable)")]
    pub exclude: Option<Vec<String>>,
    /// Connector id (built-in or external plugin).
    #[schemars(description = "Connector id (built-in or external plugin)")]
    pub connector: Option<String>,
    /// Connector-specific options as a JSON object.
    #[schemars(
        description = "Connector-specific options (JSON object)",
        schema_with = "schema_overrides::any_value_schema"
    )]
    pub params: Option<serde_json::Value>,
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

/// Custom schema generators for OpenAI-compatible schemas.
///
/// `serde_json::Value` generates `true` (boolean schema) via schemars, which
/// OpenAI's function-calling API rejects with errors like
/// `array schema items is not an object`. These overrides produce proper
/// object schemas instead.
mod schema_overrides {
    use rmcp::schemars::r#gen::SchemaGenerator;
    use rmcp::schemars::schema::{
        ArrayValidation, InstanceType, Schema, SchemaObject, SingleOrVec,
    };

    /// Schema for `Option<Vec<serde_json::Value>>` — produces
    /// `{"type": ["array", "null"], "items": {"type": "object"}}`.
    pub fn related_to_schema(_gen: &mut SchemaGenerator) -> Schema {
        let item_schema = Schema::Object(SchemaObject {
            instance_type: Some(SingleOrVec::Single(Box::new(InstanceType::Object))),
            ..Default::default()
        });
        Schema::Object(SchemaObject {
            instance_type: Some(SingleOrVec::Vec(vec![
                InstanceType::Array,
                InstanceType::Null,
            ])),
            array: Some(Box::new(ArrayValidation {
                items: Some(SingleOrVec::Single(Box::new(item_schema))),
                ..Default::default()
            })),
            ..Default::default()
        })
    }

    /// Schema for `Option<serde_json::Value>` — produces `{}` (any type), as
    /// an object schema rather than the boolean schema `true` that OpenAI
    /// rejects in nested positions.
    pub fn any_value_schema(_gen: &mut SchemaGenerator) -> Schema {
        Schema::Object(SchemaObject::default())
    }
}

#[cfg(test)]
mod coerce_tests {
    use super::MemoryParams;

    #[test]
    fn trigger_as_string_deserializes() {
        let json = r#"{"action": "recall", "trigger": "session_start"}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert_eq!(params.trigger.as_deref(), Some("session_start"));
    }

    #[test]
    fn trigger_as_object_extracts_file_path() {
        let json =
            r#"{"action": "recall", "trigger": {"filePath": "/Users/jhwang/.config/opencode"}}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert_eq!(
            params.trigger.as_deref(),
            Some("/Users/jhwang/.config/opencode")
        );
    }

    #[test]
    fn trigger_as_null_is_none() {
        let json = r#"{"action": "recall", "trigger": null}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert!(params.trigger.is_none());
    }

    #[test]
    fn trigger_missing_is_none() {
        let json = r#"{"action": "recall"}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert!(params.trigger.is_none());
    }

    #[test]
    fn project_as_object_extracts_name() {
        let json = r#"{"action": "set", "project": {"name": "my-project"}}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert_eq!(params.project.as_deref(), Some("my-project"));
    }

    #[test]
    fn project_as_string_deserializes() {
        let json = r#"{"action": "set", "project": "my-project"}"#;
        let params: MemoryParams = serde_json::from_str(json).unwrap();
        assert_eq!(params.project.as_deref(), Some("my-project"));
    }
}

#[cfg(test)]
mod schema_overrides_tests {
    use super::{MemoryParams, SystemParams};
    use rmcp::schemars::schema_for;

    #[test]
    fn related_to_items_is_object_not_boolean() {
        let schema = schema_for!(MemoryParams);
        let v = serde_json::to_value(&schema).expect("serialize schema");
        let related = &v["properties"]["related_to"];
        // Must be array|null with object items
        assert_eq!(related["type"], serde_json::json!(["array", "null"]));
        assert!(
            related["items"].is_object(),
            "items must be an object schema, got: {}",
            related["items"]
        );
        assert_eq!(related["items"]["type"], "object");
    }

    #[test]
    fn source_is_object_not_boolean() {
        let schema = schema_for!(SystemParams);
        let v = serde_json::to_value(&schema).expect("serialize schema");
        let source = &v["properties"]["source"];
        // Must be an object schema (possibly empty `{}`), not a boolean `true`.
        assert!(
            source.is_object(),
            "source schema must be an object, got: {}",
            source
        );
    }
}
