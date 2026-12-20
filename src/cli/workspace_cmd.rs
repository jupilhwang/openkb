//! Workspace subcommand — VFS, resources, skills, and peers operations.

use clap::Args;
use serde_json::json;

use crate::cli::formatter;
use crate::config::Config;
use crate::server::{execute_workspace, WorkspaceParams};

/// Arguments for the `workspace` subcommand.
#[derive(Args, Debug)]
pub struct WorkspaceArgs {
    /// Action to perform (list, tree, read, write, glob, grep, find, ingest, resources, watches, cancel_watch, refresh, skills, skill, skill_search, peers, peer_get, peer_set, peer_delete, peer_classify).
    #[arg(long)]
    pub action: String,
    /// VFS URI.
    #[arg(long)]
    pub uri: Option<String>,
    /// Local filesystem path.
    #[arg(long)]
    pub path: Option<String>,
    /// Content to write.
    #[arg(long)]
    pub content: Option<String>,
    /// Glob or regex pattern.
    #[arg(long)]
    pub pattern: Option<String>,
    /// Search query.
    #[arg(long)]
    pub query: Option<String>,
    /// Resource source (path, URL, or git URL).
    #[arg(long)]
    pub source: Option<String>,
    /// Target URI for ingestion.
    #[arg(long)]
    pub to: Option<String>,
    /// Description metadata.
    #[arg(long)]
    pub description: Option<String>,
    /// Tags metadata as JSON array.
    #[arg(long)]
    pub tags: Option<String>,
    /// Crawl whole site for URL ingestion.
    #[arg(long)]
    pub site: bool,
    /// Watch interval in minutes.
    #[arg(long)]
    pub watch_interval: Option<f64>,
    /// Maximum tree depth.
    #[arg(long)]
    pub max_depth: Option<usize>,
    /// Maximum results.
    #[arg(long)]
    pub limit: Option<usize>,
    /// Skill or peer name.
    #[arg(long)]
    pub name: Option<String>,
    /// Peer identifier.
    #[arg(long)]
    pub peer_id: Option<String>,
    /// Peer namespace.
    #[arg(long)]
    pub namespace: Option<String>,
    /// Crawl depth for site ingestion.
    #[arg(long)]
    pub depth: Option<u32>,
    /// Maximum pages for crawl/feed/sitemap ingestion.
    #[arg(long)]
    pub max_pages: Option<usize>,
    /// Delay between crawl requests in ms.
    #[arg(long)]
    pub delay_ms: Option<u64>,
    /// Restrict crawling to a URL path prefix.
    #[arg(long)]
    pub same_prefix: Option<String>,
    /// Use sitemap.xml when crawling (pass --sitemap false to disable).
    #[arg(long)]
    pub sitemap: Option<bool>,
    /// Table name for database sources.
    #[arg(long)]
    pub table: Option<String>,
    /// Env var name containing a database URL.
    #[arg(long)]
    pub url_env: Option<String>,
    /// Database URL (sqlite:// or postgres://).
    #[arg(long)]
    pub db_url: Option<String>,
    /// File or directory name to skip during directory ingest (repeatable).
    #[arg(long)]
    pub exclude: Vec<String>,
    /// Connector id (built-in or external plugin).
    #[arg(long)]
    pub connector: Option<String>,
    /// Connector-specific option as key=value (repeatable).
    #[arg(long = "option")]
    pub options: Vec<String>,
}

/// Execute the workspace subcommand.
pub fn execute(args: &WorkspaceArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    execute_with_config(&config, args, json_output)
}

/// Execute with an externally-provided config (for testing).
pub fn execute_with_config(
    config: &Config,
    args: &WorkspaceArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let tags = match &args.tags {
        Some(raw) => Some(
            serde_json::from_str::<Vec<String>>(raw)
                .map_err(|e| anyhow::anyhow!("--tags must be a JSON array: {e}"))?,
        ),
        None => None,
    };
    let params = WorkspaceParams {
        action: args.action.clone(),
        uri: args.uri.clone(),
        path: args.path.clone(),
        content: args.content.clone(),
        pattern: args.pattern.clone(),
        query: args.query.clone(),
        source: args.source.clone(),
        to: args.to.clone(),
        description: args.description.clone(),
        tags,
        site: Some(args.site),
        watch_interval: args.watch_interval,
        max_depth: args.max_depth,
        limit: args.limit,
        name: args.name.clone(),
        peer_id: args.peer_id.clone(),
        namespace: args.namespace.clone(),
        depth: args.depth,
        max_pages: args.max_pages,
        delay_ms: args.delay_ms,
        same_prefix: args.same_prefix.clone(),
        sitemap: args.sitemap,
        table: args.table.clone(),
        url_env: args.url_env.clone(),
        db_url: args.db_url.clone(),
        exclude: if args.exclude.is_empty() {
            None
        } else {
            Some(args.exclude.clone())
        },
        connector: args.connector.clone(),
        params: {
            let map = crate::cli::common::parse_connector_params(&args.options)?;
            if map.is_empty() {
                None
            } else {
                Some(serde_json::Value::Object(map.into_iter().collect()))
            }
        },
    };
    let rt = tokio::runtime::Runtime::new()?;
    let output = rt.block_on(execute_workspace(config, &params));
    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": output}));
    } else {
        formatter::print_text(&output);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(action: &str) -> WorkspaceArgs {
        WorkspaceArgs {
            action: action.to_string(),
            uri: None,
            path: None,
            content: None,
            pattern: None,
            query: None,
            source: None,
            to: None,
            description: None,
            tags: None,
            site: false,
            watch_interval: None,
            max_depth: None,
            limit: None,
            name: None,
            peer_id: None,
            namespace: None,
            depth: None,
            max_pages: None,
            delay_ms: None,
            same_prefix: None,
            sitemap: None,
            table: None,
            url_env: None,
            db_url: None,
            exclude: vec![],
            connector: None,
            options: vec![],
        }
    }

    fn temp_config(dir: &std::path::Path) -> Config {
        Config {
            search_root: dir.to_path_buf(),
            db_path: dir.join("index.sqlite"),
            cache_dir: dir.to_path_buf(),
            vfs_root: dir.join("vfs"),
            embedding_model: "test-model".to_string(),
            embedding_base_url: "http://localhost:11434/v1".to_string(),
            rerank_base_url: "http://localhost:11434/v1".to_string(),
            rerank_model: "test-rerank".to_string(),
            query_expansion_base_url: "http://localhost:11434/v1".to_string(),
            query_expansion_model: "test-expand".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        }
    }

    #[test]
    fn workspace_write_then_read_via_cli() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = temp_config(dir.path());

        let mut write = args("write");
        write.uri = Some("cli/note.md".to_string());
        write.content = Some("cli body".to_string());
        execute_with_config(&config, &write, true).unwrap();

        let mut read = args("read");
        read.uri = Some("cli/note.md".to_string());
        execute_with_config(&config, &read, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("vfs/cli/note.md")).unwrap(),
            "cli body"
        );
    }

    #[test]
    fn workspace_cli_parses_action() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "workspace", "--action", "skills"]).unwrap();
        match cli.command {
            crate::cli::Commands::Workspace(ref a) => assert_eq!(a.action, "skills"),
            other => panic!("expected Workspace, got {other:?}"),
        }
    }

    #[test]
    fn workspace_cli_parses_connector_options() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from([
            "openkb",
            "workspace",
            "--action",
            "ingest",
            "--connector",
            "s3",
            "--option",
            "region=us-east-1",
            "--option",
            "recursive=true",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Workspace(ref a) => {
                assert_eq!(a.connector.as_deref(), Some("s3"));
                assert_eq!(a.options.len(), 2);
            }
            other => panic!("expected Workspace, got {other:?}"),
        }
    }
}
