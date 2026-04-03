"""Tests for cache migration via the actual lifespan() async entrypoint.

Heavy dependencies (file scanning, embedding, vector stores, watchers,
maintenance scheduler) are mocked — only the cache migration +
MemoryBlockStore initialization path runs for real.

Split from test_cache_migration.py to satisfy QA 300-line limit.
"""

import asyncio
import os
import sqlite3
from pathlib import Path
from unittest.mock import AsyncMock, MagicMock, patch

import pytest


def _seed_memory_db(db_path: Path, label: str, content: str) -> None:
    """Create a memory.sqlite with one seed row at the given path."""
    conn = sqlite3.connect(str(db_path))
    conn.execute(
        "CREATE TABLE IF NOT EXISTS memory_blocks ("
        "label TEXT PRIMARY KEY, content TEXT NOT NULL, "
        "description TEXT DEFAULT '', scope TEXT NOT NULL DEFAULT 'global', "
        "project TEXT, tags TEXT DEFAULT '[]', "
        '"limit" INTEGER DEFAULT 5000, '
        "read_only INTEGER DEFAULT 0, created_at TEXT, updated_at TEXT, "
        "importance REAL DEFAULT 0.5, frequency INTEGER DEFAULT 0, "
        "last_accessed TEXT, archived INTEGER DEFAULT 0, "
        "memory_type TEXT DEFAULT 'general', durability TEXT DEFAULT 'transient')"
    )
    conn.execute(
        "INSERT INTO memory_blocks (label, content, tags) VALUES (?, ?, ?)",
        (label, content, "[]"),
    )
    conn.commit()
    conn.close()


class TestLifespanEntrypointCacheMigration:
    """Tests that invoke the actual lifespan() async context manager."""

    def _run_lifespan(self, tmp_path, monkeypatch, *, setup_dirs, inside_ctx=None):
        """Helper: configure tmp dirs, mock heavy deps, run lifespan.

        Args:
            setup_dirs: callback(old_dir, new_dir) to arrange test directories
            inside_ctx: optional callback(srv_module) invoked while lifespan is active

        Returns:
            (old_dir, new_dir, ctx_result) where ctx_result is the return of inside_ctx.
        """
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"
        search_root = tmp_path / "workspace"
        search_root.mkdir()

        setup_dirs(old_dir, new_dir)

        monkeypatch.setenv("SEARCH_DB", str(new_dir / "index.sqlite"))
        monkeypatch.setenv("SEARCH_ROOT", str(search_root))

        import remem.server as srv

        # Save module-level globals to restore after test
        saved_state = srv._state
        saved_memory_store = srv._memory_store
        saved_memory_vs = srv._memory_vector_store
        saved_scheduler = srv._maintenance_scheduler
        saved_project = srv._project_name

        # Redirect expanduser so lifespan uses tmp dirs, not real home
        original_expanduser = os.path.expanduser

        def fake_expanduser(path):
            if path == "~/.cache/opencode-mcp-memory":
                return str(old_dir)
            if path == "~/.cache/opencode-remem":
                return str(new_dir)
            return original_expanduser(path)

        monkeypatch.setattr(os.path, "expanduser", fake_expanduser)

        # Mock heavy initialization (scanning, embedding, search engines, watchers)
        mock_hybrid = MagicMock()
        mock_hybrid.close = MagicMock()
        mock_vs = MagicMock()
        mock_vs.close = MagicMock()
        mock_ec = AsyncMock()
        mock_ec.aclose = AsyncMock()

        monkeypatch.setattr(srv, "_scan_and_index", AsyncMock(return_value=[]))
        monkeypatch.setattr(
            srv,
            "_init_document_search",
            MagicMock(return_value=(mock_hybrid, mock_vs)),
        )
        monkeypatch.setattr(srv, "_migrate_old_memory_files", MagicMock())
        monkeypatch.setattr(
            srv,
            "_init_memory_search",
            MagicMock(return_value=(mock_hybrid, mock_vs)),
        )
        monkeypatch.setattr(
            srv, "OllamaEmbeddingClient", MagicMock(return_value=mock_ec)
        )
        monkeypatch.setattr(srv, "_seed_default_blocks", MagicMock())
        monkeypatch.setattr(
            srv,
            "MaintenanceScheduler",
            MagicMock(
                return_value=MagicMock(
                    start=MagicMock(return_value=None), stop=AsyncMock()
                )
            ),
        )

        ctx_result = {}

        async def run():
            mock_server = MagicMock()
            async with srv.lifespan(mock_server):
                if inside_ctx:
                    ctx_result["value"] = inside_ctx(srv)

        try:
            asyncio.new_event_loop().run_until_complete(run())
        finally:
            # Restore module globals so other tests are not polluted
            srv._state = saved_state
            srv._memory_store = saved_memory_store
            srv._memory_vector_store = saved_memory_vs
            srv._maintenance_scheduler = saved_scheduler
            srv._project_name = saved_project

        return old_dir, new_dir, ctx_result.get("value")

    def test_lifespan_migrates_old_cache_and_opens_store(self, tmp_path, monkeypatch):
        """lifespan() migrates old cache → new and opens MemoryBlockStore there."""

        def setup_dirs(old_dir, new_dir):
            old_dir.mkdir(parents=True)
            _seed_memory_db(old_dir / "memory.sqlite", "LifespanSeed", "seed-data")

        def verify(srv):
            store = srv._memory_store
            assert store is not None, "MemoryBlockStore must be initialized"
            block = store.get_block("LifespanSeed")
            assert block is not None, "Seed data must survive migration via lifespan"
            assert block.content == "seed-data"
            return True

        old_dir, new_dir, ok = self._run_lifespan(
            tmp_path, monkeypatch, setup_dirs=setup_dirs, inside_ctx=verify
        )

        assert ok is True
        assert not old_dir.exists(), "Old dir should be gone after migration"
        assert new_dir.exists(), "New dir should exist after migration"

    def test_lifespan_fresh_install_creates_new_store(self, tmp_path, monkeypatch):
        """lifespan() on fresh install (no old dir) creates new MemoryBlockStore."""

        def setup_dirs(old_dir, new_dir):
            pass  # Neither dir exists

        def verify(srv):
            store = srv._memory_store
            assert store is not None
            store.set_block(
                label="FreshLifespan",
                content="operational",
                tags=["test"],
                importance=0.5,
            )
            block = store.get_block("FreshLifespan")
            assert block is not None
            assert block.content == "operational"
            return True

        old_dir, new_dir, ok = self._run_lifespan(
            tmp_path, monkeypatch, setup_dirs=setup_dirs, inside_ctx=verify
        )

        assert ok is True
        assert not old_dir.exists()
        assert new_dir.exists(), "New dir should be created"

    def test_lifespan_both_dirs_uses_new(self, tmp_path, monkeypatch):
        """lifespan() when both dirs exist: uses new dir, old untouched."""

        def setup_dirs(old_dir, new_dir):
            old_dir.mkdir(parents=True)
            new_dir.mkdir(parents=True)
            _seed_memory_db(old_dir / "memory.sqlite", "OldBlock", "old-content")
            _seed_memory_db(new_dir / "memory.sqlite", "NewBlock", "new-content")

        def verify(srv):
            store = srv._memory_store
            assert store is not None
            new_block = store.get_block("NewBlock")
            assert new_block is not None, "New dir data must be accessible"
            assert new_block.content == "new-content"
            return True

        old_dir, new_dir, ok = self._run_lifespan(
            tmp_path, monkeypatch, setup_dirs=setup_dirs, inside_ctx=verify
        )

        assert ok is True
        assert old_dir.exists(), "Old dir should still exist"
        assert new_dir.exists()

    def test_lifespan_rename_failure_falls_back_to_shutil_move(
        self, tmp_path, monkeypatch
    ):
        """lifespan() with os.rename raising OSError: falls back to shutil.move.

        Verifies the production entrypoint exercises the shutil.move fallback
        path and still completes migration successfully.
        """

        def setup_dirs(old_dir, new_dir):
            old_dir.mkdir(parents=True)
            _seed_memory_db(
                old_dir / "memory.sqlite", "FallbackSeed", "cross-device-data"
            )

        original_rename = os.rename

        def rename_that_fails(src, dst):
            # Only fail for the migration-specific rename
            if "opencode-mcp-memory" in str(src):
                raise OSError("Simulated cross-device link error")
            return original_rename(src, dst)

        monkeypatch.setattr(os, "rename", rename_that_fails)

        def verify(srv):
            store = srv._memory_store
            assert store is not None, "MemoryBlockStore must be initialized"
            block = store.get_block("FallbackSeed")
            assert block is not None, (
                "Seed data must survive migration via shutil.move fallback"
            )
            assert block.content == "cross-device-data"
            return True

        old_dir, new_dir, ok = self._run_lifespan(
            tmp_path, monkeypatch, setup_dirs=setup_dirs, inside_ctx=verify
        )

        assert ok is True
        assert not old_dir.exists(), "Old dir should be gone after shutil.move"
        assert new_dir.exists(), "New dir should exist after shutil.move fallback"
