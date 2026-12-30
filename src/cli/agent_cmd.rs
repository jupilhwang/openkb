//! Agent-friendly CLI commands: query, get, list.

use std::sync::Arc;

use clap::Args;
use serde_json::{json, Value};

use crate::cli::formatter;
use crate::config::Config;
use crate::server::{
    boot_index_readonly, init_app_state, AgentGetParams, AgentListParams, AgentQueryParams,
    AppState, McpServer,
};

#[derive(Args, Debug)]
#[command(
    long_about = "High-quality one-shot hybrid search: query expansion (lex/vec/hyde) + RRF + reranker, with graceful BM25 fallback when services are unavailable.",
    after_help = "EXAMPLES:\n  openkb query 'how to deploy the service'\n  openkb query 'error handling' --top-k 10 --json\n  openkb query 'login bug' --no-expand --top-k 3"
)]
pub struct QueryArgs {
    /// Query string.
    #[arg(index = 1)]
    pub query: String,
    /// Collection: all (default), documents, or memory.
    #[arg(long, default_value = "all")]
    pub collection: String,
    /// Number of results.
    #[arg(long, default_value_t = 5)]
    pub top_k: usize,
    /// Disable lex/vec/hyde query expansion.
    #[arg(long)]
    pub no_expand: bool,
    /// Weight of original query lists (default 2.0).
    #[arg(long)]
    pub query_weight: Option<f64>,
    /// Project filter for memory hits.
    #[arg(long)]
    pub project: Option<String>,
}

#[derive(Args, Debug)]
#[command(
    long_about = "Get full content of a document, resource URI, or memory block. Supports line ranges and chunk selection with neighboring chunk context plus metadata.",
    after_help = "EXAMPLES:\n  openkb get ~/Documents/guide.md\n  openkb get file:///Users/you/Documents/guide.md --lines 10:40\n  openkb get ~/Documents/guide.md --chunk 1 --json\n  openkb get ErrorPattern_login"
)]
pub struct GetArgs {
    /// Document id, file path (~/path or file:// URI), or memory label.
    #[arg(index = 1)]
    pub target: String,
    /// Line range A:B (1-based inclusive).
    #[arg(long)]
    pub lines: Option<String>,
    /// Chunk index (0-based, ~900-token structured chunks).
    #[arg(long)]
    pub chunk: Option<usize>,
}

#[derive(Args, Debug)]
#[command(
    long_about = "List resources, indexed documents, or memory blocks.",
    after_help = "EXAMPLES:\n  openkb list\n  openkb list docs --limit 50 --json\n  openkb list memory --project myproj"
)]
pub struct ListArgs {
    /// One of resources, docs, memory, all.
    #[arg(default_value = "resources")]
    pub kind: String,
    /// Maximum entries.
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    /// Project filter for memory.
    #[arg(long)]
    pub project: Option<String>,
}

async fn build_state(config: &Config, with_docs: bool) -> anyhow::Result<Arc<AppState>> {
    let state = init_app_state(config.clone())?;
    if with_docs {
        boot_index_readonly(state.clone()).await;
    }
    Ok(state)
}

fn emit(
    server_output: String,
    json_output: bool,
    text_formatter: fn(&Value) -> String,
) -> anyhow::Result<()> {
    let value: Value = serde_json::from_str(&server_output)
        .unwrap_or_else(|_| json!({"status":"ok","result": server_output}));
    if json_output {
        formatter::print_json(&value);
    } else if value["status"] == "error" {
        formatter::print_text(value["error"].as_str().unwrap_or("error"));
    } else {
        formatter::print_text(&text_formatter(&value));
    }
    if value["status"] == "error" {
        anyhow::bail!("command failed");
    }
    Ok(())
}

fn results_text(value: &Value) -> String {
    let results = value["results"].as_array().cloned().unwrap_or_default();
    if results.is_empty() {
        return "No results".to_string();
    }
    results
        .iter()
        .enumerate()
        .map(|(i, r)| format_hit(i + 1, r))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_hit(index: usize, hit: &Value) -> String {
    let title = hit["title"].as_str().or(hit["id"].as_str()).unwrap_or("?");
    let score = hit["score"].as_f64().unwrap_or(0.0);
    let loc = hit["uri"].as_str().or(hit["path"].as_str()).unwrap_or("");
    let mut lines = vec![format!("{index}. {title} ({score:.4}) {loc}")];
    if let Some(snippet) = hit["snippet"].as_str() {
        let short: String = snippet.chars().take(240).collect();
        lines.push(format!("   {}", short.replace('\n', " ")));
    }
    if let Some(meta) = hit["metadata"].as_object() {
        if let Some(ctx) = meta.get("context").and_then(|c| c.as_str()) {
            lines.push(format!("   context: {ctx}"));
        }
        if let Some(variants) = meta.get("variants").and_then(|v| v.as_array()) {
            let labels: Vec<&str> = variants.iter().filter_map(|v| v.as_str()).collect();
            if !labels.is_empty() {
                lines.push(format!("   variants: {}", labels.join(", ")));
            }
        }
    }
    lines.join("\n")
}

fn get_text(value: &Value) -> String {
    let Some(hit) = value["results"].as_array().and_then(|a| a.first()) else {
        return "Not found".to_string();
    };
    let title = hit["title"].as_str().unwrap_or("");
    let loc = hit["uri"].as_str().or(hit["path"].as_str()).unwrap_or("");
    let mut out = format!("{title}\n{loc}");
    if let Some(meta) = hit["metadata"].as_object() {
        if let Some(desc) = meta.get("description").and_then(|d| d.as_str()) {
            if !desc.is_empty() {
                out.push_str(&format!("\nDescription: {desc}"));
            }
        }
        if let Some(tags) = meta.get("tags").and_then(|t| t.as_array()) {
            let labels: Vec<&str> = tags.iter().filter_map(|t| t.as_str()).collect();
            if !labels.is_empty() {
                out.push_str(&format!("\nTags: {}", labels.join(", ")));
            }
        }
    }
    out.push_str("\n\n");
    out.push_str(hit["snippet"].as_str().unwrap_or(""));
    out
}

pub async fn execute_query(args: &QueryArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    execute_query_with_config(&config, args, json_output).await
}

pub async fn execute_query_with_config(
    config: &Config,
    args: &QueryArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let state = build_state(config, true).await?;
    let server = McpServer::new(state);
    let params = AgentQueryParams {
        query: args.query.clone(),
        collection: Some(args.collection.clone()),
        top_k: Some(args.top_k as i64),
        expand: Some(!args.no_expand),
        query_weight: args.query_weight,
        min_importance: None,
        max_age_days: None,
        tags: None,
        project: args.project.clone(),
    };
    let out = server.handle_agent_query(params).await;
    emit(out, json_output, results_text)
}

pub async fn execute_get(args: &GetArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    execute_get_with_config(&config, args, json_output).await
}

pub async fn execute_get_with_config(
    config: &Config,
    args: &GetArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let is_memory_hint = args.target.starts_with("memory://");
    let state = build_state(config, !is_memory_hint).await?;
    let server = McpServer::new(state);
    let params = AgentGetParams {
        target: Some(args.target.clone()),
        uri: None,
        id: None,
        label: args.target.strip_prefix("memory://").map(String::from),
        lines: args.lines.clone(),
        chunk: args.chunk,
    };
    let out = server.handle_agent_get(params).await;
    emit(out, json_output, get_text)
}

pub async fn execute_list(args: &ListArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    execute_list_with_config(&config, args, json_output).await
}

pub async fn execute_list_with_config(
    config: &Config,
    args: &ListArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let with_docs = matches!(args.kind.as_str(), "docs" | "documents" | "all");
    let state = build_state(config, with_docs).await?;
    let server = McpServer::new(state);
    let params = AgentListParams {
        kind: Some(args.kind.clone()),
        collection: None,
        limit: Some(args.limit as i64),
        project: args.project.clone(),
        tags: None,
    };
    let out = server.handle_agent_list(params).await;
    emit(out, json_output, results_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_config(dir: &std::path::Path) -> Config {
        Config {
            search_root: dir.to_path_buf(),
            db_path: dir.join("index.sqlite"),
            cache_dir: dir.to_path_buf(),
            vfs_root: dir.join("vfs"),
            embedding_model: "m".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "r".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "e".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        }
    }

    fn parse(args: &[&str]) -> crate::cli::Cli {
        use clap::Parser;
        crate::cli::Cli::try_parse_from(args).unwrap()
    }

    #[test]
    fn parses_query_get_list() {
        let cli = parse(&[
            "openkb",
            "query",
            "hello",
            "--no-expand",
            "--top-k",
            "3",
            "--json",
        ]);
        assert!(cli.json);
        match cli.command {
            crate::cli::Commands::Query(ref a) => {
                assert_eq!(a.query, "hello");
                assert!(a.no_expand);
                assert_eq!(a.top_k, 3);
            }
            other => panic!("expected Query, got {other:?}"),
        }
        let cli = parse(&["openkb", "get", "docs/a.md", "--lines", "1:5"]);
        match cli.command {
            crate::cli::Commands::Get(ref a) => {
                assert_eq!(a.target, "docs/a.md");
                assert_eq!(a.lines.as_deref(), Some("1:5"));
            }
            other => panic!("expected Get, got {other:?}"),
        }
        let cli = parse(&["openkb", "list", "memory", "--limit", "7"]);
        match cli.command {
            crate::cli::Commands::List(ref a) => {
                assert_eq!(a.kind, "memory");
                assert_eq!(a.limit, 7);
            }
            other => panic!("expected List, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn query_get_list_with_config_work() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = temp_config(dir.path());
        std::fs::write(dir.path().join("notes.md"), "alpha unique_token content").unwrap();
        let query = QueryArgs {
            query: "unique_token".into(),
            collection: "documents".into(),
            top_k: 5,
            no_expand: true,
            query_weight: None,
            project: None,
        };
        execute_query_with_config(&config, &query, true)
            .await
            .unwrap();
        let conn = rusqlite::Connection::open(&config.db_path).unwrap();
        let stored: i64 = conn
            .query_row("SELECT COUNT(*) FROM documents", [], |r| r.get(0))
            .unwrap_or(0);
        assert_eq!(
            stored, 0,
            "CLI query must not write SEARCH_ROOT files into the shared index"
        );

        let get = GetArgs {
            target: dir.path().join("notes.md").to_string_lossy().into_owned(),
            lines: Some("1:1".into()),
            chunk: None,
        };
        execute_get_with_config(&config, &get, true).await.unwrap();

        let list = ListArgs {
            kind: "docs".into(),
            limit: 10,
            project: None,
        };
        execute_list_with_config(&config, &list, true)
            .await
            .unwrap();
    }
}
