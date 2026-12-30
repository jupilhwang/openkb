//! CLI module for openkb.
//!
//! Provides the command-line interface using clap derive macros.
//! Dispatches to memory, search, and system subcommands.

use clap::{Parser, Subcommand};

pub mod agent_cmd;
pub mod common;
pub mod daemon_cmd;
pub mod doctor_cmd;
pub mod formatter;
pub mod hook_cmd;
pub mod ingest_cmd;
pub mod install_cmd;
pub mod memory_cmd;
pub mod search_cmd;
pub mod serve_cmd;
pub mod system_cmd;
pub mod workspace_cmd;

/// Top-level CLI parser for openkb.
#[derive(Parser, Debug)]
#[command(
    name = "openkb",
    version,
    about = "Memory and knowledge engine for AI coding assistants",
    after_help = "COMMON AGENT WORKFLOWS:\n  openkb query 'question about docs or past decisions' --json\n  openkb get <uri-or-label> --lines 1:80 --json\n  openkb add <file|url|sqlite://path|postgres://url> [--site --depth 2]\n  openkb list resources --json\n  openkb memory recall --trigger session_start\n  openkb doctor --json\n  openkb serve --http --daemon --port 7777"
)]
pub struct Cli {
    /// Output as JSON instead of text.
    #[arg(long, global = true)]
    pub json: bool,

    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Available top-level subcommands.
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Memory block operations (get, set, delete, list, etc.)
    Memory(memory_cmd::MemoryArgs),
    /// Search documents and memory blocks.
    Search(search_cmd::SearchArgs),
    /// One-shot high-quality hybrid search (expansion + RRF + rerank).
    Query(agent_cmd::QueryArgs),
    /// Fetch document/resource/memory content by URI, path, id, or label.
    Get(agent_cmd::GetArgs),
    /// List resources, documents, or memory blocks.
    List(agent_cmd::ListArgs),
    /// System management (status, index, onboarding).
    System(system_cmd::SystemArgs),
    /// Workspace operations (VFS, resources, skills, peers).
    Workspace(workspace_cmd::WorkspaceArgs),
    /// Ingest files, URLs, sites, feeds, or databases (alias: ingest).
    Add(ingest_cmd::IngestArgs),
    /// Install MCP config, skills, instructions, and hooks for agent clients.
    Install(install_cmd::InstallArgs),
    /// Manage the macOS launchd HTTP MCP daemon (install/status/restart/uninstall).
    Daemon(daemon_cmd::DaemonArgs),
    /// Health check for LLM services, index, cache, and memory counts.
    Doctor,
    /// Agent hook entrypoint: reads Claude Code hook JSON on stdin.
    Hook(hook_cmd::HookArgs),
    /// Start the MCP server on stdio (default) or HTTP transport.
    Serve(serve_cmd::ServeArgs),
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(args)
    }

    #[test]
    fn parse_memory_get() {
        let cli = parse(&["openkb", "memory", "get", "--label", "foo"]).unwrap();
        assert!(!cli.json);
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Get { label } => {
                    assert_eq!(label, "foo");
                }
                other => panic!("expected Get, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_set_with_all_options() {
        let cli = parse(&[
            "openkb",
            "memory",
            "set",
            "--label",
            "test_block",
            "--content",
            "hello world",
            "--description",
            "a test",
            "--scope",
            "project",
            "--project",
            "myproj",
            "--tags",
            r#"["tag1","tag2"]"#,
            "--importance",
            "0.8",
            "--memory-type",
            "error-pattern",
            "--durability",
            "candidate",
            "--prediction",
            "latency will drop",
            "--verify-by",
            "2026-01-02",
            "--outcome",
            "pending",
        ])
        .unwrap();

        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Set {
                    label,
                    content,
                    description,
                    scope,
                    project,
                    tags,
                    importance,
                    memory_type,
                    durability,
                    prediction,
                    verify_by,
                    outcome,
                    ..
                } => {
                    assert_eq!(label, "test_block");
                    assert_eq!(content, "hello world");
                    assert_eq!(description.as_deref(), Some("a test"));
                    assert_eq!(scope.as_deref(), Some("project"));
                    assert_eq!(project.as_deref(), Some("myproj"));
                    assert!(tags.is_some());
                    assert_eq!(*importance, Some(0.8));
                    assert_eq!(memory_type.as_deref(), Some("error-pattern"));
                    assert_eq!(durability.as_deref(), Some("candidate"));
                    assert_eq!(prediction.as_deref(), Some("latency will drop"));
                    assert_eq!(verify_by.as_deref(), Some("2026-01-02"));
                    assert_eq!(outcome.as_deref(), Some("pending"));
                }
                other => panic!("expected Set, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_search_with_defaults() {
        let cli = parse(&["openkb", "search", "--query", "test"]).unwrap();
        match cli.command {
            Commands::Search(ref args) => {
                assert_eq!(args.query, "test");
                assert_eq!(args.collection, "all");
                assert_eq!(args.limit, 5);
            }
            other => panic!("expected Search, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_status() {
        let cli = parse(&["openkb", "system", "status"]).unwrap();
        match cli.command {
            Commands::System(ref args) => match &args.action {
                system_cmd::SystemAction::Status { .. } => {}
                other => panic!("expected Status, got {other:?}"),
            },
            other => panic!("expected System, got {other:?}"),
        }
    }

    #[test]
    fn json_flag_is_global() {
        let cli = parse(&["openkb", "--json", "system", "status"]).unwrap();
        assert!(cli.json);
    }

    #[test]
    fn json_flag_after_subcommand() {
        let cli = parse(&["openkb", "system", "--json", "status"]).unwrap();
        assert!(cli.json);
    }

    #[test]
    fn parse_memory_delete() {
        let cli = parse(&["openkb", "memory", "delete", "--label", "old_block"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Delete { label } => {
                    assert_eq!(label, "old_block");
                }
                other => panic!("expected Delete, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_list_defaults() {
        let cli = parse(&["openkb", "memory", "list"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::List {
                    scope,
                    include_archived,
                    decay_aware,
                    ..
                } => {
                    assert_eq!(scope, "all");
                    assert!(!include_archived);
                    assert!(!decay_aware);
                }
                other => panic!("expected List, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_recall() {
        let cli = parse(&[
            "openkb",
            "memory",
            "recall",
            "--trigger",
            "session_start",
            "--project",
            "myproj",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Recall { trigger, project } => {
                    assert_eq!(trigger, "session_start");
                    assert_eq!(project.as_deref(), Some("myproj"));
                }
                other => panic!("expected Recall, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_consolidate() {
        let cli = parse(&["openkb", "memory", "consolidate"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Consolidate => {}
                other => panic!("expected Consolidate, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_stats() {
        let cli = parse(&["openkb", "memory", "stats"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Stats => {}
                other => panic!("expected Stats, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_handoff() {
        let cli = parse(&[
            "openkb",
            "memory",
            "handoff",
            "--label",
            "Handoff_dev_to_qa",
            "--content",
            "task done",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Handoff {
                    label, content, ..
                } => {
                    assert_eq!(label, "Handoff_dev_to_qa");
                    assert_eq!(content, "task done");
                }
                other => panic!("expected Handoff, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_distill() {
        let cli = parse(&[
            "openkb",
            "memory",
            "distill",
            "--label",
            "Analysis_arch",
            "--content",
            "findings",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Distill {
                    label, content, ..
                } => {
                    assert_eq!(label, "Analysis_arch");
                    assert_eq!(content, "findings");
                }
                other => panic!("expected Distill, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_promote() {
        let cli = parse(&[
            "openkb",
            "memory",
            "promote",
            "--label",
            "block1",
            "--durability",
            "durable",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Promote { label, durability } => {
                    assert_eq!(label, "block1");
                    assert_eq!(durability, "durable");
                }
                other => panic!("expected Promote, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_replace() {
        let cli = parse(&[
            "openkb",
            "memory",
            "replace",
            "--label",
            "block1",
            "--old-str",
            "old text",
            "--new-str",
            "new text",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Replace {
                    label,
                    old_str,
                    new_str,
                } => {
                    assert_eq!(label, "block1");
                    assert_eq!(old_str, "old text");
                    assert_eq!(new_str, "new text");
                }
                other => panic!("expected Replace, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_related() {
        let cli = parse(&["openkb", "memory", "related", "--label", "block1"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Related { label } => {
                    assert_eq!(label, "block1");
                }
                other => panic!("expected Related, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_unarchive() {
        let cli = parse(&["openkb", "memory", "unarchive", "--label", "block1"]).unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Unarchive { label } => {
                    assert_eq!(label, "block1");
                }
                other => panic!("expected Unarchive, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_update() {
        let cli = parse(&[
            "openkb",
            "memory",
            "update",
            "--label",
            "block1",
            "--content",
            "appended",
            "--importance",
            "0.9",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Update {
                    label,
                    content,
                    importance,
                    ..
                } => {
                    assert_eq!(label, "block1");
                    assert_eq!(content.as_deref(), Some("appended"));
                    assert_eq!(*importance, Some(0.9));
                }
                other => panic!("expected Update, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_memory_search() {
        let cli = parse(&[
            "openkb",
            "memory",
            "search",
            "--query",
            "error",
            "--limit",
            "10",
        ])
        .unwrap();
        match cli.command {
            Commands::Memory(ref args) => match &args.action {
                memory_cmd::MemoryAction::Search { query, limit } => {
                    assert_eq!(query, "error");
                    assert_eq!(*limit, 10);
                }
                other => panic!("expected Search, got {other:?}"),
            },
            other => panic!("expected Memory, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_index() {
        let cli = parse(&["openkb", "system", "index", "--path", "/tmp/docs"]).unwrap();
        match cli.command {
            Commands::System(ref args) => match &args.action {
                system_cmd::SystemAction::Index { path } => {
                    assert_eq!(path.as_deref(), Some("/tmp/docs"));
                }
                other => panic!("expected Index, got {other:?}"),
            },
            other => panic!("expected System, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_onboarding() {
        let cli = parse(&[
            "openkb",
            "system",
            "onboarding",
            "--project",
            "myproj",
        ])
        .unwrap();
        match cli.command {
            Commands::System(ref args) => match &args.action {
                system_cmd::SystemAction::Onboarding { project } => {
                    assert_eq!(project.as_deref(), Some("myproj"));
                }
                other => panic!("expected Onboarding, got {other:?}"),
            },
            other => panic!("expected System, got {other:?}"),
        }
    }

    #[test]
    fn unknown_subcommand_fails() {
        let result = parse(&["openkb", "bogus"]);
        assert!(result.is_err());
    }
}
