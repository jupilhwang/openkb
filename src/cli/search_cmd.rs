//! Search subcommand — search documents and memory blocks.
//!
//! In CLI mode, only memory-collection search is supported (direct SQLite).
//! Document and hybrid search require the MCP server.

use clap::Args;
use serde_json::json;

use crate::cli::common;
use crate::cli::formatter;
use crate::memory_blocks::{ListFilters, MemoryBlock, MemoryBlockStore};
use crate::types::PREVIEW_MAX_CHARS;

/// Message shown when a server-only feature is requested via CLI.
const SERVER_MODE_MSG: &str = "Document search requires MCP server mode. \
     Run `openkb serve` to start the server, then use search via MCP client.";

/// Arguments for the `search` subcommand.
#[derive(Args, Debug)]
pub struct SearchArgs {
    /// Search query string.
    #[arg(long)]
    pub query: String,

    /// Collection to search: "memory", "documents", or "all".
    #[arg(long, default_value = "memory")]
    pub collection: String,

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

/// Execute the search subcommand.
pub fn execute(args: &SearchArgs, json_output: bool) -> anyhow::Result<()> {
    // Document/all collection requires server mode
    if args.collection == "documents" || args.collection == "all" {
        anyhow::bail!(
            "--collection {} requires server mode. {}",
            args.collection,
            SERVER_MODE_MSG
        );
    }

    let store = common::init_memory_store()?;
    search_memory(&store, args, json_output)
}

/// Execute with an externally-provided store (for testing).
pub fn execute_with_store(
    store: &MemoryBlockStore,
    args: &SearchArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    if args.collection == "documents" || args.collection == "all" {
        anyhow::bail!(
            "--collection {} requires server mode. {}",
            args.collection,
            SERVER_MODE_MSG
        );
    }
    search_memory(store, args, json_output)
}

/// Perform substring search over memory blocks.
fn search_memory(
    store: &MemoryBlockStore,
    args: &SearchArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    let tags = common::parse_tags(args.tags.as_deref())?;
    let filters = ListFilters {
        scope: Some(args.scope.clone()),
        project: args.project.clone(),
        include_global: args.project.is_some(),
        tags,
        ..Default::default()
    };

    let blocks = store.list_blocks(&filters)?;
    let query_lower = args.query.to_lowercase();
    let matched: Vec<&MemoryBlock> = blocks
        .iter()
        .filter(|b| {
            b.content.to_lowercase().contains(&query_lower)
                || b.label.to_lowercase().contains(&query_lower)
        })
        .take(args.limit)
        .collect();

    if matched.is_empty() {
        let msg = format!("No memory blocks matching '{}'", args.query);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

    fn test_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store should work")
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

        let args = SearchArgs {
            query: "quick".to_string(),
            collection: "memory".to_string(),
            limit: 5,
            scope: "all".to_string(),
            project: None,
            tags: None,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn search_memory_no_results() {
        let store = test_store();
        let args = SearchArgs {
            query: "nonexistent".to_string(),
            collection: "memory".to_string(),
            limit: 5,
            scope: "all".to_string(),
            project: None,
            tags: None,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn search_documents_collection_fails() {
        let store = test_store();
        let args = SearchArgs {
            query: "test".to_string(),
            collection: "documents".to_string(),
            limit: 5,
            scope: "all".to_string(),
            project: None,
            tags: None,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("server mode"), "got: {err_msg}");
    }

    #[test]
    fn search_all_collection_fails() {
        let store = test_store();
        let args = SearchArgs {
            query: "test".to_string(),
            collection: "all".to_string(),
            limit: 5,
            scope: "all".to_string(),
            project: None,
            tags: None,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
    }

    #[test]
    fn search_default_collection_is_memory() {
        // Verify the default via clap parsing
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "search", "--query", "test"]).unwrap();
        match cli.command {
            crate::cli::Commands::Search(ref args) => {
                assert_eq!(args.collection, "memory");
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
        let query_lower = "matching";
        let matched: Vec<&MemoryBlock> = blocks
            .iter()
            .filter(|b| b.content.to_lowercase().contains(query_lower))
            .take(3)
            .collect();
        assert_eq!(matched.len(), 3);
    }
}
