"""Tests for CLI search sub-command."""

import argparse
import json

import pytest

from remem.cli.search_cmd import run_search


@pytest.fixture()
def tmp_cache(tmp_path, monkeypatch):
    cache_dir = str(tmp_path / "cache")
    monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
    return cache_dir


def _ns(**kwargs) -> argparse.Namespace:
    defaults = {
        "query": "test",
        "collection": "memory",
        "limit": 5,
        "mode": "hybrid",
        "doc_id": None,
        "scope": "all",
        "project": None,
        "tags": None,
        "min_importance": None,
        "decay_aware": False,
        "max_age_days": None,
        "path_excludes": None,
        "include_event_logs": False,
        "json": False,
    }
    defaults.update(kwargs)
    return argparse.Namespace(**defaults)


class TestSearchMemoryCollection:
    """Test `remem search --collection memory`."""

    def test_memory_search_returns_zero(self, tmp_cache, capsys):
        rc = run_search(_ns(query="anything", collection="memory"))
        assert rc == 0

    def test_memory_search_finds_matching_block(self, tmp_cache, capsys):
        # Seed a block via direct store
        from remem.cli.common import init_memory_store

        store = init_memory_store()
        store.set_block("search_target", "python testing rocks")
        store.close()

        rc = run_search(_ns(query="python", collection="memory"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "search_target" in out

    def test_memory_search_json_output(self, tmp_cache, capsys):
        rc = run_search(_ns(query="test", collection="memory", json=True))
        assert rc == 0
        out = capsys.readouterr().out
        parsed = json.loads(out)
        assert parsed["status"] == "ok"


class TestSearchDocumentsCollection:
    """Test `remem search --collection documents` (should show error)."""

    def test_documents_search_returns_error(self, tmp_cache, capsys):
        rc = run_search(_ns(query="test", collection="documents"))
        assert rc == 1
        out = capsys.readouterr().out
        assert "server" in out.lower() or "serve" in out.lower()

    def test_all_collection_returns_error(self, tmp_cache, capsys):
        rc = run_search(_ns(query="test", collection="all"))
        assert rc == 1
        out = capsys.readouterr().out
        assert "server" in out.lower() or "serve" in out.lower()


class TestSearchDocId:
    """Test `remem search --doc-id`."""

    def test_doc_id_returns_error(self, tmp_cache, capsys):
        rc = run_search(_ns(doc_id="some-doc"))
        assert rc == 1
        out = capsys.readouterr().out
        assert "server" in out.lower() or "serve" in out.lower()


class TestSearchRequiresQuery:
    """Test `remem search` without query."""

    def test_no_query_returns_error(self, tmp_cache, capsys):
        rc = run_search(_ns(query=None, collection="memory"))
        assert rc == 1
