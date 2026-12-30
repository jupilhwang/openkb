//! Memory subcommand — argument definitions and dispatch.
//!
//! Defines the `MemoryArgs` and `MemoryAction` clap types, then
//! dispatches to handler functions in the `actions_crud` and
//! `actions_advanced` submodules.

use clap::{Args, Subcommand};

mod actions_advanced;
mod actions_crud;
mod helpers;

/// Re-export all action handlers under a single `actions` namespace.
pub(crate) mod actions {
    pub use super::actions_advanced::*;
    pub use super::actions_crud::*;
}

use crate::cli::common;
use crate::memory_blocks::MemoryBlockStore;

/// Arguments for the `memory` subcommand.
#[derive(Args, Debug)]
pub struct MemoryArgs {
    /// Memory action to perform.
    #[command(subcommand)]
    pub action: MemoryAction,
}

/// All available memory actions.
#[derive(Subcommand, Debug)]
pub enum MemoryAction {
    /// Get a memory block by label.
    Get {
        /// Block label (unique identifier).
        #[arg(long)]
        label: String,
    },
    /// Create or update a memory block.
    Set {
        /// Block label (unique identifier).
        #[arg(long)]
        label: String,
        /// Block content text.
        #[arg(long)]
        content: String,
        /// Human-readable description.
        #[arg(long)]
        description: Option<String>,
        /// Scope: "global" or "project".
        #[arg(long)]
        scope: Option<String>,
        /// Project name for scoping.
        #[arg(long)]
        project: Option<String>,
        /// Tags as JSON array string, e.g. '["tag1","tag2"]'.
        #[arg(long)]
        tags: Option<String>,
        /// Importance score (0.0–1.0).
        #[arg(long)]
        importance: Option<f64>,
        /// Memory type (e.g. "error-pattern", "reflexion").
        #[arg(long)]
        memory_type: Option<String>,
        /// Durability level: "transient", "candidate", or "durable".
        #[arg(long)]
        durability: Option<String>,
        /// Prediction or claim to verify later.
        #[arg(long)]
        prediction: Option<String>,
        /// Verification deadline: YYYY-MM-DD or RFC 3339 timestamp.
        #[arg(long)]
        verify_by: Option<String>,
        /// Observed verification outcome (overrides pending status).
        #[arg(long)]
        outcome: Option<String>,
        /// Related blocks as JSON array string, e.g. '[{"label":"x","relation":"evidenced_by"}]'.
        #[arg(long)]
        related_to: Option<String>,
    },
    /// Delete a memory block by label.
    Delete {
        /// Block label to delete.
        #[arg(long)]
        label: String,
    },
    /// List memory blocks with optional filters.
    List {
        /// Scope filter: "all", "global", or "project".
        #[arg(long, default_value = "all")]
        scope: String,
        /// Filter by project name.
        #[arg(long)]
        project: Option<String>,
        /// Filter by tags (JSON array string).
        #[arg(long)]
        tags: Option<String>,
        /// Filter by memory type.
        #[arg(long)]
        memory_type: Option<String>,
        /// Maximum number of blocks to return.
        #[arg(long)]
        limit: Option<usize>,
        /// Include archived blocks.
        #[arg(long)]
        include_archived: bool,
        /// Use decay-aware scoring for ordering.
        #[arg(long)]
        decay_aware: bool,
        /// Minimum importance threshold.
        #[arg(long)]
        min_importance: Option<f64>,
    },
    /// Search memory blocks by substring match.
    Search {
        /// Search query string.
        #[arg(long)]
        query: String,
        /// Maximum results to return.
        #[arg(long, default_value = "5")]
        limit: usize,
    },
    /// Update a memory block (append content or update metadata).
    Update {
        /// Block label to update.
        #[arg(long)]
        label: String,
        /// Content to append (if provided).
        #[arg(long)]
        content: Option<String>,
        /// New importance value.
        #[arg(long)]
        importance: Option<f64>,
        /// New tags (JSON array string).
        #[arg(long)]
        tags: Option<String>,
        /// New description.
        #[arg(long)]
        description: Option<String>,
        /// Prediction or claim to verify later (pass "" to clear).
        #[arg(long)]
        prediction: Option<String>,
        /// Verification deadline: YYYY-MM-DD or RFC 3339 timestamp (pass "" to clear).
        #[arg(long)]
        verify_by: Option<String>,
        /// Observed verification outcome (pass "" to clear).
        #[arg(long)]
        outcome: Option<String>,
        /// Archive (true) or unarchive (false) the block.
        #[arg(long)]
        archived: Option<bool>,
    },
    /// Replace a substring in a memory block's content.
    Replace {
        /// Block label.
        #[arg(long)]
        label: String,
        /// String to find.
        #[arg(long)]
        old_str: String,
        /// Replacement string.
        #[arg(long)]
        new_str: String,
    },
    /// Consolidate memory (archive low-retention, dedup, purge).
    Consolidate,
    /// Show memory statistics.
    Stats,
    /// Show related memory blocks (1-hop graph).
    Related {
        /// Block label to find relations for.
        #[arg(long)]
        label: String,
    },
    /// Traverse outgoing graph edges from a block.
    Traverse {
        /// Starting block label.
        #[arg(long)]
        label: String,
        /// Maximum traversal depth.
        #[arg(long, default_value_t = 2)]
        depth: u32,
        /// Restrict traversal to one relation type.
        #[arg(long)]
        relation: Option<String>,
    },
    /// Unarchive a previously archived memory block.
    Unarchive {
        /// Block label to unarchive.
        #[arg(long)]
        label: String,
    },
    /// Build a structured recall pack for a trigger.
    Recall {
        /// Trigger type: session_start, before_task, before_delegate, on_failure.
        #[arg(long)]
        trigger: String,
        /// Project scope for recall.
        #[arg(long)]
        project: Option<String>,
    },
    /// Create an agent-to-agent handoff block.
    Handoff {
        /// Handoff block label.
        #[arg(long)]
        label: String,
        /// Handoff content.
        #[arg(long)]
        content: String,
        /// Related blocks as JSON array string.
        #[arg(long)]
        related_to: Option<String>,
    },
    /// Create a reusable analysis/distill block.
    Distill {
        /// Analysis block label.
        #[arg(long)]
        label: String,
        /// Analysis content.
        #[arg(long)]
        content: String,
        /// Related blocks as JSON array string.
        #[arg(long)]
        related_to: Option<String>,
    },
    /// Promote a block's durability level.
    Promote {
        /// Block label to promote.
        #[arg(long)]
        label: String,
        /// Target durability: "candidate" or "durable".
        #[arg(long)]
        durability: String,
    },
    /// Auto-promote candidate blocks to durable (2-of-3 criteria).
    AutoPromote {
        /// Only report, don't actually promote.
        #[arg(long)]
        dry_run: bool,
    },
    /// Promote repeated failures to rules and repeated successful tasks to skills.
    Improve {
        /// Write rule blocks, the rules file section, and SKILL.md drafts.
        #[arg(long)]
        apply: bool,
        /// Managed rules file (default: ~/.agents/AGENTS.md).
        #[arg(long)]
        rules_file: Option<String>,
        /// Skills directory (default: ~/.agents/skills).
        #[arg(long)]
        skills_dir: Option<String>,
        /// Repeated-failure threshold for a durable rule.
        #[arg(long, default_value_t = 2)]
        min_errors: usize,
        /// Repeated-success threshold for a skill draft.
        #[arg(long, default_value_t = 3)]
        min_skills: usize,
    },
}

/// Execute the memory subcommand with the default store.
pub fn execute(args: &MemoryArgs, json_output: bool) -> anyhow::Result<()> {
    let store = common::init_memory_store()?;
    dispatch(&store, args, json_output)
}

/// Execute with an externally-provided store (for testing).
pub fn execute_with_store(
    store: &MemoryBlockStore,
    args: &MemoryArgs,
    json_output: bool,
) -> anyhow::Result<()> {
    dispatch(store, args, json_output)
}

/// Dispatch to the appropriate action handler.
fn dispatch(store: &MemoryBlockStore, args: &MemoryArgs, json_output: bool) -> anyhow::Result<()> {
    match &args.action {
        MemoryAction::Get { label } => actions::handle_get(store, label, json_output),
        MemoryAction::Set {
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
            related_to,
        } => actions::handle_set(
            store,
            label,
            content,
            description.as_deref(),
            scope.as_deref(),
            project.as_deref(),
            tags.as_deref(),
            *importance,
            memory_type.as_deref(),
            durability.as_deref(),
            prediction.as_deref(),
            verify_by.as_deref(),
            outcome.as_deref(),
            related_to.as_deref(),
            json_output,
        ),
        MemoryAction::Delete { label } => actions::handle_delete(store, label, json_output),
        MemoryAction::List {
            scope,
            project,
            tags,
            memory_type,
            limit,
            include_archived,
            decay_aware,
            min_importance,
        } => actions::handle_list(
            store,
            scope,
            project.as_deref(),
            tags.as_deref(),
            memory_type.as_deref(),
            *limit,
            *include_archived,
            *decay_aware,
            *min_importance,
            json_output,
        ),
        MemoryAction::Search { query, limit } => {
            actions::handle_search(store, query, *limit, json_output)
        }
        MemoryAction::Update {
            label,
            content,
            tags,
            description,
            prediction,
            verify_by,
            outcome,
            archived,
            importance,
        } => actions::handle_update(
            store,
            label,
            content.as_deref(),
            tags.as_deref(),
            description.as_deref(),
            prediction.as_deref(),
            verify_by.as_deref(),
            outcome.as_deref(),
            *archived,
            *importance,
            json_output,
        ),
        MemoryAction::Replace {
            label,
            old_str,
            new_str,
        } => actions::handle_replace(store, label, old_str, new_str, json_output),
        MemoryAction::Consolidate => actions::handle_consolidate(store, json_output),
        MemoryAction::Stats => actions::handle_stats(store, json_output),
        MemoryAction::Related { label } => actions::handle_related(store, label, json_output),
        MemoryAction::Traverse {
            label,
            depth,
            relation,
        } => actions::handle_traverse(store, label, *depth, relation.as_deref(), json_output),
        MemoryAction::Unarchive { label } => actions::handle_unarchive(store, label, json_output),
        MemoryAction::Recall { trigger, project } => {
            actions::handle_recall(store, trigger, project.as_deref(), json_output)
        }
        MemoryAction::Handoff {
            label,
            content,
            related_to,
        } => actions::handle_handoff(store, label, content, related_to.as_deref(), json_output),
        MemoryAction::Distill {
            label,
            content,
            related_to,
        } => actions::handle_distill(store, label, content, related_to.as_deref(), json_output),
        MemoryAction::Promote { label, durability } => {
            actions::handle_promote(store, label, durability, json_output)
        }
        MemoryAction::AutoPromote { dry_run } => {
            actions::handle_auto_promote(store, *dry_run, json_output)
        }
        MemoryAction::Improve {
            apply,
            rules_file,
            skills_dir,
            min_errors,
            min_skills,
        } => actions::handle_improve(
            store,
            *apply,
            rules_file.as_deref(),
            skills_dir.as_deref(),
            *min_errors,
            *min_skills,
            json_output,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};

    fn test_store() -> MemoryBlockStore {
        MemoryBlockStore::in_memory().expect("in-memory store should work")
    }

    #[test]
    fn execute_set_and_get_roundtrip() {
        let store = test_store();
        let set_args = MemoryArgs {
            action: MemoryAction::Set {
                label: "test_block".to_string(),
                content: "hello world".to_string(),
                description: None,
                scope: None,
                project: None,
                tags: None,
                importance: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                related_to: None,
            },
        };
        execute_with_store(&store, &set_args, false).unwrap();

        let block = store.get_block("test_block").unwrap().unwrap();
        assert_eq!(block.content, "hello world");
    }

    #[test]
    fn execute_get_missing_block_returns_error() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::Get {
                label: "nonexistent".to_string(),
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
    }

    #[test]
    fn execute_delete_removes_block() {
        let store = test_store();
        store
            .set_block(&MemoryBlock {
                label: "to_delete".to_string(),
                content: "bye".to_string(),
                ..MemoryBlock::default()
            })
            .unwrap();

        let args = MemoryArgs {
            action: MemoryAction::Delete {
                label: "to_delete".to_string(),
            },
        };
        execute_with_store(&store, &args, false).unwrap();
        assert!(store.get_block("to_delete").unwrap().is_none());
    }

    #[test]
    fn execute_list_empty_store() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::List {
                scope: "all".to_string(),
                project: None,
                tags: None,
                memory_type: None,
                limit: None,
                include_archived: false,
                decay_aware: false,
                min_importance: None,
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn execute_stats_on_empty_store() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::Stats,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn execute_consolidate_on_empty_store() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::Consolidate,
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn execute_recall_validates_trigger() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::Recall {
                trigger: "invalid".to_string(),
                project: None,
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_err());
    }

    #[test]
    fn execute_recall_session_start() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::Recall {
                trigger: "session_start".to_string(),
                project: None,
            },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn execute_auto_promote_on_empty_store() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::AutoPromote { dry_run: false },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }

    #[test]
    fn execute_auto_promote_dry_run() {
        let store = test_store();
        let args = MemoryArgs {
            action: MemoryAction::AutoPromote { dry_run: true },
        };
        let result = execute_with_store(&store, &args, false);
        assert!(result.is_ok());
    }
}
