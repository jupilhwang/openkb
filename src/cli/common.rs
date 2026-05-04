//! Shared CLI utilities — initialization, output helpers, and parsing.
//!
//! Single source of truth for `MemoryBlockStore` initialization,
//! tag/related-to parsing, and text preview truncation.

use std::path::PathBuf;

use crate::memory_blocks::MemoryBlockStore;

/// Return the default cache directory: `~/.cache/opencode-remem`.
///
/// Respects `REMEM_CACHE_DIR` env var if set.
pub fn default_cache_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("REMEM_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cache")
        .join("opencode-remem")
}

/// Initialize a `MemoryBlockStore` at the default cache path.
///
/// Creates the cache directory if it doesn't exist.
pub fn init_memory_store() -> anyhow::Result<MemoryBlockStore> {
    let cache_dir = default_cache_dir();
    std::fs::create_dir_all(&cache_dir)?;
    let db_path = cache_dir.join("memory.sqlite");
    Ok(MemoryBlockStore::new(&db_path)?)
}

/// Truncate text for display, returning "(empty)" for empty/blank input.
///
/// Handles multi-byte UTF-8 characters safely by finding the nearest
/// char boundary at or before `max_len`.
pub fn preview(text: &str, max_len: usize) -> String {
    if text.is_empty() {
        return "(empty)".to_string();
    }
    if text.len() <= max_len {
        return text.to_string();
    }
    // Find the nearest char boundary at or before max_len
    let mut end = max_len;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

/// Parse a `--tags` JSON array string into a `Vec<String>`.
///
/// Returns `Ok(None)` if input is `None`.
/// Returns `Err` if the JSON is invalid or not an array.
pub fn parse_tags(raw: Option<&str>) -> anyhow::Result<Option<Vec<String>>> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let parsed: serde_json::Value = serde_json::from_str(s)?;
    match parsed {
        serde_json::Value::Array(arr) => {
            let tags: Vec<String> = arr
                .into_iter()
                .map(|v| match v {
                    serde_json::Value::String(s) => s,
                    other => other.to_string(),
                })
                .collect();
            Ok(Some(tags))
        }
        _ => anyhow::bail!("--tags must be a JSON array, got: {s}"),
    }
}

/// Parse a `--related-to` JSON array string into a `Vec<serde_json::Value>`.
///
/// Returns `Ok(None)` if input is `None`.
pub fn parse_related_to(raw: Option<&str>) -> anyhow::Result<Option<Vec<serde_json::Value>>> {
    let Some(s) = raw else {
        return Ok(None);
    };
    let parsed: serde_json::Value = serde_json::from_str(s)?;
    match parsed {
        serde_json::Value::Array(arr) => Ok(Some(arr)),
        _ => anyhow::bail!("--related-to must be a JSON array, got: {s}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    fn preview_empty_returns_marker() {
        assert_eq!(preview("", 100), "(empty)");
    }

    #[test]
    fn preview_short_text_unchanged() {
        assert_eq!(preview("hello", 100), "hello");
    }

    #[test]
    fn preview_long_text_truncated() {
        let text = "a".repeat(200);
        let result = preview(&text, 50);
        assert_eq!(result.len(), 53); // 50 chars + "..."
        assert!(result.ends_with("..."));
    }

    #[test]
    fn preview_multibyte_does_not_panic() {
        let text = "한글 테스트 문자열입니다 이것은 긴 텍스트입니다";
        let result = preview(text, 10);
        assert!(result.ends_with("..."));
        // Should not panic on multi-byte boundary
    }

    #[test]
    fn parse_tags_none_returns_none() {
        assert!(parse_tags(None).unwrap().is_none());
    }

    #[test]
    fn parse_tags_valid_array() {
        let result = parse_tags(Some(r#"["tag1","tag2"]"#)).unwrap().unwrap();
        assert_eq!(result, vec!["tag1", "tag2"]);
    }

    #[test]
    fn parse_tags_empty_array() {
        let result = parse_tags(Some("[]")).unwrap().unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn parse_tags_invalid_json_returns_error() {
        let result = parse_tags(Some("not json"));
        assert!(result.is_err());
    }

    #[test]
    fn parse_tags_non_array_returns_error() {
        let result = parse_tags(Some(r#"{"key": "value"}"#));
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(err_msg.contains("JSON array"), "got: {err_msg}");
    }

    #[test]
    fn parse_related_to_none_returns_none() {
        assert!(parse_related_to(None).unwrap().is_none());
    }

    #[test]
    fn parse_related_to_valid_array() {
        let result = parse_related_to(Some(r#"[{"label":"block1","relation":"references"}]"#))
            .unwrap()
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["label"], "block1");
    }

    #[test]
    fn parse_related_to_non_array_returns_error() {
        let result = parse_related_to(Some(r#""string""#));
        assert!(result.is_err());
    }

    #[test]
    #[serial]
    fn default_cache_dir_contains_opencode_remem() {
        // Clear env var to test default path
        let original = std::env::var("REMEM_CACHE_DIR").ok();
        std::env::remove_var("REMEM_CACHE_DIR");

        let dir = default_cache_dir();
        assert!(
            dir.to_string_lossy().contains("opencode-remem"),
            "got: {}",
            dir.display()
        );

        // Restore
        if let Some(v) = original {
            std::env::set_var("REMEM_CACHE_DIR", v);
        }
    }

    #[test]
    #[serial]
    fn default_cache_dir_respects_env_var() {
        let original = std::env::var("REMEM_CACHE_DIR").ok();
        std::env::set_var("REMEM_CACHE_DIR", "/tmp/test-remem-cache");

        let dir = default_cache_dir();
        assert_eq!(dir, PathBuf::from("/tmp/test-remem-cache"));

        // Restore
        match original {
            Some(v) => std::env::set_var("REMEM_CACHE_DIR", v),
            None => std::env::remove_var("REMEM_CACHE_DIR"),
        }
    }
}
