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


class TestServeTransportArgs:
    """Tests for --transport, --host, --port CLI arguments on serve subparser."""

    def test_serve_help_shows_transport(self):
        result = _run_cli("serve", "--help")
        assert result.returncode == 0
        assert "--transport" in result.stdout

    def test_serve_help_shows_host(self):
        result = _run_cli("serve", "--help")
        assert result.returncode == 0
        assert "--host" in result.stdout

    def test_serve_help_shows_port(self):
        result = _run_cli("serve", "--help")
        assert result.returncode == 0
        assert "--port" in result.stdout

    def test_serve_transport_choices(self):
        """Invalid transport choice should fail with exit code 2."""
        result = _run_cli("serve", "--transport", "invalid")
        assert result.returncode == 2

    def test_search_root_accepts_multiple(self):
        """--search-root should accept multiple values via nargs='*'."""
        result = _run_cli("serve", "--help")
        assert result.returncode == 0
        # The help text should indicate it accepts multiple values
        # (nargs="*" shows [SEARCH_ROOT ...] in help)
        assert "SEARCH_ROOT" in result.stdout


class TestServeTransportParsing:
    """Tests for _build_parser + _run_serve transport argument parsing."""

    def test_parser_transport_default_is_stdio(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve"])
        assert args.transport == "stdio"

    def test_parser_transport_sse(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve", "--transport", "sse"])
        assert args.transport == "sse"

    def test_parser_transport_streamable_http(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve", "--transport", "streamable-http"])
        assert args.transport == "streamable-http"

    def test_parser_host_default(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve"])
        assert args.host == "127.0.0.1"

    def test_parser_port_default(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve"])
        assert args.port == 3927

    def test_parser_port_custom(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve", "--port", "8080"])
        assert args.port == 8080

    def test_parser_search_root_multiple(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(
            ["serve", "--search-root", "/path/a", "/path/b", "/path/c"]
        )
        assert args.search_root == ["/path/a", "/path/b", "/path/c"]

    def test_parser_search_root_single(self):
        from remem.__main__ import _build_parser

        parser = _build_parser()
        args = parser.parse_args(["serve", "--search-root", "/path/a"])
        assert args.search_root == ["/path/a"]

    def test_run_serve_sets_transport_vars(self):
        """_run_serve should set server module-level transport variables."""
        from unittest.mock import patch, MagicMock
        import argparse

        args = argparse.Namespace(
            search_root=["/tmp/test"],
            embedding_model=None,
            transport="sse",
            host="0.0.0.0",
            port=8080,
        )

        with patch("remem.server.mcp") as mock_mcp:
            mock_mcp.run = MagicMock()
            from remem.__main__ import _run_serve
            import remem.server as srv

            old_search_root = getattr(srv, "_cli_search_root", None)
            old_transport = srv._cli_transport
            old_host = srv._cli_host
            old_port = srv._cli_port
            old_roots = srv._cli_additional_roots
            try:
                _run_serve(args)
                assert srv._cli_transport == "sse"
                assert srv._cli_host == "0.0.0.0"
                assert srv._cli_port == 8080
                mock_mcp.run.assert_called_once_with(
                    transport="sse", host="0.0.0.0", port=8080
                )
            finally:
                srv._cli_search_root = old_search_root
                srv._cli_transport = old_transport
                srv._cli_host = old_host
                srv._cli_port = old_port
                srv._cli_additional_roots = old_roots

    def test_run_serve_stdio_no_host_port(self):
        """When transport is stdio, host/port should NOT be passed to mcp.run."""
        from unittest.mock import patch, MagicMock
        import argparse

        args = argparse.Namespace(
            search_root=None,
            embedding_model=None,
            transport="stdio",
            host="127.0.0.1",
            port=3927,
        )

        with patch("remem.server.mcp") as mock_mcp:
            mock_mcp.run = MagicMock()
            from remem.__main__ import _run_serve
            import remem.server as srv

            old_transport = srv._cli_transport
            old_host = srv._cli_host
            old_port = srv._cli_port
            try:
                _run_serve(args)
                mock_mcp.run.assert_called_once_with(transport="stdio")
            finally:
                srv._cli_transport = old_transport
                srv._cli_host = old_host
                srv._cli_port = old_port

    def test_run_serve_multiple_roots_sets_additional(self):
        """Multiple search roots: first goes to _cli_search_root, rest to _cli_additional_roots."""
        from unittest.mock import patch, MagicMock
        import argparse

        args = argparse.Namespace(
            search_root=["/path/a", "/path/b", "/path/c"],
            embedding_model=None,
            transport="stdio",
            host="127.0.0.1",
            port=3927,
        )

        with patch("remem.server.mcp") as mock_mcp:
            mock_mcp.run = MagicMock()
            from remem.__main__ import _run_serve
            import remem.server as srv

            old_root = getattr(srv, "_cli_search_root", None)
            old_additional = srv._cli_additional_roots
            old_transport = srv._cli_transport
            old_host = srv._cli_host
            old_port = srv._cli_port
            try:
                _run_serve(args)
                assert srv._cli_search_root == "/path/a"
                assert srv._cli_additional_roots == ["/path/b", "/path/c"]
            finally:
                srv._cli_search_root = old_root
                srv._cli_additional_roots = old_additional
                srv._cli_transport = old_transport
                srv._cli_host = old_host
                srv._cli_port = old_port


class TestBackwardCompat:
    """Test backward compatibility: no sub-command defaults to serve."""

    def test_no_subcommand_shows_help_or_runs(self):
        # With no sub-command and no MCP host, it should either show help
        # or fail gracefully (not crash with argparse error)
        result = _run_cli()
        # Should not be argparse error (exit code 2)
        assert result.returncode != 2
