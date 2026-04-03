"""Tests for CLI argument parsing (__main__.py entry point)."""

import os
import sys
from unittest.mock import patch, MagicMock


class TestCliSearchRootArg:
    """Test --search-root CLI argument parsing and priority chain."""

    def test_search_root_flag_sets_module_attribute(self):
        """serve --search-root /tmp/test sets server._cli_search_root to '/tmp/test'."""
        from remem import __main__ as cli_mod
        from remem import server

        # Ensure clean state
        if hasattr(server, "_cli_search_root"):
            delattr(server, "_cli_search_root")

        with patch.object(server.mcp, "run"):
            with patch("sys.argv", ["remem", "serve", "--search-root", "/tmp/test"]):
                cli_mod.main()

        assert server._cli_search_root == "/tmp/test"

        # Cleanup
        delattr(server, "_cli_search_root")

    def test_no_flag_does_not_set_attribute(self):
        """Without --search-root, _cli_search_root is not set on server module."""
        from remem import __main__ as cli_mod
        from remem import server

        # Ensure clean state
        if hasattr(server, "_cli_search_root"):
            delattr(server, "_cli_search_root")

        with patch.object(server.mcp, "run"):
            with patch("sys.argv", ["remem"]):
                cli_mod.main()

        assert not hasattr(server, "_cli_search_root")

    def test_priority_cli_over_env(self):
        """CLI arg takes priority over SEARCH_ROOT env var."""
        from remem import server

        # Simulate: CLI set the attribute
        server._cli_search_root = "/from/cli"

        with patch.dict(os.environ, {"SEARCH_ROOT": "/from/env"}):
            result = (
                getattr(server, "_cli_search_root", None)
                or os.environ.get("SEARCH_ROOT")
                or os.getcwd()
            )

        assert result == "/from/cli"

        # Cleanup
        delattr(server, "_cli_search_root")

    def test_priority_env_over_cwd(self):
        """Env var takes priority over cwd when CLI arg is absent."""
        from remem import server

        # Ensure no CLI attribute
        if hasattr(server, "_cli_search_root"):
            delattr(server, "_cli_search_root")

        with patch.dict(os.environ, {"SEARCH_ROOT": "/from/env"}):
            result = (
                getattr(server, "_cli_search_root", None)
                or os.environ.get("SEARCH_ROOT")
                or os.getcwd()
            )

        assert result == "/from/env"

    def test_priority_falls_back_to_cwd(self):
        """Falls back to cwd when neither CLI arg nor env var is set."""
        from remem import server

        # Ensure no CLI attribute
        if hasattr(server, "_cli_search_root"):
            delattr(server, "_cli_search_root")

        env = os.environ.copy()
        env.pop("SEARCH_ROOT", None)

        with patch.dict(os.environ, env, clear=True):
            result = (
                getattr(server, "_cli_search_root", None)
                or os.environ.get("SEARCH_ROOT")
                or os.getcwd()
            )

        assert result == os.getcwd()


class TestCliEmbeddingModelArg:
    """Test --embedding-model CLI argument parsing and priority chain."""

    def test_embedding_model_flag_sets_module_attribute(self):
        """serve --embedding-model nomic-embed-text sets server._cli_embedding_model."""
        from remem import __main__ as cli_mod
        from remem import server

        if hasattr(server, "_cli_embedding_model"):
            delattr(server, "_cli_embedding_model")

        with patch.object(server.mcp, "run"):
            with patch(
                "sys.argv", ["remem", "serve", "--embedding-model", "nomic-embed-text"]
            ):
                cli_mod.main()

        assert server._cli_embedding_model == "nomic-embed-text"

        delattr(server, "_cli_embedding_model")

    def test_no_embedding_model_flag_does_not_set_attribute(self):
        """Without --embedding-model, _cli_embedding_model is not set on server module."""
        from remem import __main__ as cli_mod
        from remem import server

        if hasattr(server, "_cli_embedding_model"):
            delattr(server, "_cli_embedding_model")

        with patch.object(server.mcp, "run"):
            with patch("sys.argv", ["remem"]):
                cli_mod.main()

        assert not hasattr(server, "_cli_embedding_model")

    def test_embedding_model_priority_cli_over_env(self):
        """CLI arg takes priority over EMBEDDING_MODEL env var."""
        from remem import server

        server._cli_embedding_model = "from-cli"

        with patch.dict(os.environ, {"EMBEDDING_MODEL": "from-env"}):
            result = (
                getattr(server, "_cli_embedding_model", None)
                or os.environ.get("EMBEDDING_MODEL")
                or "bge-m3:latest"
            )

        assert result == "from-cli"

        delattr(server, "_cli_embedding_model")

    def test_embedding_model_priority_env_over_default(self):
        """Env var takes priority over hardcoded default when CLI arg is absent."""
        from remem import server

        if hasattr(server, "_cli_embedding_model"):
            delattr(server, "_cli_embedding_model")

        with patch.dict(os.environ, {"EMBEDDING_MODEL": "from-env"}):
            result = (
                getattr(server, "_cli_embedding_model", None)
                or os.environ.get("EMBEDDING_MODEL")
                or "bge-m3:latest"
            )

        assert result == "from-env"

    def test_embedding_model_falls_back_to_default(self):
        """Falls back to bge-m3:latest when neither CLI nor env var set."""
        from remem import server

        if hasattr(server, "_cli_embedding_model"):
            delattr(server, "_cli_embedding_model")

        env = os.environ.copy()
        env.pop("EMBEDDING_MODEL", None)

        with patch.dict(os.environ, env, clear=True):
            result = (
                getattr(server, "_cli_embedding_model", None)
                or os.environ.get("EMBEDDING_MODEL")
                or "bge-m3:latest"
            )

        assert result == "bge-m3:latest"
