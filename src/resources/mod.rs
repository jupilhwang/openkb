//! Resource records stored in the virtual filesystem.
//!
//! Collection and ingestion moved to harness-service; openkb keeps the stored
//! resource index for listing and watch management.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::vfs::{VfsError, VirtualFs};

#[derive(Error, Debug)]
pub enum ResourceError {
    #[error("unsupported source: {0}")]
    UnsupportedSource(String),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("git error: {0}")]
    Git(String),
    #[error("VFS error: {0}")]
    Vfs(#[from] VfsError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid target: {0}")]
    InvalidTarget(String),
    #[error("database error: {0}")]
    Database(String),
    #[error("connector plugin error: {0}")]
    Plugin(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceRecord {
    pub uri: String,
    pub source: String,
    pub kind: String,
    pub description: String,
    pub tags: Vec<String>,
    pub watch_interval: f64,
    pub last_refreshed: i64,
    #[serde(default)]
    pub canonical: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub last_modified: Option<String>,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub options: Option<serde_json::Value>,
    #[serde(default)]
    pub connector: Option<String>,
    #[serde(default)]
    pub state: Option<serde_json::Value>,
}

pub struct ResourceStore {
    path: PathBuf,
}

impl ResourceStore {
    pub fn new(vfs_root: &Path) -> Self {
        Self {
            path: vfs_root.join(".meta").join("resources.json"),
        }
    }

    pub fn load(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let data = std::fs::read_to_string(&self.path)?;
        if data.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&data)?)
    }

    fn save(&self, records: &[ResourceRecord]) -> Result<(), ResourceError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(records)?)?;
        Ok(())
    }

    pub fn upsert(&self, record: ResourceRecord) -> Result<(), ResourceError> {
        let mut records = self.load()?;
        records.retain(|r| r.uri != record.uri);
        records.push(record);
        records.sort_by(|a, b| a.uri.cmp(&b.uri));
        self.save(&records)
    }

    pub fn list(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        let mut records = self.load()?;
        records.sort_by(|a, b| a.uri.cmp(&b.uri));
        Ok(records)
    }

    pub fn list_watches(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        Ok(self
            .load()?
            .into_iter()
            .filter(|r| r.watch_interval > 0.0)
            .collect())
    }

    pub fn cancel_watch(&self, uri: &str) -> Result<bool, ResourceError> {
        let wanted = VirtualFs::normalize_uri(uri).unwrap_or_else(|_| uri.to_string());
        let mut records = self.load()?;
        let mut found = false;
        for record in &mut records {
            let current = VirtualFs::normalize_uri(&record.uri).unwrap_or_default();
            if record.uri == uri || current == wanted {
                if record.watch_interval > 0.0 {
                    record.watch_interval = 0.0;
                    found = true;
                }
            }
        }
        if found {
            self.save(&records)?;
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn resource_store_upsert_list_and_cancel_watch() {
        let dir = TempDir::new().unwrap();
        let vfs = VirtualFs::new(dir.path().join("vfs"));
        let store = ResourceStore::new(vfs.root());
        let rec = ResourceRecord {
            uri: "viking://resources/a.md".into(),
            source: dir.path().to_string_lossy().into_owned(),
            kind: "file".into(),
            description: String::new(),
            tags: vec![],
            watch_interval: 30.0,
            last_refreshed: 0,
            canonical: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            options: None,
            connector: None,
            state: None,
        };
        store.upsert(rec.clone()).unwrap();
        store.upsert(rec.clone()).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(store.list_watches().unwrap().len(), 1);
        assert!(store.cancel_watch(&rec.uri).unwrap());
        assert!(store.list_watches().unwrap().is_empty());
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(!store.cancel_watch(&rec.uri).unwrap());
    }
}
