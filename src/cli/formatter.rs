//! Output formatting for CLI subcommands.
//!
//! Provides text and JSON output formatters. Text mode passes through
//! strings directly; JSON mode wraps in `{"status": "ok"|"error", "result": ...}`.

use serde_json::Value;

/// Print plain text to stdout.
pub fn print_text(output: &str) {
    println!("{output}");
}

/// Print a JSON value (pretty-printed) to stdout.
pub fn print_json(value: &Value) {
    match serde_json::to_string_pretty(value) {
        Ok(s) => println!("{s}"),
        Err(_) => println!("{{}}"),
    }
}

/// Format data as a JSON envelope with status.
pub fn format_json_envelope(data: Value, is_error: bool) -> Value {
    let status = if is_error { "error" } else { "ok" };
    serde_json::json!({
        "status": status,
        "result": data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn format_json_envelope_ok() {
        let result = format_json_envelope(json!("hello"), false);
        assert_eq!(result["status"], "ok");
        assert_eq!(result["result"], "hello");
    }

    #[test]
    fn format_json_envelope_error() {
        let result = format_json_envelope(json!("bad input"), true);
        assert_eq!(result["status"], "error");
        assert_eq!(result["result"], "bad input");
    }

    #[test]
    fn format_json_envelope_with_object() {
        let data = json!({"count": 42, "items": ["a", "b"]});
        let result = format_json_envelope(data.clone(), false);
        assert_eq!(result["status"], "ok");
        assert_eq!(result["result"], data);
    }
}
