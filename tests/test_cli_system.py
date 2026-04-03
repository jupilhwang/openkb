"""Tests for CLI system sub-command."""

import argparse
import json

import pytest

from remem.cli.system_cmd import run_system


@pytest.fixture()
def tmp_cache(tmp_path, monkeypatch):
    cache_dir = str(tmp_path / "cache")
    monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
    return cache_dir


def _ns(**kwargs) -> argparse.Namespace:
    defaults = {
        "action": "status",
        "path": None,
        "project": None,
        "json": False,
    }
    defaults.update(kwargs)
    return argparse.Namespace(**defaults)


class TestSystemStatus:
    """Test `remem system status`."""

    def test_status_returns_zero(self, tmp_cache, capsys):
        rc = run_system(_ns(action="status"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "cache" in out.lower() or "memory" in out.lower()

    def test_status_json_output(self, tmp_cache, capsys):
        rc = run_system(_ns(action="status", json=True))
        assert rc == 0
        out = capsys.readouterr().out
        parsed = json.loads(out)
        assert parsed["status"] == "ok"


class TestSystemCheckOnboarding:
    """Test `remem system check-onboarding`."""

    def test_check_onboarding_no_project_overview(self, tmp_cache, capsys):
        rc = run_system(_ns(action="check-onboarding"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "not found" in out.lower() or "no" in out.lower()

    def test_check_onboarding_with_project_overview(self, tmp_cache, capsys):
        from remem.cli.memory_cmd import _init_memory_store

        store = _init_memory_store()
        store.set_block("project-overview", "This is a project")
        store.close()

        rc = run_system(_ns(action="check-onboarding"))
        assert rc == 0
        out = capsys.readouterr().out
        assert "found" in out.lower() or "exists" in out.lower()


class TestSystemServerOnlyActions:
    """Test actions that require server mode."""

    def test_maintenance_returns_error(self, tmp_cache, capsys):
        rc = run_system(_ns(action="maintenance"))
        assert rc == 1
        out = capsys.readouterr().out
        assert "server" in out.lower()

    def test_onboarding_returns_error(self, tmp_cache, capsys):
        rc = run_system(_ns(action="onboarding"))
        assert rc == 1

    def test_index_returns_error(self, tmp_cache, capsys):
        rc = run_system(_ns(action="index"))
        assert rc == 1
