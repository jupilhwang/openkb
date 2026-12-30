//! Ingest subcommand — batch/crawler/database source ingestion.

use std::path::PathBuf;

use clap::Args;

use crate::config::Config;

#[derive(Args, Debug)]
#[command(
    alias = "ingest",
    long_about = "Retired: collector/ingestion moved to harness-service (/v1/collector/ingest).",
    after_help = "Use harness-service for collector and loader operations."
)]
pub struct IngestArgs {
    /// Source path, URL, sqlite:// or postgres:// URL.
    #[arg(index = 1)]
    pub source_pos: Option<String>,
    /// Additional sources (repeatable).
    #[arg(long = "source")]
    pub sources: Vec<String>,
    /// YAML/JSON sources config file.
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// Description metadata.
    #[arg(long)]
    pub description: Option<String>,
    /// Tags as JSON array, e.g. '["docs","web"]'.
    #[arg(long)]
    pub tags: Option<String>,
    /// Target path under resources (e.g. notes/guide.md).
    #[arg(long)]
    pub to: Option<String>,
    /// Watch interval in minutes for refresh.
    #[arg(long)]
    pub watch_interval: Option<f64>,
    /// Crawl a website starting from the URL.
    #[arg(long)]
    pub site: bool,
    /// Crawl depth (0 = single page).
    #[arg(long)]
    pub depth: Option<u32>,
    /// Maximum pages to crawl/fetch.
    #[arg(long)]
    pub max_pages: Option<usize>,
    /// Delay between crawl requests in ms (default 1000).
    #[arg(long)]
    pub delay_ms: Option<u64>,
    /// Restrict crawl to a URL path prefix.
    #[arg(long)]
    pub same_prefix: Option<String>,
    /// Use sitemap.xml when crawling (pass --sitemap false to disable).
    #[arg(long)]
    pub sitemap: Option<bool>,
    /// Read-only SQL SELECT query for database sources.
    #[arg(long)]
    pub query: Option<String>,
    /// Table name for database sources.
    #[arg(long)]
    pub table: Option<String>,
    /// Env var name containing the database URL.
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

pub async fn execute(args: &IngestArgs, json_output: bool) -> anyhow::Result<()> {
    let config = Config::from_env();
    execute_with_config(&config, args, json_output).await
}

pub async fn execute_with_config(
    _config: &Config,
    _args: &IngestArgs,
    _json_output: bool,
) -> anyhow::Result<()> {
    anyhow::bail!(
        "collector/loader moved to harness-service; call harness-service /v1/collector/ingest"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_args() -> IngestArgs {
        IngestArgs {
            source_pos: None,
            sources: vec![],
            config: None,
            description: None,
            tags: None,
            to: None,
            watch_interval: None,
            site: false,
            depth: None,
            max_pages: None,
            delay_ms: None,
            same_prefix: None,
            sitemap: None,
            query: None,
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

    #[tokio::test]
    async fn ingest_file_and_sync_index() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = temp_config(dir.path());
        let src = dir.path().join("doc.md");
        std::fs::write(&src, "# Ingested\nrust crawler notes").unwrap();
        let mut args = base_args();
        args.source_pos = Some(src.to_string_lossy().into_owned());
        args.description = Some("local doc".into());
        let err = execute_with_config(&config, &args, true).await.unwrap_err();
        assert!(err.to_string().contains("harness-service"), "got: {err}");
    }

    #[tokio::test]
    async fn ingest_config_file_batch() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = temp_config(dir.path());
        let a = dir.path().join("a.json");
        let b = dir.path().join("b.csv");
        std::fs::write(&a, r#"[{"name":"alice","role":"dev"}]"#).unwrap();
        std::fs::write(&b, "id,item\n1,book\n").unwrap();
        let cfg_path = dir.path().join("sources.yaml");
        std::fs::write(
            &cfg_path,
            format!(
                "sources:\n  - source: {}\n    description: a\n  - path: {}\n    description: b\n",
                a.display(),
                b.display()
            ),
        )
        .unwrap();
        let mut args = base_args();
        args.config = Some(cfg_path);
        let err = execute_with_config(&config, &args, true).await.unwrap_err();
        assert!(err.to_string().contains("harness-service"), "got: {err}");
    }

    #[test]
    fn add_alias_parses() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "add", "file.md", "--site"]).unwrap();
        match cli.command {
            crate::cli::Commands::Add(ref a) => {
                assert_eq!(a.source_pos.as_deref(), Some("file.md"));
                assert!(a.site);
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn parses_repeatable_exclude_flags() {
        use clap::Parser;
        let cli = crate::cli::Cli::try_parse_from([
            "openkb",
            "add",
            "/tmp/notes",
            "--exclude",
            "trash",
            "--exclude",
            ".DS_Store",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Add(ref a) => {
                assert_eq!(
                    a.exclude,
                    vec!["trash".to_string(), ".DS_Store".to_string()]
                );
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }




}
