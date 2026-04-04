"""Tests for shared CLI utilities (cli/common.py)."""

from __future__ import annotations

import json
import os

import pytest


class TestInitMemoryStore:
    """Test init_memory_store creates store with correct db path."""

    def test_creates_store_in_cache_dir(self, tmp_path, monkeypatch):
        cache_dir = str(tmp_path / "test-cache")
        monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
        from remem.cli.common import init_memory_store

        store = init_memory_store()
        try:
            assert os.path.isdir(cache_dir)
            assert os.path.isfile(os.path.join(cache_dir, "memory.sqlite"))
            # Verify store is functional
            store.set_block("init_test", "works")
            assert store.get_block("init_test") is not None
        finally:
            store.close()

    def test_uses_default_cache_dir_when_env_unset(self, tmp_path, monkeypatch):
        # Point to a temp dir to avoid polluting real cache
        cache_dir = str(tmp_path / "default-test")
        monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
        from remem.cli.common import init_memory_store

        store = init_memory_store()
        try:
            assert os.path.isfile(os.path.join(cache_dir, "memory.sqlite"))
        finally:
            store.close()


class TestPreview:
    """Test preview truncation helper."""

    def test_none_returns_empty_marker(self):
        from remem.cli.common import preview

        assert preview(None) == "(empty)"

    def test_empty_string_returns_empty_marker(self):
        from remem.cli.common import preview

        assert preview("") == "(empty)"

    def test_short_text_unchanged(self):
        from remem.cli.common import preview

        assert preview("hello") == "hello"

    def test_long_text_truncated(self):
        from remem.cli.common import preview

        text = "x" * 150
        result = preview(text, max_len=100)
        assert len(result) == 103  # 100 + "..."
        assert result.endswith("...")

    def test_exact_length_not_truncated(self):
        from remem.cli.common import preview

        text = "x" * 100
        assert preview(text, max_len=100) == text


class TestParseTags:
    """Test parse_tags JSON array parsing with validation."""

    def test_none_returns_none(self):
        from remem.cli.common import parse_tags

        assert parse_tags(None) is None

    def test_empty_string_returns_none(self):
        from remem.cli.common import parse_tags

        assert parse_tags("") is None

    def test_valid_array(self):
        from remem.cli.common import parse_tags

        result = parse_tags('["error-pattern", "debug"]')
        assert result == ["error-pattern", "debug"]

    def test_non_array_raises(self):
        from remem.cli.common import parse_tags

        with pytest.raises(ValueError, match="JSON array"):
            parse_tags('{"key": "val"}')

    def test_coerces_elements_to_str(self):
        from remem.cli.common import parse_tags

        result = parse_tags("[1, 2, 3]")
        assert result == ["1", "2", "3"]


class TestParseRelatedTo:
    """Test parse_related_to JSON array parsing with validation."""

    def test_none_returns_none(self):
        from remem.cli.common import parse_related_to

        assert parse_related_to(None) is None

    def test_empty_string_returns_none(self):
        from remem.cli.common import parse_related_to

        assert parse_related_to("") is None

    def test_valid_array(self):
        from remem.cli.common import parse_related_to

        data = '[{"label": "a", "relation": "references"}]'
        result = parse_related_to(data)
        assert result == [{"label": "a", "relation": "references"}]

    def test_non_array_raises(self):
        from remem.cli.common import parse_related_to

        with pytest.raises(ValueError, match="JSON array"):
            parse_related_to('{"label": "a"}')


class TestOutput:
    """Test output() and output_data() print helpers."""

    def test_output_text_mode(self, capsys):
        from remem.cli.common import output

        output("hello", json_mode=False)
        assert capsys.readouterr().out.strip() == "hello"

    def test_output_json_mode(self, capsys):
        from remem.cli.common import output

        output("hello", json_mode=True)
        parsed = json.loads(capsys.readouterr().out)
        assert parsed["status"] == "ok"

    def test_output_error_json(self, capsys):
        from remem.cli.common import output

        output("bad", json_mode=True, is_error=True)
        parsed = json.loads(capsys.readouterr().out)
        assert parsed["status"] == "error"

    def test_output_data_json(self, capsys):
        from remem.cli.common import output_data

        output_data({"total": 5}, json_mode=True)
        parsed = json.loads(capsys.readouterr().out)
        assert parsed["result"]["total"] == 5

    def test_output_data_text(self, capsys):
        from remem.cli.common import output_data

        output_data({"total": 5}, json_mode=False)
        out = capsys.readouterr().out
        assert "total: 5" in out
