"""Tests for CLI formatter module."""

import json

from remem.cli.formatter import format_output


class TestFormatOutput:
    """Test format_output dispatches correctly between text and JSON."""

    def test_text_string_passthrough(self):
        """Text mode passes strings through unchanged."""
        result = format_output("hello world", json_mode=False)
        assert result == "hello world"

    def test_text_dict_renders_yaml_like(self):
        """Text mode renders dicts as key: value lines."""
        data = {"total": 10, "active": 8}
        result = format_output(data, json_mode=False)
        assert "total: 10" in result
        assert "active: 8" in result

    def test_text_list_renders_items(self):
        """Text mode renders lists as line-per-item."""
        data = ["one", "two", "three"]
        result = format_output(data, json_mode=False)
        assert "one" in result
        assert "two" in result
        assert "three" in result

    def test_json_string_wraps_in_envelope(self):
        """JSON mode wraps string result in status envelope."""
        result = format_output("hello", json_mode=True)
        parsed = json.loads(result)
        assert parsed["status"] == "ok"
        assert parsed["result"] == "hello"

    def test_json_dict_wraps_in_envelope(self):
        """JSON mode wraps dict result in status envelope."""
        data = {"total": 10}
        result = format_output(data, json_mode=True)
        parsed = json.loads(result)
        assert parsed["status"] == "ok"
        assert parsed["result"] == {"total": 10}

    def test_json_error_wraps_with_error_status(self):
        """JSON mode with error flag uses 'error' status."""
        result = format_output("bad input", json_mode=True, is_error=True)
        parsed = json.loads(result)
        assert parsed["status"] == "error"
        assert parsed["result"] == "bad input"

    def test_text_empty_string(self):
        """Text mode handles empty string."""
        result = format_output("", json_mode=False)
        assert result == ""

    def test_text_nested_dict(self):
        """Text mode renders nested dicts with indentation."""
        data = {"section": {"key": "val"}}
        result = format_output(data, json_mode=False)
        assert "section:" in result
        assert "key: val" in result
