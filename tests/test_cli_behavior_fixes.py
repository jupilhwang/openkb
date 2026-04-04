"""Tests for behavior fixes: falsy-zero traps and content append separator."""

from __future__ import annotations

import argparse
import json

import pytest

from remem.cli.memory_cmd import run_memory


@pytest.fixture()
def tmp_cache(tmp_path, monkeypatch):
    cache_dir = str(tmp_path / "cache")
    monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
    return cache_dir


def _ns(**kwargs) -> argparse.Namespace:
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


class TestFalsyZeroImportance:
    """Importance=0.0 must not be silently replaced by default."""

    def test_handoff_importance_zero_preserved(self, tmp_cache, capsys):
        """handoff with importance=0.0 should store 0.0, not fall back to 0.6."""
        from remem.cli.memory_actions import handle_handoff
        from remem.cli.common import init_memory_store

        store = init_memory_store()
        try:
            args = _ns(
                action="handoff",
                label="test_zero_imp",
                content="test",
                importance=0.0,
            )
            handle_handoff(store, args)
            block = store.get_block("test_zero_imp")
            assert block is not None
            assert block.importance == 0.0  # must NOT be 0.6
        finally:
            store.close()

    def test_distill_importance_zero_preserved(self, tmp_cache, capsys):
        """distill with importance=0.0 should store 0.0, not fall back to 0.7."""
        from remem.cli.memory_actions import handle_distill
        from remem.cli.common import init_memory_store

        store = init_memory_store()
        try:
            args = _ns(
                action="distill",
                label="test_zero_distill",
                content="test",
                importance=0.0,
            )
            handle_distill(store, args)
            block = store.get_block("test_zero_distill")
            assert block is not None
            assert block.importance == 0.0  # must NOT be 0.7
        finally:
            store.close()


class TestFalsyZeroLimit:
    """Limit=0 edge case (though unusual) should not silently become default."""

    def test_search_limit_zero_respected(self, tmp_cache, capsys):
        """memory search with --limit 0 should return empty, not 10 results."""
        run_memory(_ns(action="set", label="a1", content="hello world"))
        capsys.readouterr()
        rc = run_memory(_ns(action="search", query="hello", limit=0))
        assert rc == 0
        out = capsys.readouterr().out
        # With limit=0, should get "No memory blocks matching" (no results)
        assert "No memory blocks" in out


class TestContentAppendSeparator:
    """Update content append should use newline separator."""

    def test_update_appends_with_newline(self, tmp_cache, capsys):
        """Update should join existing + new content with newline."""
        run_memory(_ns(action="set", label="sep_test", content="line1"))
        capsys.readouterr()
        rc = run_memory(_ns(action="update", label="sep_test", content="line2"))
        assert rc == 0
        capsys.readouterr()
        run_memory(_ns(action="get", label="sep_test"))
        out = capsys.readouterr().out
        # Content should be "line1\nline2", not "line1line2"
        assert "line1\nline2" in out


class TestSearchExceptionHandling:
    """search_cmd._search_memory should return 2 on unexpected exceptions."""

    def test_search_memory_exception_returns_2(self, tmp_cache, capsys, monkeypatch):
        """If store.list_blocks raises, return code should be 2."""
        from remem.cli import search_cmd
        from remem.cli.common import init_memory_store

        original_init = search_cmd.init_memory_store

        def _broken_store():
            store = original_init()
            original_list = store.list_blocks

            def exploding_list(**kw):
                raise RuntimeError("db corruption")

            store.list_blocks = exploding_list
            return store

        monkeypatch.setattr(search_cmd, "init_memory_store", _broken_store)

        args = argparse.Namespace(
            query="test",
            collection="memory",
            limit=5,
            doc_id=None,
            scope="all",
            project=None,
            tags=None,
            include_event_logs=False,
            json=False,
        )
        rc = search_cmd.run_search(args)
        assert rc == 2
        out = capsys.readouterr().out
        assert "Error" in out
