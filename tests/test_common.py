# tests/test_common.py
"""Tests for the shared _common module's unified _parse_frontmatter."""

import pytest
from remem._common import _parse_frontmatter


def test_parse_frontmatter_no_frontmatter():
    """No frontmatter returns empty dict and full text as body."""
    text = "just a body"
    meta, body = _parse_frontmatter(text)
    assert meta == {}
    assert body == "just a body"


def test_parse_frontmatter_string_values():
    """Basic string key-value pairs are parsed."""
    text = "---\nlabel: persona\nscope: global\n---\n\nbody content"
    meta, body = _parse_frontmatter(text)
    assert meta.get("label") == "persona"
    assert meta.get("scope") == "global"
    assert body.strip() == "body content"


def test_parse_frontmatter_handles_list_values():
    """List values like [a, b, c] are parsed to Python lists (journal.py behaviour)."""
    text = "---\ntags: [python, search, memory]\n---\n\nbody"
    meta, body = _parse_frontmatter(text)
    tags = meta.get("tags")
    assert isinstance(tags, list)
    assert "python" in tags
    assert "search" in tags
    assert "memory" in tags


def test_parse_frontmatter_handles_boolean_false():
    """Boolean false is parsed as Python False (memory_blocks.py behaviour)."""
    text = "---\nread_only: false\n---\n\nbody"
    meta, body = _parse_frontmatter(text)
    assert meta.get("read_only") is False


def test_parse_frontmatter_handles_boolean_true():
    """Boolean true is parsed as Python True (memory_blocks.py behaviour)."""
    text = "---\nread_only: true\n---\n\nbody"
    meta, body = _parse_frontmatter(text)
    assert meta.get("read_only") is True


def test_parse_frontmatter_handles_int_values():
    """Integer values are parsed as Python int (memory_blocks.py behaviour)."""
    text = "---\nlimit: 5000\n---\n\nbody"
    meta, body = _parse_frontmatter(text)
    assert meta.get("limit") == 5000
    assert isinstance(meta.get("limit"), int)


def test_parse_frontmatter_combined_types():
    """Unified function handles all types in a single document (superset)."""
    text = (
        "---\n"
        "label: persona\n"
        "description: Agent behavior\n"
        "limit: 5000\n"
        "read_only: false\n"
        "scope: global\n"
        "tags: [a, b]\n"
        "---\n\n"
        "## Body content\n"
    )
    meta, body = _parse_frontmatter(text)
    assert meta.get("label") == "persona"
    assert meta.get("limit") == 5000
    assert meta.get("read_only") is False
    assert isinstance(meta.get("tags"), list)
    assert "a" in meta.get("tags")
    assert "Body content" in body
