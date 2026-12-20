//! Ingest subcommand — batch/crawler/database source ingestion.

use std::path::PathBuf;

use clap::Args;
use serde_json::json;

use crate::cli::common;
use crate::cli::formatter;
use crate::config::Config;
use crate::resources::{self, IngestOptions, ResourceRecord, ResourceStore};
use crate::vfs::VirtualFs;

#[derive(Args, Debug)]
#[command(
    alias = "ingest",
    long_about = "Ingest local files/directories, URLs, crawled sites (robots.txt, sitemap, conditional fetch), sitemap/RSS/Atom feeds, or read-only sqlite:// / postgres:// databases into the openkb virtual filesystem and search index.",
    after_help = "EXAMPLES:\n  openkb add notes.md --description 'project notes' --tags '[\"docs\"]'\n  openkb ingest --config sources.yaml\n  openkb add https://example.com --site --depth 2 --max-pages 20 --delay-ms 500\n  openkb add https://example.com/sitemap.xml --max-pages 50\n  openkb add --db-url sqlite:///tmp/app.db --table users\n  openkb add --url-env OPENKB_DB_URL --table orders --watch-interval 60"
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
    config: &Config,
    args: &IngestArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let jobs = build_jobs(args)?;
    if jobs.is_empty() {
        anyhow::bail!("no sources provided (pass a source or --config sources.yaml)");
    }
    let vfs = VirtualFs::new(config.vfs_root.clone());
    let store = ResourceStore::new(vfs.root());
    let mut done: Vec<ResourceRecord> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for (source, opts) in jobs {
        match resources::ingest(&vfs, &source, &opts).await {
            Ok(record) => {
                if let Err(e) = store.upsert(record.clone()) {
                    failures.push(format!("{source}: {e}"));
                    continue;
                }
                done.push(record);
            }
            Err(e) => failures.push(format!("{source}: {e}")),
        }
    }
    let _ = crate::server::sync_vfs_index(config).await;
    if json_output {
        let items: Vec<serde_json::Value> = done
            .iter()
            .map(|r| {
                json!({
                    "uri": r.uri,
                    "source": r.source,
                    "kind": r.kind,
                    "description": r.description,
                    "tags": r.tags,
                })
            })
            .collect();
        formatter::print_json(&json!({
            "status": if failures.is_empty() { "ok" } else { "partial" },
            "result": items,
            "errors": failures,
        }));
    } else {
        for r in &done {
            formatter::print_text(&format!("{} ({})", r.uri, r.kind));
        }
        for f in &failures {
            eprintln!("error: {f}");
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        anyhow::bail!("{} source(s) failed to ingest", failures.len())
    }
}

fn build_jobs(args: &IngestArgs) -> anyhow::Result<Vec<(String, IngestOptions)>> {
    let mut jobs = Vec::new();
    if let Some(path) = &args.config {
        let entries = resources::load_sources_file(path)
            .map_err(|e| anyhow::anyhow!("failed to load sources config: {e}"))?;
        for entry in entries {
            jobs.push(entry.into_parts());
        }
    }
    let tags = common::parse_tags(args.tags.as_deref())?.unwrap_or_default();
    let mut sources: Vec<String> = Vec::new();
    if let Some(s) = &args.source_pos {
        if !s.trim().is_empty() {
            sources.push(s.clone());
        }
    }
    sources.extend(args.sources.iter().cloned());
    if sources.is_empty()
        && (args.db_url.is_some() || args.url_env.is_some() || args.connector.is_some())
    {
        sources.push(String::new());
    }
    let params = common::parse_connector_params(&args.options)?;
    for source in sources {
        jobs.push((
            source,
            IngestOptions {
                to: args.to.clone(),
                description: args.description.clone().unwrap_or_default(),
                tags: tags.clone(),
                site: args.site,
                watch_interval: args.watch_interval.unwrap_or(0.0),
                depth: args.depth,
                max_pages: args.max_pages,
                delay_ms: args.delay_ms,
                same_prefix: args.same_prefix.clone(),
                sitemap: args.sitemap,
                query: args.query.clone(),
                table: args.table.clone(),
                url_env: args.url_env.clone(),
                db_url: args.db_url.clone(),
                exclude: args.exclude.clone(),
                connector: args.connector.clone(),
                params: params.clone(),
            },
        ));
    }
    Ok(jobs)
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
        execute_with_config(&config, &args, true).await.unwrap();
        assert!(dir.path().join("vfs/resources/doc.md").exists());
        let conn = rusqlite::Connection::open(&config.db_path).unwrap();
        let count: i64 = conn
            .query_row("SELECT count(*) FROM documents", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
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
        execute_with_config(&config, &args, true).await.unwrap();
        let store = ResourceStore::new(&dir.path().join("vfs"));
        assert_eq!(store.list().unwrap().len(), 2);
        let content = std::fs::read_to_string(dir.path().join("vfs/resources/a.json")).unwrap();
        assert!(content.contains("alice"), "got: {content}");
        let csv = std::fs::read_to_string(dir.path().join("vfs/resources/b.csv")).unwrap();
        assert!(csv.contains("| 1 | book |"), "got: {csv}");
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
                assert_eq!(a.exclude, vec!["trash".to_string(), ".DS_Store".to_string()]);
            }
            other => panic!("expected Add, got {other:?}"),
        }
    }

    #[test]
    fn connector_and_option_flags_build_jobs() {
        let mut args = base_args();
        args.source_pos = Some("upnote://General Space".into());
        args.connector = Some("upnote".into());
        args.options = vec!["bucket=my-bucket".into(), "recursive=true".into()];
        let jobs = build_jobs(&args).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].0, "upnote://General Space");
        assert_eq!(jobs[0].1.connector.as_deref(), Some("upnote"));
        assert_eq!(jobs[0].1.params["bucket"], serde_json::json!("my-bucket"));
        assert_eq!(jobs[0].1.params["recursive"], serde_json::json!(true));
    }

    #[test]
    fn connector_without_source_builds_empty_source_job() {
        let mut args = base_args();
        args.connector = Some("upnote".into());
        let jobs = build_jobs(&args).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].0, "");
        assert_eq!(jobs[0].1.connector.as_deref(), Some("upnote"));
    }

    #[test]
    fn invalid_option_reports_error() {
        let mut args = base_args();
        args.source_pos = Some("upnote://".into());
        args.connector = Some("upnote".into());
        args.options = vec!["missing-equals".into()];
        assert!(build_jobs(&args).is_err());
    }
}
