"""Tests for cache directory migration from opencode-mcp-memory → opencode-remem.

Helper-level and startup-sequence tests. Lifespan entrypoint tests live in
test_cache_migration_lifespan.py.
"""

import os
import sqlite3
from pathlib import Path


class TestMigrateCacheDir:
    """TDD tests for _migrate_cache_dir() function."""

    def test_old_exists_new_does_not_moves_old_to_new(self, tmp_path):
        """Old dir exists, new dir does not → old dir renamed to new path."""
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"

        old_dir.mkdir()
        (old_dir / "memory.sqlite").write_text("fake-data")
        (old_dir / "index.sqlite").write_text("fake-index")

        from remem.server import _migrate_cache_dir

        _migrate_cache_dir(str(old_dir), str(new_dir))

        assert not old_dir.exists(), "Old directory should be removed"
        assert new_dir.exists(), "New directory should exist"
        assert (new_dir / "memory.sqlite").read_text() == "fake-data"
        assert (new_dir / "index.sqlite").read_text() == "fake-index"

    def test_both_exist_no_op(self, tmp_path):
        """Both dirs exist → no-op (use new, warn about old)."""
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"

        old_dir.mkdir()
        (old_dir / "memory.sqlite").write_text("old-data")
        new_dir.mkdir()
        (new_dir / "memory.sqlite").write_text("new-data")

        from remem.server import _migrate_cache_dir

        _migrate_cache_dir(str(old_dir), str(new_dir))

        # Both directories should still exist
        assert old_dir.exists(), "Old directory should remain (not deleted)"
        assert new_dir.exists(), "New directory should still exist"
        # New dir data should be untouched
        assert (new_dir / "memory.sqlite").read_text() == "new-data"

    def test_neither_exists_no_error(self, tmp_path):
        """Neither dir exists → no error, no directories created."""
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"

        from remem.server import _migrate_cache_dir

        _migrate_cache_dir(str(old_dir), str(new_dir))

        # Neither directory should be created by migration itself
        assert not old_dir.exists()
        assert not new_dir.exists()

    def test_only_new_exists_no_op(self, tmp_path):
        """Only new dir exists → no-op (already migrated or fresh install)."""
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"

        new_dir.mkdir()
        (new_dir / "memory.sqlite").write_text("existing-data")

        from remem.server import _migrate_cache_dir

        _migrate_cache_dir(str(old_dir), str(new_dir))

        assert not old_dir.exists()
        assert new_dir.exists()
        assert (new_dir / "memory.sqlite").read_text() == "existing-data"


class TestLoadConfigDoesNotCreateCacheDir:
    """_load_config() must not create the cache directory — migration must run first."""

    def test_load_config_does_not_create_cache_directory(self, tmp_path, monkeypatch):
        """_load_config() should return the db_path without creating its parent dir."""
        cache_dir = tmp_path / "opencode-remem"
        db_path = str(cache_dir / "index.sqlite")
        monkeypatch.setenv("SEARCH_DB", db_path)

        from remem.server import _load_config

        _load_config()

        assert not cache_dir.exists(), (
            "_load_config() must not create the cache dir; migration needs to run first"
        )


class TestStartupSequenceMigration:
    """Tests that the startup sequence (config → migrate → makedirs) works correctly."""

    def test_migration_fires_before_dir_creation_in_startup_order(
        self, tmp_path, monkeypatch
    ):
        """Simulate the lifespan startup order: config → migrate → makedirs.

        When old cache dir exists and new does not, the full sequence must
        result in the old data being available at the new path.
        """
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"
        old_dir.mkdir()
        (old_dir / "memory.sqlite").write_text("precious-user-data")
        (old_dir / "index.sqlite").write_text("index-data")

        db_path = str(new_dir / "index.sqlite")
        monkeypatch.setenv("SEARCH_DB", db_path)

        from remem.server import _load_config, _migrate_cache_dir

        # Step 1: load config (must NOT create dirs)
        _load_config()

        # Step 2: migrate (old → new)
        _migrate_cache_dir(str(old_dir), str(new_dir))

        # Step 3: create dir (idempotent after migration)
        os.makedirs(str(new_dir), exist_ok=True)

        # Verify: old data is now at new path
        assert not old_dir.exists(), "Old dir should be gone after migration"
        assert new_dir.exists(), "New dir should exist"
        assert (new_dir / "memory.sqlite").read_text() == "precious-user-data"
        assert (new_dir / "index.sqlite").read_text() == "index-data"

    def test_startup_sequence_fresh_install_no_old_dir(self, tmp_path, monkeypatch):
        """Fresh install: no old dir → config + migrate (no-op) + makedirs creates new."""
        new_dir = tmp_path / "opencode-remem"
        old_dir = tmp_path / "opencode-mcp-memory"
        db_path = str(new_dir / "index.sqlite")
        monkeypatch.setenv("SEARCH_DB", db_path)

        from remem.server import _load_config, _migrate_cache_dir

        _load_config()
        _migrate_cache_dir(str(old_dir), str(new_dir))
        os.makedirs(str(new_dir), exist_ok=True)

        assert not old_dir.exists()
        assert new_dir.exists()


class TestStartupIntegrationWithMemoryBlockStore:
    """Integration tests: full config → migrate → makedirs → MemoryBlockStore sequence.

    These exercise the real default write path, not just isolated helpers.
    """

    def test_old_cache_with_existing_db_migrates_and_data_accessible(
        self, tmp_path, monkeypatch
    ):
        """Old cache dir has a real memory.sqlite → migrate → MemoryBlockStore opens it
        and existing data is accessible."""
        import sqlite3

        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"
        old_dir.mkdir()

        # Seed a real memory.sqlite at the old path
        old_db_path = old_dir / "memory.sqlite"
        conn = sqlite3.connect(str(old_db_path))
        conn.execute(
            "CREATE TABLE memory_blocks ("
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
            ("ExistingSeed", "valuable-data", "[]"),
        )
        conn.commit()
        conn.close()

        monkeypatch.setenv("SEARCH_DB", str(new_dir / "index.sqlite"))

        from remem.memory_blocks import MemoryBlockStore
        from remem.server import _load_config, _migrate_cache_dir

        # Replicate lifespan startup order
        _load_config()
        _migrate_cache_dir(str(old_dir), str(new_dir))
        os.makedirs(str(new_dir), exist_ok=True)

        store = MemoryBlockStore(db_path=str(new_dir / "memory.sqlite"))
        block = store.get_block("ExistingSeed")
        assert block is not None, "Seed data must survive migration"
        assert block.content == "valuable-data"

        # Write new data post-migration
        store.set_block(
            label="PostMigrationBlock",
            content="new-data-after-rename",
            tags=["test"],
            importance=0.6,
        )
        new_block = store.get_block("PostMigrationBlock")
        assert new_block is not None
        assert new_block.content == "new-data-after-rename"

        store.close()

    def test_fresh_install_creates_new_db_and_writes(self, tmp_path, monkeypatch):
        """Fresh install: no old dir → MemoryBlockStore creates new DB and writes work."""
        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"
        monkeypatch.setenv("SEARCH_DB", str(new_dir / "index.sqlite"))

        from remem.memory_blocks import MemoryBlockStore
        from remem.server import _load_config, _migrate_cache_dir

        _load_config()
        _migrate_cache_dir(str(old_dir), str(new_dir))
        os.makedirs(str(new_dir), exist_ok=True)

        store = MemoryBlockStore(db_path=str(new_dir / "memory.sqlite"))
        store.set_block(
            label="FreshInstallBlock",
            content="first-write",
            tags=["test"],
            importance=0.5,
        )
        block = store.get_block("FreshInstallBlock")
        assert block is not None
        assert block.content == "first-write"

        store.close()

    def test_both_dirs_exist_uses_new_preserves_old(self, tmp_path, monkeypatch):
        """Both cache dirs exist → use new; verify old dir untouched."""
        import sqlite3

        old_dir = tmp_path / "opencode-mcp-memory"
        new_dir = tmp_path / "opencode-remem"
        old_dir.mkdir()
        new_dir.mkdir()

        # Seed DBs at both paths
        for dirp, label in [(old_dir, "OldData"), (new_dir, "NewData")]:
            conn = sqlite3.connect(str(dirp / "memory.sqlite"))
            conn.execute(
                "CREATE TABLE memory_blocks ("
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
                (label, f"{label}-content", "[]"),
            )
            conn.commit()
            conn.close()

        monkeypatch.setenv("SEARCH_DB", str(new_dir / "index.sqlite"))

        from remem.memory_blocks import MemoryBlockStore
        from remem.server import _load_config, _migrate_cache_dir

        _load_config()
        _migrate_cache_dir(str(old_dir), str(new_dir))
        os.makedirs(str(new_dir), exist_ok=True)

        # Server opens the new dir
        store = MemoryBlockStore(db_path=str(new_dir / "memory.sqlite"))
        new_block = store.get_block("NewData")
        assert new_block is not None, "New dir data must be accessible"
        assert new_block.content == "NewData-content"

        # Old dir should still exist (user resolves manually)
        assert old_dir.exists()

        store.close()
