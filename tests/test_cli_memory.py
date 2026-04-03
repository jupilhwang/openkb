"""Tests for CLI memory sub-command."""

import argparse
import json
import os
import tempfile

import pytest

from remem.cli.memory_cmd import run_memory


@pytest.fixture()
def tmp_cache(tmp_path, monkeypatch):
    """Set up a temp cache dir for isolated memory store."""
    cache_dir = str(tmp_path / "cache")
    monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
    return cache_dir


def _ns(**kwargs) -> argparse.Namespace:
    """Build argparse Namespace with defaults for memory command."""
    defaults = {
        "action": "stats",
        "label": None,
        "content": None,
        "description": None,
        "scope": "all",
        "project": None,
        "tags": None,
        "limit": None,
        "importance": None,
        "related_to": None,
        "memory_type": None,
        "durability": None,
        "old_str": None,
        "new_str": None,
        "trigger": None,
        "query": None,
        "decay_aware": False,
        "min_importance": None,
        "include_archived": False,
        "include_event_logs": False,
        "clear_project": False,
        "json": False,
    }
    defaults.update(kwargs)
    return argparse.Namespace(**defaults)


class TestMemoryStats:
    """Test `remem memory stats`."""

    def test_stats_returns_zero_exit(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="stats"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "total" in out.lower() or "Total" in out

    def test_stats_json_output(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="stats", json=True))
        assert rc == 0
        out = capsys.readouterr().out
        parsed = json.loads(out)
        assert parsed["status"] == "ok"


class TestMemorySetAndGet:
    """Test `remem memory set` and `remem memory get`."""

    def test_set_creates_block(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="set", label="test_block", content="hello"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "Saved" in out or "test_block" in out

    def test_get_retrieves_block(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="test_get", content="get me"))
        capsys.readouterr()  # clear
        rc = run_memory(_ns(action="get", label="test_get"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "get me" in out

    def test_get_missing_block_returns_1(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="get", label="nonexistent"))
        assert rc == 1
        out = capsys.readouterr().out
        assert "not found" in out.lower()

    def test_get_requires_label(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="get", label=None))
        assert rc == 1
        out = capsys.readouterr().out
        assert "label" in out.lower()


class TestMemoryList:
    """Test `remem memory list`."""

    def test_list_empty_returns_zero(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="list"))
        assert rc == 0

    def test_list_shows_blocks(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="list_a", content="aaa"))
        run_memory(_ns(action="set", label="list_b", content="bbb"))
        capsys.readouterr()
        rc = run_memory(_ns(action="list"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "list_a" in out
        assert "list_b" in out


class TestMemoryDelete:
    """Test `remem memory delete`."""

    def test_delete_existing_block(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="to_delete", content="bye"))
        capsys.readouterr()
        rc = run_memory(_ns(action="delete", label="to_delete"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "Deleted" in out or "to_delete" in out

    def test_delete_missing_block_returns_1(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="delete", label="ghost"))
        assert rc == 1


class TestMemoryRecall:
    """Test `remem memory recall`."""

    def test_recall_session_start(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="recall", trigger="session_start"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "Recall" in out or "recall" in out.lower()

    def test_recall_invalid_trigger(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="recall", trigger="invalid"))
        assert rc == 1


class TestMemoryConsolidate:
    """Test `remem memory consolidate`."""

    def test_consolidate_returns_zero(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="consolidate"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "Consolidation" in out or "consolidat" in out.lower()


class TestMemorySearch:
    """Test `remem memory search` (in-memory, no hybrid)."""

    def test_search_with_query(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="searchable", content="python pytest"))
        capsys.readouterr()
        rc = run_memory(_ns(action="search", query="pytest"))
        assert rc == 0


class TestMemoryJsonOutput:
    """Test JSON output mode."""

    def test_set_json_output(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="set", label="json_test", content="data", json=True))
        assert rc == 0
        out = capsys.readouterr().out
        parsed = json.loads(out)
        assert parsed["status"] == "ok"

    def test_error_json_output(self, tmp_cache, capsys):
        rc = run_memory(_ns(action="get", label=None, json=True))
        assert rc == 1
        out = capsys.readouterr().out
        parsed = json.loads(out)
        assert parsed["status"] == "error"


class TestMemoryUpdate:
    """Test `remem memory update` (content append)."""

    def test_update_appends_content(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="upd", content="first"))
        capsys.readouterr()
        rc = run_memory(_ns(action="update", label="upd", content=" second"))
        assert rc == 0
        capsys.readouterr()
        run_memory(_ns(action="get", label="upd"))
        out = capsys.readouterr().out
        assert "first second" in out


class TestMemoryReplace:
    """Test `remem memory replace`."""

    def test_replace_in_block(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="repl", content="old text here"))
        capsys.readouterr()
        rc = run_memory(
            _ns(action="replace", label="repl", old_str="old", new_str="new")
        )
        assert rc == 0
        capsys.readouterr()
        run_memory(_ns(action="get", label="repl"))
        out = capsys.readouterr().out
        assert "new text here" in out


class TestMemoryRelated:
    """Test `remem memory related`."""

    def test_related_no_connections(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="isolated", content="alone"))
        capsys.readouterr()
        rc = run_memory(_ns(action="related", label="isolated"))
        assert rc == 0


class TestMemoryUnarchive:
    """Test `remem memory unarchive`."""

    def test_unarchive_non_archived_block(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="active_block", content="hi"))
        capsys.readouterr()
        rc = run_memory(_ns(action="unarchive", label="active_block"))
        # Returns 1 because block is not archived
        assert rc == 1


class TestMemoryPromote:
    """Test `remem memory promote`."""

    def test_promote_to_durable(self, tmp_cache, capsys):
        run_memory(_ns(action="set", label="prom", content="promote me"))
        capsys.readouterr()
        rc = run_memory(_ns(action="promote", label="prom", durability="durable"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "Promoted" in out or "durable" in out
