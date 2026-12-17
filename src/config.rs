/// Configuration loading for openkb.
///
/// Reads environment variables with sensible defaults, matching
/// the Python `server.py::_load_config()` behavior exactly.
use std::env;
use std::path::PathBuf;

use crate::types::{
    MAINTENANCE_INTERVAL_MINUTES_DEFAULT, MEMORY_MAX_BYTES_DEFAULT, MEMORY_MAX_ENTRIES_DEFAULT,
    MEMORY_PURGE_GRACE_DAYS_DEFAULT,
};

/// Application configuration loaded from environment variables.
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
    /// Embedding model name (e.g. "bge-m3:latest").
    pub embedding_model: String,
    /// Base URL for the OpenAI-compatible embedding API.
    pub embedding_base_url: String,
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
}

impl Config {
    /// Load configuration from environment variables with defaults.
    ///
    /// Env vars (matching Python implementation):
    /// - `SEARCH_ROOT` — document scan root (default: current dir)
    /// - `SEARCH_DB` — SQLite path (default: `~/.cache/openkb/index.sqlite`)
    /// - `EMBEDDING_MODEL` — model name (default: `bge-m3:latest`)
    /// - `OPENAI_BASE_URL` — embedding API base (default: `http://localhost:11434/v1`)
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

        let embedding_model =
            env::var("EMBEDDING_MODEL").unwrap_or_else(|_| "bge-m3:latest".into());

        let embedding_base_url =
            env::var("OPENAI_BASE_URL").unwrap_or_else(|_| "http://localhost:11434/v1".into());

        let use_reranker = env::var("SEARCH_RERANKER")
            .map(|v| v.to_lowercase() == "true")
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
            use_reranker,
            memory_max_entries,
            memory_max_bytes,
            memory_purge_grace_days,
            maintenance_interval_minutes,
        }
    }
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
            "EMBEDDING_MODEL",
            "OPENAI_BASE_URL",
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

        let cfg = Config::from_env();
        assert_eq!(cfg.embedding_model, "bge-m3:latest");
        assert_eq!(cfg.embedding_base_url, "http://localhost:11434/v1");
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
                ("OPENAI_BASE_URL", "http://example.com/v1"),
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
    #[serial]
    fn default_db_path_contains_cache_dir() {
        let path = default_db_path();
        assert!(path.contains("openkb"));
        assert!(path.ends_with("index.sqlite"));
    }
}
