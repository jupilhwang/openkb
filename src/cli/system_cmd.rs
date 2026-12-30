//! System subcommand — status, index, and onboarding operations.
//!
//! Only `status` and `check-onboarding` work in CLI mode.
//! `index`, `onboarding`, and `maintenance` require the MCP server.

use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::common;
use crate::cli::formatter;
use crate::memory_blocks::MemoryBlockStore;

/// Message shown when a server-only feature is requested via CLI.
const SERVER_MODE_MSG: &str =
    "This action requires MCP server mode. Run `openkb serve` to start the server.";

/// Arguments for the `system` subcommand.
#[derive(Args, Debug)]
pub struct SystemArgs {
    /// System action to perform.
    #[command(subcommand)]
    pub action: SystemAction,
}

/// Available system actions.
#[derive(Subcommand, Debug)]
pub enum SystemAction {
    /// Show system status (cache dir, block counts).
    Status {
        /// Filter by project.
        #[arg(long)]
        project: Option<String>,
    },
    /// Check if project onboarding has been completed.
    CheckOnboarding,
    /// Index a directory (requires server mode).
    Index {
        /// Directory path to index.
        #[arg(long)]
        path: Option<String>,
    },
    /// Run project onboarding (requires server mode).
    Onboarding {
        /// Project name.
        #[arg(long)]
        project: Option<String>,
    },
    /// Run maintenance tasks (requires server mode).
    Maintenance,
}

/// Execute the system subcommand.
pub fn execute(args: &SystemArgs, json_output: bool) -> anyhow::Result<()> {
    match &args.action {
        SystemAction::Status { project } => {
            let store = common::init_memory_store()?;
            handle_status(&store, project.as_deref(), json_output)
        }
        SystemAction::CheckOnboarding => {
            let store = common::init_memory_store()?;
            handle_check_onboarding(&store, json_output)
        }
        SystemAction::Index { .. }
        | SystemAction::Onboarding { .. }
        | SystemAction::Maintenance => {
            let action_name = match &args.action {
                SystemAction::Index { .. } => "index",
                SystemAction::Onboarding { .. } => "onboarding",
                SystemAction::Maintenance => "maintenance",
                _ => unreachable!(),
            };
            anyhow::bail!("'{action_name}' {SERVER_MODE_MSG}");
        }
    }
}

/// Execute with an externally-provided store (for testing).
pub fn execute_with_store(
    store: &MemoryBlockStore,
    args: &SystemArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    match &args.action {
        SystemAction::Status { project } => handle_status(store, project.as_deref(), json_output),
        SystemAction::CheckOnboarding => handle_check_onboarding(store, json_output),
        SystemAction::Index { .. }
        | SystemAction::Onboarding { .. }
        | SystemAction::Maintenance => {
            let action_name = match &args.action {
                SystemAction::Index { .. } => "index",
                SystemAction::Onboarding { .. } => "onboarding",
                SystemAction::Maintenance => "maintenance",
                _ => unreachable!(),
            };
            anyhow::bail!("'{action_name}' {SERVER_MODE_MSG}");
        }
    }
}

fn handle_status(
    store: &MemoryBlockStore,
    project: Option<&str>,
    json_output: bool,
) -> anyhow::Result<()> {
    let cache_dir = common::default_cache_dir();
    let stats = store.get_stats()?;

    if json_output {
        formatter::print_json(&json!({
            "status": "ok",
            "result": {
                "cache_dir": cache_dir.to_string_lossy(),
                "memory_blocks": stats.active,
                "total_blocks": stats.total,
                "project": project,
            }
        }));
    } else {
        let lines = [
            format!("Cache dir: {}", cache_dir.display()),
            format!("Memory blocks (active): {}", stats.active),
            format!("Memory blocks (total): {}", stats.total),
            format!("Project: {}", project.unwrap_or("(all)")),
        ];
        formatter::print_text(&lines.join("\n"));
    }
    Ok(())
}

fn handle_check_onboarding(store: &MemoryBlockStore, json_output: bool) -> anyhow::Result<()> {
    let block = store.get_block("project-overview")?;
    let msg = match block {
        Some(b) => format!("Project overview found: {} chars", b.content.len()),
        None => "Project overview not found. Run onboarding via MCP server.".to_string(),
    };

    if json_output {
        formatter::print_json(&json!({"status": "ok", "result": msg}));
    } else {
        formatter::print_text(&msg);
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
    fn status_runs_on_empty_store() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::Status { project: None },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn status_with_project_filter() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::Status {
                project: Some("myproj".to_string()),
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn check_onboarding_not_found() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::CheckOnboarding,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn check_onboarding_found() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "project-overview".to_string(),
                content: "This is the project overview.".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        let args = SystemArgs {
            action: SystemAction::CheckOnboarding,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn index_requires_server_mode() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::Index {
                path: Some("/tmp".to_string()),
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("server mode"), "got: {err_msg}");
    }

    #[test]
    fn onboarding_requires_server_mode() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::Onboarding {
                project: Some("proj".to_string()),
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
    }

    #[test]
    fn maintenance_requires_server_mode() {
        let store = test_store();
        let args = SystemArgs {
            action: SystemAction::Maintenance,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
    }

    #[test]
    fn parse_system_check_onboarding() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "system", "check-onboarding"]).unwrap();
        match cli.command {
            crate::cli::Commands::System(ref args) => match &args.action {
                SystemAction::CheckOnboarding => {}
                other => panic!("expected CheckOnboarding, got {other:?}"),
            },
            other => panic!("expected System, got {other:?}"),
        }
    }

    #[test]
    fn parse_system_maintenance() {
        use crate::cli::Cli;
        use clap::Parser;
        let cli = Cli::try_parse_from(["openkb", "system", "maintenance"]).unwrap();
        match cli.command {
            crate::cli::Commands::System(ref args) => match &args.action {
                SystemAction::Maintenance => {}
                other => panic!("expected Maintenance, got {other:?}"),
            },
            other => panic!("expected System, got {other:?}"),
        }
    }
}
