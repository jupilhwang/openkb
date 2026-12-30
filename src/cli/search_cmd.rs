//! Search subcommand — search documents and memory blocks.
//!
//! Memory ranking supports BM25, substring (FTS-like), hybrid RRF, and semantic
//! fallback. Document search runs a local BM25 index over the configured search
//! root (semantic/hybrid degrade gracefully).

use clap::Args;
use serde_json::json;

use crate::bm25::BM25Search;
use crate::cli::common;
use crate::cli::formatter;
use crate::config::Config;
use crate::indexer::FileIndexer;
use crate::memory_blocks::{ListFilters, MemoryBlock, MemoryBlockStore};
use crate::memory_search::{rank_texts, SearchMode};
use crate::tokenizer::tokenize;
use crate::types::{Document, PREVIEW_MAX_CHARS, SNIPPET_MAX_LEN};

/// Args for the `search` subcommand.
#[derive(Args, Debug)]
pub struct SearchArgs {
    /// Search query string (positional).
    #[arg(index = 1)]
    pub query_pos: Option<String>,

    /// Search query string.
    #[arg(long, default_value = "")]
    pub query: String,

    /// Collection to search: "memory", "documents", or "all" (default).
    #[arg(long, default_value = "all")]
    pub collection: String,

    /// Search mode: bm25, relevance, fts, semantic, hybrid (default), expanded.
    #[arg(long, default_value = "hybrid")]
    pub mode: String,

    /// Maximum number of results.
    #[arg(long, default_value = "5")]
    pub limit: usize,

    /// Scope filter: "all", "global", or "project".
    #[arg(long, default_value = "all")]
    pub scope: String,

    /// Filter by project name.
    #[arg(long)]
    pub project: Option<String>,

    /// Filter by tags (JSON array string).
    #[arg(long)]
    pub tags: Option<String>,
}

impl SearchArgs {
    pub fn resolved_query(&self) -> &str {
        if !self.query.is_empty() {
            &self.query
        } else {
            self.query_pos.as_deref().unwrap_or("")
        }
    }

    pub fn parsed_mode(&self) -> SearchMode {
        SearchMode::parse(&self.mode).unwrap_or(SearchMode::Hybrid)
    }
}

/// Execute the search subcommand.
pub fn execute(args: &SearchArgs, json_output: bool) -> anyhow::Result<()> {
    if SearchMode::parse(&args.mode).is_none() {
        anyhow::bail!(
            "invalid --mode '{}': use bm25, relevance, fts, semantic, hybrid, or expanded",
            args.mode
        );
    }
    let store = common::init_memory_store()?;
    match args.collection.as_str() {
        "memory" => search_memory(&store, args, json_output),
        "documents" => search_documents(&Config::from_env(), args, json_output),
        "all" => {
            search_documents(&Config::from_env(), args, json_output)?;
            search_memory(&store, args, json_output)
        }
        other => anyhow::bail!("invalid collection '{other}': use memory, documents, or all"),
    }
}

/// Execute with an externally-provided store (for testing).
pub fn execute_with_store(
    store: &MemoryBlockStore,
    args: &SearchArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    if args.collection == "documents" || args.collection == "all" {
        anyhow::bail!(
            "--collection {} requires the top-level search command",
            args.collection
        );
    }
    search_memory(store, args, json_output)
}

fn search_memory(
    store: &MemoryBlockStore,
    args: &SearchArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let query = args.resolved_query();
    let tags = common::parse_tags(args.tags.as_deref())?;
    let filters = ListFilters {
        scope: Some(args.scope.clone()),
        project: args.project.clone(),
        include_global: args.project.is_some(),
        tags,
        ..Default::default()
    };

    let blocks = store.list_blocks(&filters)?;
    let texts: Vec<String> = blocks
        .iter()
        .map(|b| format!("{} {} {}", b.label, b.description, b.content))
        .collect();
    let ranked = rank_texts(&texts, query, args.parsed_mode(), args.limit);
    let matched: Vec<&MemoryBlock> = ranked
        .iter()
        .filter_map(|(idx, _)| blocks.get(*idx))
        .collect();

    if matched.is_empty() {
        let msg = format!("No memory blocks matching '{query}'");
        if json_output {
            formatter::print_json(&json!({"status": "ok", "result": msg}));
        } else {
            formatter::print_text(&msg);
        }
        return Ok(());
    }

    if json_output {
        let items: Vec<serde_json::Value> = matched
            .iter()
            .map(|b| {
                json!({
                    "label": b.label,
                    "content": b.content,
                    "scope": b.scope,
                    "importance": b.importance,
                })
            })
            .collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else {
        let lines: Vec<String> = matched
            .iter()
            .map(|b| {
                format!(
                    "- {}: {}",
                    b.label,
                    common::preview(&b.content, PREVIEW_MAX_CHARS)
                )
            })
            .collect();
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

/// Documents under `SEARCH_ROOT` plus ingested VFS resources (what the daemon indexes).
fn collect_documents(config: &Config) -> Vec<Document> {
    let mut docs = FileIndexer::new(config.search_root.clone()).index();
    docs.extend(crate::indexer::index_vfs_resources(&config.vfs_root));
    docs
}

fn search_documents(config: &Config, args: &SearchArgs, json_output: bool) -> anyhow::Result<()> {
    let query = args.resolved_query();
    if query.trim().is_empty() {
        anyhow::bail!("query is required (pass --query or a positional query)");
    }
    let docs = collect_documents(config);
    let mut bm25 = BM25Search::new();
    for doc in &docs {
        bm25.add_document(&doc.id, &tokenize(&doc.content));
    }
    let query_tokens = tokenize(query);
    let ranked = bm25.search(&query_tokens, args.limit);
    if ranked.is_empty() {
        let msg = format!("No documents matching '{query}'");
        if json_output {
            formatter::print_json(&json!({"status": "ok", "result": msg}));
        } else {
            formatter::print_text(&msg);
        }
        return Ok(());
    }
    let by_id: std::collections::HashMap<&str, &Document> =
        docs.iter().map(|d| (d.id.as_str(), d)).collect();
    let tree = crate::context_tree::ContextTree::new(
        config.vfs_root.join(".meta").join("context.json"),
    );
    let results: Vec<(&Document, f64)> = ranked
        .iter()
        .filter_map(|r| by_id.get(r.id.as_str()).map(|d| (*d, r.score)))
        .collect();

    if json_output {
        let items: Vec<serde_json::Value> = results
            .iter()
            .map(|(d, score)| {
                json!({
                    "id": d.id,
                    "path": d.path,
                    "score": score,
                    "snippet": snippet(&d.content, query),
                    "context": tree.describe(&d.path),
                })
            })
            .collect();
        formatter::print_json(&json!({"status": "ok", "result": items}));
    } else {
        let lines: Vec<String> = results
            .iter()
            .map(|(d, score)| {
                let ctx = tree
                    .describe(&d.path)
                    .map(|c| format!(" [{c}]"))
                    .unwrap_or_default();
                format!(
                    "- {}{} ({:.4}): {}",
                    d.path,
                    ctx,
                    score,
                    common::preview(&snippet(&d.content, query), PREVIEW_MAX_CHARS)
                )
            })
            .collect();
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

fn snippet(content: &str, query: &str) -> String {
    let lower = content.to_lowercase();
    for term in query.split_whitespace() {
        if let Some(idx) = lower.find(&term.to_lowercase()) {
            let start = content.floor_char_boundary(idx.saturating_sub(SNIPPET_MAX_LEN / 3));
            let end = content.floor_char_boundary((start + SNIPPET_MAX_LEN).min(content.len()));
            return content[start..end].to_string();
        }
    }
    let end = content.floor_char_boundary(content.len().min(SNIPPET_MAX_LEN));
    content[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

    fn test_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store should work")
    }

    fn args(query: &str, collection: &str) -> SearchArgs {
        SearchArgs {
            query_pos: None,
            query: query.to_string(),
            collection: collection.to_string(),
            mode: "hybrid".to_string(),
            limit: 5,
            scope: "all".to_string(),
            project: None,
            tags: None,
        }
    }

    #[test]
    fn search_memory_finds_matching_blocks() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "test_search".to_string(),
                content: "the quick brown fox".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();
        store
            .set_block(&MemoryBlock {
                label: "other_block".to_string(),
                content: "unrelated content".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        let a = args("quick", "memory");
        assert!(execute_with_store(&store, &a, false).is_ok());
    }

    #[test]
    fn search_memory_no_results() {
        let store = test_store();
        let a = args("nonexistent", "memory");
        assert!(execute_with_store(&store, &a, false).is_ok());
    }

    #[test]
    fn search_documents_collection_fails_with_store_only() {
        let store = test_store();
        let a = args("test", "documents");
        let result = execute_with_store(&store, &a, false);
        assert!(result.is_err());
    }

    #[test]
    fn search_default_collection_is_all() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "search", "--query", "test"]).unwrap();
        match cli.command {
            crate::cli::Commands::Search(ref args) => {
                assert_eq!(args.collection, "all");
                assert_eq!(args.resolved_query(), "test");
            }
            _ => panic!("expected Search"),
        }
    }

    #[test]
    fn search_accepts_positional_query_and_mode() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from([
            "openkb",
            "search",
            "hello world",
            "--mode",
            "bm25",
            "--collection",
            "documents",
        ])
        .unwrap();
        match cli.command {
            crate::cli::Commands::Search(ref args) => {
                assert_eq!(args.resolved_query(), "hello world");
                assert_eq!(args.parsed_mode(), SearchMode::Bm25);
                assert_eq!(args.collection, "documents");
            }
            _ => panic!("expected Search"),
        }
    }

    #[test]
    fn search_default_limit_is_five() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "search", "--query", "test"]).unwrap();
        match cli.command {
            crate::cli::Commands::Search(ref args) => {
                assert_eq!(args.limit, 5);
                assert_eq!(args.mode, "hybrid");
            }
            _ => panic!("expected Search"),
        }
    }

    #[test]
    fn search_respects_limit() {
        let store = test_store();
        for i in 0..10 {
            store
                .set_block(&MemoryBlock {
                    label: format!("block_{i}"),
                    content: "matching content".to_string(),
                    ..MemoryBlock::default()
                })
                .unwrap();
        }

        let filters = ListFilters::default();
        let blocks = store.list_blocks(&filters).unwrap();
        let texts: Vec<String> = blocks.iter().map(|b| b.content.clone()).collect();
        let ranked = rank_texts(&texts, "matching", SearchMode::Hybrid, 3);
        assert_eq!(ranked.len(), 3);
    }

    #[test]
    fn documents_cli_search_uses_local_indexer() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(dir.path().join("a.md"), "rust hybrid search engine").unwrap();
        let cfg = Config {
            search_root: dir.path().to_path_buf(),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
            vfs_root: dir.path().join("vfs"),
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
        };
        let a = args("hybrid", "documents");
        assert!(search_documents(&cfg, &a, true).is_ok());
    }

    #[test]
    fn collect_documents_includes_ingested_vfs_resources() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let res = dir.path().join("vfs/resources/upnote");
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("n.md"), "삼성증권 계좌 메모").unwrap();
        let cfg = Config {
            search_root: root,
            vfs_root: dir.path().join("vfs"),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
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
        };
        let docs = collect_documents(&cfg);
        assert_eq!(docs.len(), 1);
        assert!(docs[0].content.contains("삼성증권"));
    }

    #[test]
    fn snippet_handles_korean_char_boundaries() {
        let content = format!("{}메모리 시스템{}", "가".repeat(120), "나".repeat(120));
        let out = snippet(&content, "메모리");
        assert!(!out.is_empty());
        let long = "메".repeat(200);
        let out = snippet(&long, "없음");
        assert!(out.chars().count() <= SNIPPET_MAX_LEN / 3 + 1);
    }

}
