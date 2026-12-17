/// Common utilities shared across openkb modules.
///
/// Ported from Python `_common.py`. Provides YAML frontmatter parsing
/// with fallback for environments without a full YAML parser.
use std::collections::HashMap;

use serde_json::Value;

/// Parse YAML frontmatter delimited by `---` from the start of `text`.
///
/// Returns `(metadata, body)` where `metadata` is a map of parsed
/// key-value pairs and `body` is the remaining text after the closing `---`.
///
/// Supports:
/// - Lists: `tags: [a, b]` → `Value::Array`
/// - Booleans: `read_only: true` → `Value::Bool`
/// - Integers: `limit: 5000` → `Value::Number`
/// - Floats: `score: 0.5` → `Value::Number`
/// - Strings: everything else → `Value::String`
///
/// If no frontmatter is found, returns an empty map and the original text.
pub fn parse_frontmatter(text: &str) -> (HashMap<String, Value>, &str) {
    // Match pattern: starts with "---\n", then content, then "\n---\n"
    if !text.starts_with("---") {
        return (HashMap::new(), text);
    }

    // Find the opening delimiter line
    let after_first = match text.strip_prefix("---") {
        Some(rest) => rest,
        None => return (HashMap::new(), text),
    };

    // Must be followed by optional whitespace then newline
    let after_first = after_first.trim_start_matches(' ');
    if !after_first.starts_with('\n') {
        return (HashMap::new(), text);
    }
    let after_first = &after_first[1..]; // skip the newline

    // Find the closing "---" on its own line
    let closing_pos = find_closing_delimiter(after_first);
    let closing_pos = match closing_pos {
        Some(pos) => pos,
        None => return (HashMap::new(), text),
    };

    let yaml_block = &after_first[..closing_pos];

    // Find where the body starts (after closing "---\n")
    let rest = &after_first[closing_pos..];
    let body_start = rest
        .find('\n')
        .map(|i| closing_pos + i + 1)
        .unwrap_or(after_first.len());
    let body = &after_first[body_start..];

    let meta = parse_yaml_block(yaml_block);
    (meta, body)
}

/// Find the position of the closing `---` delimiter.
fn find_closing_delimiter(text: &str) -> Option<usize> {
    for (i, line) in text.lines().enumerate() {
        if line.trim() == "---" {
            // Calculate byte offset
            let offset: usize = text.lines().take(i).map(|l| l.len() + 1).sum();
            return Some(offset);
        }
    }
    None
}

/// Parse a YAML block into key-value pairs using simple line-by-line parsing.
fn parse_yaml_block(block: &str) -> HashMap<String, Value> {
    let mut meta = HashMap::new();

    for line in block.lines() {
        if let Some((key, val_str)) = line.split_once(':') {
            let key = key.trim().to_string();
            if key.is_empty() {
                continue;
            }
            let val_str = val_str.trim();
            let value = parse_yaml_value(val_str);
            meta.insert(key, value);
        }
    }

    meta
}

/// Parse a single YAML value string into a `serde_json::Value`.
fn parse_yaml_value(val: &str) -> Value {
    // List: [a, b, c]
    if val.starts_with('[') && val.ends_with(']') {
        let inner = &val[1..val.len() - 1];
        let items: Vec<Value> = inner
            .split(',')
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                let s = s.trim().trim_matches('\'').trim_matches('"');
                Value::String(s.to_string())
            })
            .collect();
        return Value::Array(items);
    }

    // Boolean
    if val.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if val.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }

    // Integer
    if let Ok(n) = val.parse::<i64>() {
        return Value::Number(n.into());
    }

    // Float
    if let Ok(f) = val.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return Value::Number(n);
        }
    }

    // String (default)
    Value::String(val.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_frontmatter_returns_empty_meta_and_full_text() {
        let text = "Just some content\nwith multiple lines.";
        let (meta, body) = parse_frontmatter(text);
        assert!(meta.is_empty());
        assert_eq!(body, text);
    }

    #[test]
    fn basic_frontmatter_parsed() {
        let text = "---\ntitle: Hello\nauthor: World\n---\nBody text here.";
        let (meta, body) = parse_frontmatter(text);
        assert_eq!(meta.get("title"), Some(&Value::String("Hello".into())));
        assert_eq!(meta.get("author"), Some(&Value::String("World".into())));
        assert_eq!(body, "Body text here.");
    }

    #[test]
    fn frontmatter_with_boolean_values() {
        let text = "---\nread_only: true\narchived: false\n---\nContent.";
        let (meta, body) = parse_frontmatter(text);
        assert_eq!(meta.get("read_only"), Some(&Value::Bool(true)));
        assert_eq!(meta.get("archived"), Some(&Value::Bool(false)));
        assert_eq!(body, "Content.");
    }

    #[test]
    fn frontmatter_with_integer_values() {
        let text = "---\nlimit: 5000\ncount: 0\n---\nBody.";
        let (meta, body) = parse_frontmatter(text);
        assert_eq!(meta.get("limit"), Some(&Value::Number(5000.into())));
        assert_eq!(meta.get("count"), Some(&Value::Number(0.into())));
        assert_eq!(body, "Body.");
    }

    #[test]
    fn frontmatter_with_list_values() {
        let text = "---\ntags: [a, b, c]\n---\nBody.";
        let (meta, body) = parse_frontmatter(text);
        let tags = meta.get("tags").unwrap();
        let arr = tags.as_array().unwrap();
        assert_eq!(arr.len(), 3);
        assert_eq!(arr[0], Value::String("a".into()));
        assert_eq!(arr[1], Value::String("b".into()));
        assert_eq!(arr[2], Value::String("c".into()));
        assert_eq!(body, "Body.");
    }

    #[test]
    fn frontmatter_with_quoted_list_items() {
        let text = "---\ntags: ['hello', \"world\"]\n---\nBody.";
        let (meta, _body) = parse_frontmatter(text);
        let tags = meta.get("tags").unwrap().as_array().unwrap();
        assert_eq!(tags[0], Value::String("hello".into()));
        assert_eq!(tags[1], Value::String("world".into()));
    }

    #[test]
    fn no_closing_delimiter_returns_no_meta() {
        let text = "---\ntitle: Hello\nNo closing delimiter.";
        let (meta, body) = parse_frontmatter(text);
        assert!(meta.is_empty());
        assert_eq!(body, text);
    }

    #[test]
    fn empty_frontmatter_block() {
        let text = "---\n---\nBody only.";
        let (meta, body) = parse_frontmatter(text);
        assert!(meta.is_empty());
        assert_eq!(body, "Body only.");
    }

    #[test]
    fn text_not_starting_with_delimiter() {
        let text = "Some text\n---\ntitle: Hello\n---\nBody.";
        let (meta, body) = parse_frontmatter(text);
        assert!(meta.is_empty());
        assert_eq!(body, text);
    }

    #[test]
    fn frontmatter_with_empty_body() {
        let text = "---\nkey: value\n---\n";
        let (meta, body) = parse_frontmatter(text);
        assert_eq!(meta.get("key"), Some(&Value::String("value".into())));
        assert!(body.is_empty() || body.trim().is_empty());
    }

    #[test]
    fn parse_yaml_value_handles_all_types() {
        assert_eq!(parse_yaml_value("true"), Value::Bool(true));
        assert_eq!(parse_yaml_value("false"), Value::Bool(false));
        assert_eq!(parse_yaml_value("TRUE"), Value::Bool(true));
        assert_eq!(parse_yaml_value("42"), Value::Number(42.into()));
        assert_eq!(parse_yaml_value("hello"), Value::String("hello".into()));
        assert!(parse_yaml_value("[a, b]").is_array());
    }

    #[test]
    fn frontmatter_with_float_value() {
        let text = "---\nscore: 0.75\n---\nBody.";
        let (meta, _body) = parse_frontmatter(text);
        let score = meta.get("score").unwrap();
        assert!(score.is_number());
        assert!((score.as_f64().unwrap() - 0.75).abs() < f64::EPSILON);
    }
}
