//! Recall pack building for memory blocks.
//!
//! Contains methods for building structured recall packs
//! based on different triggers (session_start, before_task, etc.).

use crate::error::Result;
use crate::types::RECALL_PER_SECTION_LIMIT;

use super::helpers::clone_base_filters;
use super::types::{ListFilters, RecallPack};
use super::MemoryBlockStore;

impl MemoryBlockStore {
    /// Build a structured recall pack for the given trigger.
    pub fn recall(&self, trigger: &str, project: Option<&str>) -> Result<RecallPack> {
        let mut result: RecallPack = RecallPack::new();
        let base_filters = ListFilters {
            scope: Some("all".to_string()),
            project: project.map(|p| p.to_string()),
            include_global: project.is_some(),
            limit: Some(RECALL_PER_SECTION_LIMIT),
            ..Default::default()
        };

        match trigger {
            "session_start" => {
                result.insert(
                    "snapshots".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("session-snapshot".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "reflexions".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("reflexion".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            "before_task" => {
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            "before_delegate" => {
                result.insert(
                    "snapshots".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("session-snapshot".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "preferences".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("user-preference".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "handoffs".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("handoff".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            "on_failure" => {
                result.insert(
                    "error_patterns".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("error-pattern".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "reflexions".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("reflexion".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "snapshots".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("session-snapshot".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
                result.insert(
                    "analyses".to_string(),
                    self.list_blocks(&ListFilters {
                        memory_type: Some("analysis".to_string()),
                        ..clone_base_filters(&base_filters)
                    })?,
                );
            }
            _ => {}
        }

        Ok(result)
    }
}
