//! Layered YAML settings: embedded `config/defaults.yaml`, then the user file.
//!
//! The user file is `$OPENKB_CONFIG`, or `~/.config/openkb/config.yaml`. It may
//! hold any subset of keys; nested maps merge, other values replace.

use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

use serde::Deserialize;
use serde_yml::Value;

const DEFAULTS_YAML: &str = include_str!("../config/defaults.yaml");

#[derive(Debug, Clone, Deserialize)]
pub struct Settings {
    pub embedding: Embedding,
    pub rerank: Rerank,
    pub query_expansion: QueryExpansion,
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
            match serde_yml::from_value(deep_merge(defaults.clone(), user)) {
                Ok(s) => return s,
                Err(e) => eprintln!("openkb: ignoring invalid config file: {e}"),
            }
        }
        serde_yml::from_value(defaults).expect("config/defaults.yaml is invalid")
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

fn parse_defaults() -> Value {
    serde_yml::from_str(DEFAULTS_YAML).expect("config/defaults.yaml is not valid YAML")
}

fn user_config_path() -> Option<(PathBuf, bool)> {
    if let Some(p) = env::var_os("OPENKB_CONFIG").filter(|p| !p.is_empty()) {
        return Some((PathBuf::from(p), true));
    }
    let home = env::var_os("HOME")?;
    Some((PathBuf::from(home).join(".config/openkb/config.yaml"), false))
}

fn read_user_file() -> Option<Value> {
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
    match serde_yml::from_str::<Value>(&text) {
        Ok(Value::Null) => None,
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("openkb: ignoring {}: {e}", path.display());
            None
        }
    }
}

fn deep_merge(base: Value, over: Value) -> Value {
    match (base, over) {
        (Value::Mapping(mut b), Value::Mapping(o)) => {
            for (k, v) in o {
                let merged = match b.remove(&k) {
                    Some(old) => deep_merge(old, v),
                    None => v,
                };
                b.insert(k, merged);
            }
            Value::Mapping(b)
        }
        (_, over) => over,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    fn write_cfg(dir: &tempfile::TempDir, yaml: &str) -> PathBuf {
        let p = dir.path().join("config.yaml");
        std::fs::write(&p, yaml).unwrap();
        p
    }

    #[test]
    #[serial]
    fn defaults_load_without_user_file() {
        let dir = tempfile::TempDir::new().unwrap();
        env::set_var("OPENKB_CONFIG", dir.path().join("missing.yaml"));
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
        let p = write_cfg(&dir, "rerank:\n  model: my-rerank\nembedding:\n  base_url: http://h:1/v1\n");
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
        let p = write_cfg(&dir, "embedding: [not, a, map]\n");
        env::set_var("OPENKB_CONFIG", &p);
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.embedding.model, "embeddinggemma-300m-bf16");
    }

    #[test]
    #[serial]
    fn query_prefix_matches_model_name_case_insensitively() {
        let dir = tempfile::TempDir::new().unwrap();
        env::set_var("OPENKB_CONFIG", dir.path().join("missing.yaml"));
        let s = Settings::load();
        env::remove_var("OPENKB_CONFIG");
        assert_eq!(s.query_prefix_for("EmbeddingGemma-300m"), "task: search result | query: ");
        assert_eq!(s.query_prefix_for("bge-m3-mlx-fp16"), "");
    }
}
