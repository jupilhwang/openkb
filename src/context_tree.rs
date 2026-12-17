//! Path/collection description metadata tree for search result provenance.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ContextError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextEntry {
    pub path: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct ContextTree {
    path: PathBuf,
}

impl ContextTree {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn normalize_path(raw: &str) -> String {
        let s = raw.trim().replace('\\', "/");
        if s.is_empty() {
            return "/".to_string();
        }
        let with_slash = if s.starts_with('/') {
            s
        } else {
            format!("/{s}")
        };
        let trimmed = with_slash.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn load(&self) -> Result<Vec<ContextEntry>, ContextError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let data = std::fs::read_to_string(&self.path)?;
        if data.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&data)?)
    }

    fn save(&self, entries: &[ContextEntry]) -> Result<(), ContextError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(entries)?)?;
        Ok(())
    }

    pub fn add(&self, path: &str, description: &str) -> Result<(), ContextError> {
        let normalized = Self::normalize_path(path);
        let mut entries = self.load()?;
        entries.retain(|e| e.path != normalized);
        entries.push(ContextEntry {
            path: normalized,
            description: description.to_string(),
        });
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        self.save(&entries)
    }

    pub fn remove(&self, path: &str) -> Result<bool, ContextError> {
        let normalized = Self::normalize_path(path);
        let mut entries = self.load()?;
        let before = entries.len();
        entries.retain(|e| e.path != normalized);
        let removed = entries.len() != before;
        if removed {
            self.save(&entries)?;
        }
        Ok(removed)
    }

    pub fn list(&self) -> Result<Vec<ContextEntry>, ContextError> {
        let mut entries = self.load()?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    /// Longest path-prefix description matching the target path.
    pub fn describe(&self, target: &str) -> Option<String> {
        let target = Self::normalize_path(target);
        let mut entries = self.load().ok()?;
        entries.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        entries
            .into_iter()
            .find(|e| prefix_matches(&e.path, &target))
            .map(|e| e.description)
    }
}

fn prefix_matches(prefix: &str, target: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    target == prefix || target.starts_with(&format!("{prefix}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, ContextTree) {
        let dir = tempfile::TempDir::new().unwrap();
        let tree = ContextTree::new(dir.path().join("context.json"));
        (dir, tree)
    }

    #[test]
    fn add_and_list_persist() {
        let (_dir, tree) = tree();
        tree.add("/docs", "project documentation").unwrap();
        tree.add("notes/day1.md", "daily notes").unwrap();
        let entries = tree.list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].path, "/docs");
        assert_eq!(entries[1].path, "/notes/day1.md");
    }

    #[test]
    fn describe_matches_longest_prefix() {
        let (_dir, tree) = tree();
        tree.add("/", "root collection").unwrap();
        tree.add("/docs", "documentation").unwrap();
        tree.add("/docs/api", "api reference").unwrap();
        assert_eq!(
            tree.describe("/docs/api/auth.md").as_deref(),
            Some("api reference")
        );
        assert_eq!(
            tree.describe("/docs/guide.md").as_deref(),
            Some("documentation")
        );
        assert_eq!(
            tree.describe("/other/file.md").as_deref(),
            Some("root collection")
        );
    }

    #[test]
    fn describe_respects_segment_boundaries() {
        let (_dir, tree) = tree();
        tree.add("/docs", "documentation").unwrap();
        assert_eq!(tree.describe("/docs2/file.md"), None);
    }

    #[test]
    fn add_upserts_and_remove_deletes() {
        let (_dir, tree) = tree();
        tree.add("/docs", "old").unwrap();
        tree.add("/docs", "new").unwrap();
        assert_eq!(tree.list().unwrap().len(), 1);
        assert_eq!(tree.describe("/docs/a.md").as_deref(), Some("new"));
        assert!(tree.remove("/docs").unwrap());
        assert!(!tree.remove("/docs").unwrap());
        assert_eq!(tree.describe("/docs/a.md"), None);
    }

    #[test]
    fn missing_file_is_empty_tree() {
        let (_dir, tree) = tree();
        assert!(tree.list().unwrap().is_empty());
        assert_eq!(tree.describe("/anything"), None);
    }
}
