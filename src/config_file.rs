//! Layered TOML settings: embedded `config/defaults.toml`, then the user file.
//!
//! The user file is `$OPENKB_CONFIG`, or `~/.config/openkb/config.toml`. It may
//! hold any subset of keys; nested maps merge, other values replace.

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

use serde::Deserialize;
use toml::{Table, Value};

const DEFAULTS_TOML: &str = include_str!("../config/defaults.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub embedding: Embedding,
    pub rerank: Rerank,
    pub query_expansion: QueryExpansion,
    pub memory: Memory,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Memory {
    pub dedup: Dedup,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Dedup {
    pub merge_threshold: f64,
    pub review_threshold: f64,
    pub embed_timeout_secs: u64,
    pub embed_backoff_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Embedding {
    pub model: String,
    pub base_url: String,
    #[serde(default)]
    pub query_prefixes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Rerank {
    pub model: String,
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct QueryExpansion {
    pub model: String,
    pub base_url: Option<String>,
    #[serde(default)]
    pub fallback_models: Vec<String>,
}

impl Settings {
    /// Defaults merged with the user file. A broken user file is reported on
    /// stderr and ignored, so search keeps working with the defaults.
    pub fn load() -> Self {
        let defaults = parse_defaults();
        if let Some(user) = read_user_file() {
            match deep_merge(defaults.clone(), user).try_into() {
                Ok(s) => return s,
                Err(e) => eprintln!("openkb: ignoring invalid config file: {e}"),
            }
        }
        defaults.try_into().expect("config/defaults.toml is invalid")
    }

    /// Embedded defaults only, ignoring the user file. Lets tests run isolated
    /// from the machine's real configuration.
    pub fn defaults() -> Self {
        parse_defaults().try_into().expect("config/defaults.toml is invalid")
    }

    /// Query prefix for `model`: the first configured key found in its name.
    pub fn query_prefix_for(&self, model: &str) -> String {
        let model = model.to_lowercase();
        self.embedding
            .query_prefixes
            .iter()
            .find(|(key, _)| model.contains(&key.to_lowercase()))
            .map(|(_, prefix)| prefix.clone())
            .unwrap_or_default()
    }
}

fn parse_defaults() -> Table {
    DEFAULTS_TOML.parse().expect("config/defaults.toml is not valid TOML")
}

fn user_config_path() -> Option<(PathBuf, bool)> {
    if let Some(p) = env::var_os("OPENKB_CONFIG").filter(|p| !p.is_empty()) {
        return Some((PathBuf::from(p), true));
    }
    let home = env::var_os("HOME")?;
    Some((PathBuf::from(home).join(".config/openkb/config.toml"), false))
}

fn read_user_file() -> Option<Table> {
    let (path, explicit) = user_config_path()?;
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            if explicit {
                eprintln!("openkb: cannot read {}: {e}", path.display());
            }
            return None;
        }
    };
    match text.parse::<Table>() {
        Ok(t) => Some(t),
        Err(e) => {
            eprintln!("openkb: ignoring {}: {e}", path.display());
            None
        }
    }
}

fn deep_merge(mut base: Table, over: Table) -> Table {
    for (key, value) in over {
        let merged = match (base.remove(&key), value) {
            (Some(Value::Table(b)), Value::Table(o)) => Value::Table(deep_merge(b, o)),
            (_, v) => v,
        };
        base.insert(key, merged);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn write_cfg(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let p = dir.path().join("config.toml");
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    #[serial]
    fn defaults_load_without_user_file() {
        let dir = tempfile::TempDir::new().unwrap();
        env::set_var("OPENKB_CONFIG", dir.path().join("missing.toml"));
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.embedding.model, "embeddinggemma-300m-bf16");
        assert_eq!(s.rerank.model, "hs-rerank-1");
        assert_eq!(s.query_expansion.model, "qmd-query-expansion-1.7B");
        assert_eq!(s.query_expansion.fallback_models.len(), 3);
    }

    #[test]
    #[serial]
    fn user_file_overrides_only_the_keys_it_sets() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = write_cfg(&dir, "[rerank]\nmodel = \"my-rerank\"\n[embedding]\nbase_url = \"http://h:1/v1\"\n");
        env::set_var("OPENKB_CONFIG", &p);
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.rerank.model, "my-rerank");
        assert_eq!(s.embedding.base_url, "http://h:1/v1");
        assert_eq!(s.embedding.model, "embeddinggemma-300m-bf16");
        assert!(s.embedding.query_prefixes.contains_key("embeddinggemma"));
    }

    #[test]
    #[serial]
    fn invalid_user_file_falls_back_to_defaults() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = write_cfg(&dir, "embedding = [1, 2\n");
        env::set_var("OPENKB_CONFIG", &p);
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.embedding.model, "embeddinggemma-300m-bf16");
    }

    #[test]
    #[serial]
    fn query_prefix_matches_model_name_case_insensitively() {
        let dir = tempfile::TempDir::new().unwrap();
        env::set_var("OPENKB_CONFIG", dir.path().join("missing.toml"));
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.query_prefix_for("EmbeddingGemma-300m"), "task: search result | query: ");
        assert_eq!(s.query_prefix_for("bge-m3-mlx-fp16"), "");
    }
}
