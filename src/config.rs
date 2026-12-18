/// Configuration loading for openkb.
///
/// Reads environment variables with sensible defaults, matching
/// the Python `server.py::_load_config()` behavior exactly.
use std::env;
use std::path::PathBuf;

use crate::config_file::Settings;
use crate::types::{
    MAINTENANCE_INTERVAL_MINUTES_DEFAULT, MEMORY_MAX_BYTES_DEFAULT, MEMORY_MAX_ENTRIES_DEFAULT,
    MEMORY_PURGE_GRACE_DAYS_DEFAULT,
};

/// Application configuration loaded from env vars and the TOML config files.
#[derive(Debug, Clone)]
pub struct Config {
    /// Root directory to scan for documents.
    pub search_root: PathBuf,
    /// Path to the SQLite database file.
    pub db_path: PathBuf,
    /// Cache directory for embeddings and other data.
    pub cache_dir: PathBuf,
    /// Root directory for the virtual filesystem (resources, skills, peers).
    pub vfs_root: PathBuf,
    /// Embedding model name (see `config/defaults.toml`).
    pub embedding_model: String,
    /// Base URL for the OpenAI-compatible embedding API.
    pub embedding_base_url: String,
    /// Base URL for the rerank API.
    pub rerank_base_url: String,
    /// Reranker model name.
    pub rerank_model: String,
    /// Base URL for the query expansion chat API.
    pub query_expansion_base_url: String,
    /// Query expansion model name.
    pub query_expansion_model: String,
    /// Whether query expansion is enabled by default.
    pub query_expansion_enabled: bool,
    /// Whether to use the reranker in hybrid search.
    pub use_reranker: bool,
    /// Maximum number of memory entries.
    pub memory_max_entries: usize,
    /// Maximum total bytes for memory storage.
    pub memory_max_bytes: usize,
    /// Grace period (days) before purging archived blocks.
    pub memory_purge_grace_days: u64,
    /// Interval (minutes) between maintenance runs.
    pub maintenance_interval_minutes: u64,
    /// Text prepended to query strings before embedding (e.g. EmbeddingGemma's
    /// `task: search result | query: `). Documents are not prefixed.
    pub embedding_query_prefix: String,
}

impl Config {
    /// Load configuration: env vars, then the user config file, then the
    /// embedded `config/defaults.toml` (see [`crate::config_file`]).
    ///
    /// Env vars:
    /// - `SEARCH_ROOT` — document scan root (default: current dir)
    /// - `SEARCH_DB` — SQLite path (default: `~/.cache/openkb/index.sqlite`)
    /// - `OPENKB_CONFIG` — user config file (default: `~/.config/openkb/config.toml`)
    /// - `EMBEDDING_MODEL`, `OPENKB_EMBEDDING_BASE_URL` / `OPENAI_BASE_URL`,
    ///   `OPENKB_EMBEDDING_QUERY_PREFIX` — embedding settings
    /// - `OPENKB_RERANK_MODEL`, `OPENKB_RERANK_BASE_URL` — reranker settings
    /// - `OPENKB_QUERY_EXPANSION_MODEL`, `OPENKB_QUERY_EXPANSION_BASE_URL`,
    ///   `OPENKB_QUERY_EXPANSION` — query expansion settings
    /// - `SEARCH_RERANKER` — enable reranker (default: `true`)
    /// - `MEMORY_MAX_ENTRIES` — max entries (default: 2000)
    /// - `MEMORY_MAX_BYTES` — max bytes (default: 10485760)
    /// - `MEMORY_PURGE_GRACE_DAYS` — purge grace (default: 30)
    /// - `MEMORY_MAINTENANCE_INTERVAL_MINUTES` — maintenance interval (default: 30)
    pub fn from_env() -> Self {
        let search_root = PathBuf::from(env::var("SEARCH_ROOT").unwrap_or_else(|_| {
            env::current_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| ".".into())
        }));

        let default_db = default_db_path();
        let db_path = PathBuf::from(env::var("SEARCH_DB").unwrap_or(default_db));

        let cache_dir = db_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));

        let vfs_root = PathBuf::from(
            env::var("OPENKB_VFS_ROOT").unwrap_or_else(|_| {
                cache_dir.join("vfs").to_string_lossy().into_owned()
            }),
        );

        let settings = Settings::load();

        let embedding_model =
            env::var("EMBEDDING_MODEL").unwrap_or_else(|_| settings.embedding.model.clone());

        let embedding_query_prefix = env::var("OPENKB_EMBEDDING_QUERY_PREFIX")
            .unwrap_or_else(|_| settings.query_prefix_for(&embedding_model));

        let embedding_base_url = env::var("OPENKB_EMBEDDING_BASE_URL")
            .or_else(|_| env::var("OPENAI_BASE_URL"))
            .unwrap_or_else(|_| settings.embedding.base_url.clone());

        let rerank_base_url = env::var("OPENKB_RERANK_BASE_URL")
            .ok()
            .or_else(|| settings.rerank.base_url.clone())
            .unwrap_or_else(|| embedding_base_url.clone());

        let rerank_model =
            env::var("OPENKB_RERANK_MODEL").unwrap_or_else(|_| settings.rerank.model.clone());

        let query_expansion_base_url = env::var("OPENKB_QUERY_EXPANSION_BASE_URL")
            .ok()
            .or_else(|| settings.query_expansion.base_url.clone())
            .unwrap_or_else(|| embedding_base_url.clone());

        let query_expansion_model = env::var("OPENKB_QUERY_EXPANSION_MODEL")
            .unwrap_or_else(|_| settings.query_expansion.model.clone());

        let query_expansion_enabled = env::var("OPENKB_QUERY_EXPANSION")
            .map(|v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        let use_reranker = env::var("SEARCH_RERANKER")
            .map(|v| v.to_lowercase() != "false")
            .unwrap_or(true);

        let memory_max_entries = env::var("MEMORY_MAX_ENTRIES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MEMORY_MAX_ENTRIES_DEFAULT);

        let memory_max_bytes = env::var("MEMORY_MAX_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MEMORY_MAX_BYTES_DEFAULT);

        let memory_purge_grace_days = env::var("MEMORY_PURGE_GRACE_DAYS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MEMORY_PURGE_GRACE_DAYS_DEFAULT);

        let maintenance_interval_minutes = env::var("MEMORY_MAINTENANCE_INTERVAL_MINUTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(MAINTENANCE_INTERVAL_MINUTES_DEFAULT);

        Config {
            search_root,
            db_path,
            cache_dir,
            vfs_root,
            embedding_model,
            embedding_base_url,
            rerank_base_url,
            rerank_model,
            query_expansion_base_url,
            query_expansion_model,
            query_expansion_enabled,
            use_reranker,
            memory_max_entries,
            memory_max_bytes,
            memory_purge_grace_days,
            maintenance_interval_minutes,
            embedding_query_prefix,
        }
    }
}

/// Whether a base URL points at this machine (safe to auto-read the local omlx key).
pub fn url_is_local(base_url: &str) -> bool {
    let rest = base_url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(base_url);
    let host = rest.split(['/', ':']).next().unwrap_or("");
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]")
}

/// Read `auth.api_key` from an omlx settings JSON file.
pub fn read_omlx_api_key(path: &std::path::Path) -> Option<String> {
    let data = std::fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&data).ok()?;
    json.get("auth")?
        .get("api_key")?
        .as_str()
        .filter(|k| !k.is_empty())
        .map(String::from)
}

/// Resolve the bearer key for an LLM service base URL.
///
/// Env vars win; the local omlx key is only auto-read for local URLs.
pub fn resolve_api_key(base_url: &str) -> Option<String> {
    for key in ["OPENKB_API_KEY", "OPENAI_API_KEY"] {
        if let Ok(v) = env::var(key) {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    if !url_is_local(base_url) {
        return None;
    }
    let home = env::var_os("HOME")?;
    read_omlx_api_key(&std::path::PathBuf::from(home).join(".omlx/settings.json"))
}

/// Build the default database path: `~/.cache/openkb/index.sqlite`.
fn default_db_path() -> String {
    if let Some(home) = env::var_os("HOME") {
        let mut p = PathBuf::from(home);
        p.push(".cache");
        p.push("openkb");
        p.push("index.sqlite");
        p.to_string_lossy().into_owned()
    } else {
        ".cache/openkb/index.sqlite".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;
    use std::env;

    /// Helper: temporarily set env vars, run closure, then restore.
    fn with_env_vars<F: FnOnce()>(vars: &[(&str, &str)], f: F) {
        let originals: Vec<(&str, Option<String>)> =
            vars.iter().map(|(k, _)| (*k, env::var(k).ok())).collect();

        for (k, v) in vars {
            env::set_var(k, v);
        }

        f();

        for (k, original) in &originals {
            match original {
                Some(v) => env::set_var(k, v),
                None => env::remove_var(k),
            }
        }
    }

    #[test]
    #[serial]
    fn default_config_has_sensible_values() {
        // Clear env vars that might interfere
        let keys = [
            "SEARCH_ROOT",
            "SEARCH_DB",
            "OPENKB_CONFIG",
            "OPENKB_EMBEDDING_QUERY_PREFIX",
            "EMBEDDING_MODEL",
            "OPENAI_BASE_URL",
            "OPENKB_EMBEDDING_BASE_URL",
            "OPENKB_RERANK_BASE_URL",
            "OPENKB_RERANK_MODEL",
            "OPENKB_QUERY_EXPANSION_BASE_URL",
            "OPENKB_QUERY_EXPANSION_MODEL",
            "OPENKB_QUERY_EXPANSION",
            "SEARCH_RERANKER",
            "MEMORY_MAX_ENTRIES",
            "MEMORY_MAX_BYTES",
            "MEMORY_PURGE_GRACE_DAYS",
            "MEMORY_MAINTENANCE_INTERVAL_MINUTES",
        ];
        let originals: Vec<(&str, Option<String>)> =
            keys.iter().map(|k| (*k, env::var(k).ok())).collect();

        for k in &keys {
            env::remove_var(k);
        }
        env::set_var("OPENKB_CONFIG", "/nonexistent/openkb-test.toml");

        let cfg = Config::from_env();
        assert_eq!(cfg.embedding_model, "embeddinggemma-300m-bf16");
        assert_eq!(cfg.embedding_query_prefix, "task: search result | query: ");
        assert_eq!(cfg.embedding_base_url, "http://127.0.0.1:8001/v1");
        assert_eq!(cfg.rerank_base_url, "http://127.0.0.1:8001/v1");
        assert_eq!(cfg.rerank_model, "hs-rerank-1");
        assert_eq!(
            cfg.query_expansion_model,
            "qmd-query-expansion-1.7B"
        );
        assert!(!cfg.query_expansion_enabled);
        assert!(cfg.use_reranker);
        assert_eq!(cfg.memory_max_entries, 2000);
        assert_eq!(cfg.memory_max_bytes, 10_485_760);
        assert_eq!(cfg.memory_purge_grace_days, 30);
        assert_eq!(cfg.maintenance_interval_minutes, 30);
        assert!(cfg.db_path.to_string_lossy().contains("index.sqlite"));

        // Restore
        for (k, original) in &originals {
            match original {
                Some(v) => env::set_var(k, v),
                None => env::remove_var(k),
            }
        }
    }

    #[test]
    #[serial]
    fn config_reads_env_vars() {
        with_env_vars(
            &[
                ("SEARCH_ROOT", "/tmp/test-root"),
                ("SEARCH_DB", "/tmp/test.db"),
                ("EMBEDDING_MODEL", "custom-model"),
                ("OPENKB_EMBEDDING_BASE_URL", "http://example.com/v1"),
                ("OPENKB_RERANK_BASE_URL", "http://example.com/rerank"),
                ("OPENKB_RERANK_MODEL", "custom-rerank"),
                ("OPENKB_QUERY_EXPANSION_MODEL", "custom-expander"),
                ("OPENKB_QUERY_EXPANSION", "true"),
                ("SEARCH_RERANKER", "false"),
                ("MEMORY_MAX_ENTRIES", "500"),
                ("MEMORY_MAX_BYTES", "1024"),
                ("MEMORY_PURGE_GRACE_DAYS", "7"),
                ("MEMORY_MAINTENANCE_INTERVAL_MINUTES", "10"),
            ],
            || {
                let cfg = Config::from_env();
                assert_eq!(cfg.search_root, PathBuf::from("/tmp/test-root"));
                assert_eq!(cfg.db_path, PathBuf::from("/tmp/test.db"));
                assert_eq!(cfg.embedding_model, "custom-model");
                assert_eq!(cfg.embedding_base_url, "http://example.com/v1");
                assert_eq!(cfg.rerank_base_url, "http://example.com/rerank");
                assert_eq!(cfg.rerank_model, "custom-rerank");
                assert_eq!(cfg.query_expansion_model, "custom-expander");
                assert!(cfg.query_expansion_enabled);
                assert!(!cfg.use_reranker);
                assert_eq!(cfg.memory_max_entries, 500);
                assert_eq!(cfg.memory_max_bytes, 1024);
                assert_eq!(cfg.memory_purge_grace_days, 7);
                assert_eq!(cfg.maintenance_interval_minutes, 10);
            },
        );
    }

    #[test]
    #[serial]
    fn config_file_overrides_defaults_and_env_overrides_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[embedding]\nmodel = \"file-embed\"\nbase_url = \"http://file:1/v1\"\n[rerank]\nmodel = \"file-rerank\"\n",
        )
        .unwrap();
        with_env_vars(
            &[
                ("OPENKB_CONFIG", path.to_str().unwrap()),
                ("OPENKB_RERANK_MODEL", "env-rerank"),
            ],
            || {
                env::remove_var("EMBEDDING_MODEL");
                env::remove_var("OPENKB_EMBEDDING_BASE_URL");
                env::remove_var("OPENAI_BASE_URL");
                env::remove_var("OPENKB_RERANK_BASE_URL");
                env::remove_var("OPENKB_EMBEDDING_QUERY_PREFIX");
                let cfg = Config::from_env();
                assert_eq!(cfg.embedding_model, "file-embed");
                assert_eq!(cfg.embedding_base_url, "http://file:1/v1");
                assert_eq!(cfg.rerank_base_url, "http://file:1/v1");
                assert_eq!(cfg.rerank_model, "env-rerank");
                assert_eq!(cfg.embedding_query_prefix, "");
            },
        );
    }

    #[test]
    #[serial]
    fn reranker_defaults_to_true() {
        with_env_vars(&[], || {
            env::remove_var("SEARCH_RERANKER");
            let cfg = Config::from_env();
            assert!(cfg.use_reranker);
        });
    }

    #[test]
    #[serial]
    fn cache_dir_derived_from_db_path() {
        // Cache dir should always be the parent directory of the db_path
        with_env_vars(&[("SEARCH_DB", "/data/openkb/index.sqlite")], || {
            let cfg = Config::from_env();
            assert_eq!(
                cfg.cache_dir,
                cfg.db_path.parent().map(PathBuf::from).unwrap()
            );
        });
    }

    #[test]
    fn url_is_local_detects_loopback() {
        assert!(url_is_local("http://127.0.0.1:8001/v1"));
        assert!(url_is_local("http://localhost:11434/v1"));
        assert!(!url_is_local("https://api.openai.com/v1"));
    }

    #[test]
    fn read_omlx_api_key_reads_nested_auth() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"auth":{"api_key":"sk-test"}}"#).unwrap();
        assert_eq!(read_omlx_api_key(&path).as_deref(), Some("sk-test"));
        assert!(read_omlx_api_key(&dir.path().join("missing.json")).is_none());
    }

    #[test]
    #[serial]
    fn default_db_path_contains_cache_dir() {
        let path = default_db_path();
        assert!(path.contains("openkb"));
        assert!(path.ends_with("index.sqlite"));
    }
}
