//! Peer identity, namespace URI classification, and persistent peer registry.
//!
//! Mirrors the identifier safety rules and canonical URI shapes used by
//! OpenViking (`viking://user/<user_id>/...`, `viking://resources/...`,
//! `viking://user/<user_id>/peers/<peer_id>/...`).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum PeerError {
    #[error("invalid peer_id: {0}")]
    InvalidPeerId(String),
    #[error("invalid user_id: {0}")]
    InvalidUserId(String),
    #[error("invalid URI: {0}")]
    InvalidUri(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Namespace {
    pub uri: String,
    pub scope: String,
    pub owner_user_id: Option<String>,
    pub peer_id: Option<String>,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRecord {
    pub peer_id: String,
    pub namespace: String,
    pub description: String,
}

pub struct PeerStore {
    path: PathBuf,
}

impl PeerStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn read_records(&self) -> Result<Vec<PeerRecord>, PeerError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let data = std::fs::read_to_string(&self.path)?;
        if data.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&data)?)
    }

    fn save(&self, records: &[PeerRecord]) -> Result<(), PeerError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(records)?)?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<PeerRecord>, PeerError> {
        let mut records = self.read_records()?;
        records.sort_by(|a, b| a.peer_id.cmp(&b.peer_id));
        Ok(records)
    }

    pub fn get(&self, peer_id: &str) -> Result<Option<PeerRecord>, PeerError> {
        Ok(self.read_records()?.into_iter().find(|r| r.peer_id == peer_id))
    }

    pub fn set(&self, mut record: PeerRecord) -> Result<(), PeerError> {
        let id = normalize_peer_id(Some(&record.peer_id))?
            .ok_or_else(|| PeerError::InvalidPeerId(record.peer_id.clone()))?;
        record.peer_id = id;
        if record.namespace.trim().is_empty() {
            record.namespace = "user".to_string();
        }
        let mut records = self.read_records()?;
        records.retain(|r| r.peer_id != record.peer_id);
        records.push(record);
        records.sort_by(|a, b| a.peer_id.cmp(&b.peer_id));
        self.save(&records)
    }

    pub fn delete(&self, peer_id: &str) -> Result<bool, PeerError> {
        let mut records = self.read_records()?;
        let before = records.len();
        records.retain(|r| r.peer_id != peer_id);
        let removed = records.len() != before;
        if removed {
            self.save(&records)?;
        }
        Ok(removed)
    }
}

pub fn validate_identifier_part(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-'))
        && part.matches('@').count() <= 1
}

pub fn normalize_peer_id(peer: Option<&str>) -> Result<Option<String>, PeerError> {
    let Some(raw) = peer else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if !validate_identifier_part(trimmed) {
        return Err(PeerError::InvalidPeerId(trimmed.to_string()));
    }
    Ok(Some(trimmed.to_string()))
}

pub fn validate_user_id(user_id: &str) -> Result<(), PeerError> {
    if validate_identifier_part(user_id) {
        Ok(())
    } else {
        Err(PeerError::InvalidUserId(user_id.to_string()))
    }
}

fn content_type_for(segment: &str) -> &'static str {
    match segment {
        "memories" => "memory",
        "skills" => "skill",
        _ => "resource",
    }
}

pub fn classify_uri(uri: &str) -> Result<Namespace, PeerError> {
    let rest = uri
        .strip_prefix("viking://")
        .ok_or_else(|| PeerError::InvalidUri(uri.to_string()))?;
    let trimmed = rest.trim_matches('/');
    let parts: Vec<String> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('/').map(|s| s.to_string()).collect()
    };
    if parts.iter().any(|p| !validate_identifier_part(p)) {
        return Err(PeerError::InvalidUri(uri.to_string()));
    }

    let scope = parts.first().cloned().unwrap_or_default();
    let mut owner_user_id = None;
    let mut peer_id = None;
    let mut content_type = "resource";
    match scope.as_str() {
        "user" => {
            if parts.len() >= 2 {
                owner_user_id = Some(parts[1].clone());
            }
            if parts.len() >= 5 && parts[2] == "peers" && (parts[4] == "memories" || parts[4] == "resources") {
                peer_id = Some(parts[3].clone());
                content_type = if parts[4] == "memories" { "memory" } else { "resource" };
            } else if parts.len() >= 3 {
                content_type = content_type_for(&parts[2]);
            }
        }
        "agent" => {
            if parts.len() >= 2 && parts[1] == "skills" {
                content_type = "skill";
            } else if parts.len() >= 3 {
                content_type = content_type_for(&parts[2]);
            }
        }
        _ => {}
    }

    Ok(Namespace {
        uri: uri.trim_end_matches('/').to_string(),
        scope,
        owner_user_id,
        peer_id,
        content_type: content_type.to_string(),
    })
}

pub fn peer_namespace_uri(user_id: &str, peer_id: &str) -> Result<String, PeerError> {
    validate_user_id(user_id)?;
    let id = normalize_peer_id(Some(peer_id))?
        .ok_or_else(|| PeerError::InvalidPeerId(peer_id.to_string()))?;
    Ok(format!("viking://user/{user_id}/peers/{id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn identifier_validation_rules() {
        assert!(validate_identifier_part("alice"));
        assert!(validate_identifier_part("user_1@example.com"));
        assert!(validate_identifier_part("peer-1.2"));
        assert!(!validate_identifier_part(""));
        assert!(!validate_identifier_part("."));
        assert!(!validate_identifier_part(".."));
        assert!(!validate_identifier_part("a/b"));
        assert!(!validate_identifier_part("a b"));
        assert!(!validate_identifier_part("a@@b"));
    }

    #[test]
    fn normalize_peer_id_handles_optional_and_invalid() {
        assert_eq!(normalize_peer_id(None).unwrap(), None);
        assert_eq!(normalize_peer_id(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_peer_id(Some("  peer-1 ")).unwrap(),
            Some("peer-1".to_string())
        );
        assert!(matches!(
            normalize_peer_id(Some("../evil")),
            Err(PeerError::InvalidPeerId(_))
        ));
    }

    #[test]
    fn classify_canonical_uris() {
        let n = classify_uri("viking://resources/docs/a.md").unwrap();
        assert_eq!(n.scope, "resources");
        assert_eq!(n.content_type, "resource");
        assert_eq!(n.owner_user_id, None);
        assert_eq!(n.peer_id, None);

        let n = classify_uri("viking://user/alice/memories/notes").unwrap();
        assert_eq!(n.scope, "user");
        assert_eq!(n.owner_user_id.as_deref(), Some("alice"));
        assert_eq!(n.content_type, "memory");

        let n = classify_uri("viking://user/alice/peers/peer-1/memories/x").unwrap();
        assert_eq!(n.peer_id.as_deref(), Some("peer-1"));
        assert_eq!(n.content_type, "memory");
        assert_eq!(n.owner_user_id.as_deref(), Some("alice"));

        let n = classify_uri("viking://user/alice/skills/demo").unwrap();
        assert_eq!(n.content_type, "skill");

        let n = classify_uri("viking://agent/skills/demo").unwrap();
        assert_eq!(n.scope, "agent");
        assert_eq!(n.content_type, "skill");

        assert!(classify_uri("resources/a").is_err());
        assert!(classify_uri("viking://user/../x").is_err());
    }

    #[test]
    fn peer_namespace_uri_validates_parts() {
        assert_eq!(
            peer_namespace_uri("alice", "peer-1").unwrap(),
            "viking://user/alice/peers/peer-1"
        );
        assert!(peer_namespace_uri("bad/user", "p").is_err());
        assert!(peer_namespace_uri("alice", "../p").is_err());
    }

    #[test]
    fn peer_store_crud_roundtrip() {
        let dir = TempDir::new().unwrap();
        let store = PeerStore::new(dir.path().join("peers.json"));
        assert!(store.list().unwrap().is_empty());

        let rec = PeerRecord {
            peer_id: "peer-1".into(),
            namespace: String::new(),
            description: "first peer".into(),
        };
        store.set(rec).unwrap();
        let got = store.get("peer-1").unwrap().unwrap();
        assert_eq!(got.namespace, "user");
        assert_eq!(got.description, "first peer");
        assert_eq!(store.list().unwrap().len(), 1);

        store
            .set(PeerRecord {
                peer_id: "peer-1".into(),
                namespace: "team".into(),
                description: "updated".into(),
            })
            .unwrap();
        assert_eq!(store.get("peer-1").unwrap().unwrap().namespace, "team");

        assert!(store.delete("peer-1").unwrap());
        assert!(!store.delete("peer-1").unwrap());
        assert!(store.get("peer-1").unwrap().is_none());
    }

    #[test]
    fn peer_store_rejects_invalid_id() {
        let dir = TempDir::new().unwrap();
        let store = PeerStore::new(dir.path().join("peers.json"));
        let rec = PeerRecord {
            peer_id: "bad/id".into(),
            namespace: "user".into(),
            description: String::new(),
        };
        assert!(store.set(rec).is_err());
    }
}
