"""Tests for CLI sub-command routing in __main__.py."""

import json
import os
import subprocess
import sys

import pytest


@pytest.fixture()
def tmp_cache(tmp_path, monkeypatch):
    cache_dir = str(tmp_path / "cache")
    monkeypatch.setenv("REMEM_CACHE_DIR", cache_dir)
    return cache_dir


def _run_cli(
    *args: str, env_override: dict | None = None
) -> subprocess.CompletedProcess:
    """Run remem CLI as subprocess."""
    env = os.environ.copy()
    if env_override:
        env.update(env_override)
    return subprocess.run(
        [sys.executable, "-m", "remem", *args],
        capture_output=True,
        text=True,
        env=env,
        cwd=os.path.dirname(os.path.dirname(__file__)),
    )


class TestHelpOutput:
    """Test --help shows sub-commands."""

    def test_help_shows_subcommands(self):
        result = _run_cli("--help")
        assert result.returncode == 0
        assert "memory" in result.stdout
        assert "search" in result.stdout
        assert "system" in result.stdout
        assert "serve" in result.stdout

    def test_memory_help(self):
        result = _run_cli("memory", "--help")
        assert result.returncode == 0
        assert "action" in result.stdout.lower()


class TestSubcommandRouting:
    """Test sub-command routing via subprocess."""

    def test_memory_stats_smoke(self, tmp_path):
        env = {"REMEM_CACHE_DIR": str(tmp_path / "cache")}
        result = _run_cli("memory", "stats", env_override=env)
        assert result.returncode == 0
        assert "Total" in result.stdout or "total" in result.stdout.lower()

    def test_memory_stats_json(self, tmp_path):
        env = {"REMEM_CACHE_DIR": str(tmp_path / "cache")}
        result = _run_cli("memory", "stats", "--json", env_override=env)
        assert result.returncode == 0
        parsed = json.loads(result.stdout)
        assert parsed["status"] == "ok"

    def test_system_status_smoke(self, tmp_path):
        env = {"REMEM_CACHE_DIR": str(tmp_path / "cache")}
        result = _run_cli("system", "status", env_override=env)
        assert result.returncode == 0

    def test_search_memory_smoke(self, tmp_path):
        env = {"REMEM_CACHE_DIR": str(tmp_path / "cache")}
        result = _run_cli(
            "search", "--query", "test", "--collection", "memory", env_override=env
        )
        assert result.returncode == 0

    def test_search_documents_error(self, tmp_path):
        env = {"REMEM_CACHE_DIR": str(tmp_path / "cache")}
        result = _run_cli(
            "search", "--query", "test", "--collection", "documents", env_override=env
        )
        assert result.returncode == 1


class TestBackwardCompat:
    """Test backward compatibility: no sub-command defaults to serve."""

    def test_no_subcommand_shows_help_or_runs(self):
        # With no sub-command and no MCP host, it should either show help
        # or fail gracefully (not crash with argparse error)
        result = _run_cli()
        # Should not be argparse error (exit code 2)
        assert result.returncode != 2
