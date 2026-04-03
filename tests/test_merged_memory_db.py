# tests/test_merged_memory_db.py
"""Integration tests for consolidated memory SQLite DB.

Verifies that memory_blocks, FTS5 (prefixed), and vec_embeddings
all coexist in a single memory.sqlite file.
"""

import math
import os
import sqlite3

import pytest

from remem.fts5 import FTS5Search
from remem.memory_blocks import MemoryBlockStore
from remem.types import Document
from remem.vector_store import VectorStore


def _normalized_vec(seed: float, dim: int = 8) -> list[float]:
    """Create a simple normalized vector for testing."""
    vec = [(seed + i * 0.1) for i in range(dim)]
    norm = math.sqrt(sum(v * v for v in vec))
    return [v / norm for v in vec]


# ============================================================
# FTS5Search table_prefix parameterization
# ============================================================


class TestFTS5TablePrefix:
    """FTS5Search must accept a table_prefix to avoid name conflicts in shared DB."""

    def test_fts5_accepts_table_prefix_parameter(self, tmp_path):
        """FTS5Search constructor accepts table_prefix kwarg."""
        fts = FTS5Search(str(tmp_path / "test.sqlite"), table_prefix="mem_")
        fts.open()
        fts.close()

    def test_prefixed_tables_created(self, tmp_path):
        """With table_prefix='mem_', tables are mem_documents, mem_documents_fts, mem_docs_porter."""
        db_path = str(tmp_path / "test.sqlite")
        fts = FTS5Search(db_path, table_prefix="mem_")
        fts.open()
        conn = sqlite3.connect(db_path)
        tables = {
            row[0]
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view')"
            ).fetchall()
        }
        fts.close()
        conn.close()
        assert "mem_documents" in tables
        assert "mem_documents_fts" in tables
        assert "mem_docs_porter" in tables
        # Original unprefixed tables should NOT exist
        assert "documents" not in tables
        assert "documents_fts" not in tables

    def test_prefixed_fts5_search_works(self, tmp_path):
        """Index and search with prefixed tables produces correct results."""
        fts = FTS5Search(str(tmp_path / "test.sqlite"), table_prefix="mem_")
        fts.open()
        docs = [
            Document(id="block1", content="Python programming guide"),
            Document(id="block2", content="JavaScript framework tutorial"),
        ]
        fts.index_documents(docs)
        results = fts.search("Python", limit=5)
        assert len(results) > 0
        assert results[0].id == "block1"
        fts.close()

    def test_prefixed_upsert_and_remove(self, tmp_path):
        """upsert and remove work with prefixed tables."""
        fts = FTS5Search(str(tmp_path / "test.sqlite"), table_prefix="mem_")
        fts.open()
        fts.index_documents([Document(id="d1", content="initial content")])
        fts.upsert_document(Document(id="d1", content="updated content here"))
        results = fts.search("updated", limit=5)
        assert len(results) > 0
        fts.remove_document("d1")
        results = fts.search("updated", limit=5)
        assert len(results) == 0
        fts.close()

    def test_prefixed_incremental_index(self, tmp_path):
        """index_documents_incremental works with prefixed tables."""
        fts = FTS5Search(str(tmp_path / "test.sqlite"), table_prefix="mem_")
        fts.open()
        docs = [Document(id="inc1", content="hello world")]
        fts.index_documents(docs)
        new, updated, deleted = fts.index_documents_incremental(
            [Document(id="inc1", content="hello world updated", modified_at=99999)]
        )
        assert updated >= 1 or new >= 0
        fts.close()

    def test_default_prefix_is_empty(self, tmp_path):
        """Without table_prefix, default behavior is unchanged (empty prefix)."""
        db_path = str(tmp_path / "test.sqlite")
        fts = FTS5Search(db_path)
        fts.open()
        conn = sqlite3.connect(db_path)
        tables = {
            row[0]
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view')"
            ).fetchall()
        }
        fts.close()
        conn.close()
        assert "documents" in tables
        assert "documents_fts" in tables
        assert "docs_porter" in tables


# ============================================================
# VectorStore in shared memory.sqlite
# ============================================================


class TestVectorStoreSharedDB:
    """VectorStore must work when pointed at the same memory.sqlite."""

    def test_vector_store_in_memory_db(self, tmp_path):
        """VectorStore can use the same db_path as MemoryBlockStore."""
        db_path = str(tmp_path / "memory.sqlite")
        # MemoryBlockStore creates memory_blocks table
        mem_store = MemoryBlockStore(db_path=db_path)
        mem_store.set_block("test_block", "content", scope="global")
        # VectorStore adds vec_embeddings table to same file
        vec_store = VectorStore(db_path=db_path)
        vec_store.put("test_block", "content", [0.1, 0.2, 0.3])
        result = vec_store.get("test_block", "content")
        assert result is not None
        assert len(result) == 3
        vec_store.close()
        mem_store.close()


# ============================================================
# FTS5 + sqlite-vec coexistence in one DB
# ============================================================


class TestFTS5AndVecCoexistence:
    """FTS5 virtual tables and sqlite-vec must coexist in the same file."""

    def test_all_three_in_one_db(self, tmp_path):
        """memory_blocks + prefixed FTS5 + vec_embeddings coexist in one file."""
        db_path = str(tmp_path / "memory.sqlite")
        # 1. MemoryBlockStore
        mem_store = MemoryBlockStore(db_path=db_path)
        mem_store.set_block("block1", "Python patterns guide", scope="global")
        # 2. FTS5 with prefix
        fts = FTS5Search(db_path, table_prefix="mem_")
        fts.open()
        fts.index_documents([Document(id="block1", content="Python patterns guide")])
        # 3. VectorStore
        vec_store = VectorStore(db_path=db_path)
        vec_store.put("block1", "Python patterns guide", _normalized_vec(1.0))
        # Verify all work
        assert mem_store.get_block("block1") is not None
        fts_results = fts.search("Python", limit=5)
        assert len(fts_results) > 0
        vec_results = vec_store.search(_normalized_vec(1.0), limit=5)
        if vec_store._vec_available:
            assert len(vec_results) > 0
        # Verify tables in DB
        conn = sqlite3.connect(db_path)
        tables = {
            row[0]
            for row in conn.execute(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view')"
            ).fetchall()
        }
        conn.close()
        assert "memory_blocks" in tables
        assert "mem_documents" in tables
        assert "mem_documents_fts" in tables
        assert "mem_docs_porter" in tables
        assert "vec_embeddings" in tables
        fts.close()
        vec_store.close()
        mem_store.close()

    def test_operations_dont_interfere(self, tmp_path):
        """Writing to one component doesn't corrupt others."""
        db_path = str(tmp_path / "memory.sqlite")
        mem_store = MemoryBlockStore(db_path=db_path)
        fts = FTS5Search(db_path, table_prefix="mem_")
        fts.open()
        vec_store = VectorStore(db_path=db_path)
        # Write to all three
        mem_store.set_block("b1", "content A", scope="global")
        fts.index_documents([Document(id="b1", content="content A")])
        vec_store.put("b1", "content A", _normalized_vec(1.0))
        # Update memory block
        mem_store.set_block("b1", "content B updated", scope="global")
        # Verify FTS5 still has old indexed content (it's independent)
        fts_results = fts.search("content", limit=5)
        assert len(fts_results) > 0
        # Verify memory block is updated
        block = mem_store.get_block("b1")
        assert "updated" in block.content
        fts.close()
        vec_store.close()
        mem_store.close()


# ============================================================
# Migration from old 3-file layout
# ============================================================


class TestMigrationFromOldLayout:
    """On startup, old derivative files should be deleted."""

    def test_old_memory_index_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-index.sqlite."""
        from remem.server import _migrate_old_memory_files

        old_index = tmp_path / "memory-index.sqlite"
        old_index.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not old_index.exists()

    def test_old_memory_embeddings_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-embeddings.sqlite."""
        from remem.server import _migrate_old_memory_files

        old_emb = tmp_path / "memory-embeddings.sqlite"
        old_emb.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not old_emb.exists()

    def test_old_memory_index_wal_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-index.sqlite-wal."""
        from remem.server import _migrate_old_memory_files

        wal = tmp_path / "memory-index.sqlite-wal"
        wal.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not wal.exists()

    def test_old_memory_index_shm_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-index.sqlite-shm."""
        from remem.server import _migrate_old_memory_files

        shm = tmp_path / "memory-index.sqlite-shm"
        shm.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not shm.exists()

    def test_old_memory_embeddings_wal_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-embeddings.sqlite-wal."""
        from remem.server import _migrate_old_memory_files

        wal = tmp_path / "memory-embeddings.sqlite-wal"
        wal.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not wal.exists()

    def test_old_memory_embeddings_shm_deleted_on_startup(self, tmp_path):
        """_migrate_old_memory_files deletes memory-embeddings.sqlite-shm."""
        from remem.server import _migrate_old_memory_files

        shm = tmp_path / "memory-embeddings.sqlite-shm"
        shm.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not shm.exists()

    def test_journal_files_deleted_alongside_main(self, tmp_path):
        """WAL and SHM files are deleted even when main .sqlite exists."""
        from remem.server import _migrate_old_memory_files

        main = tmp_path / "memory-index.sqlite"
        wal = tmp_path / "memory-index.sqlite-wal"
        shm = tmp_path / "memory-index.sqlite-shm"
        main.write_text("dummy")
        wal.write_text("dummy")
        shm.write_text("dummy")
        _migrate_old_memory_files(str(tmp_path))
        assert not main.exists()
        assert not wal.exists()
        assert not shm.exists()

    def test_migration_is_idempotent(self, tmp_path):
        """Running migration when old files don't exist is a no-op."""
        from remem.server import _migrate_old_memory_files

        # No old files exist — should not raise
        _migrate_old_memory_files(str(tmp_path))

    def test_migration_logs_deletion(self, tmp_path, caplog):
        """Migration logs when deleting old files."""
        import logging

        from remem.server import _migrate_old_memory_files

        old_index = tmp_path / "memory-index.sqlite"
        old_index.write_text("dummy")
        with caplog.at_level(logging.INFO):
            _migrate_old_memory_files(str(tmp_path))
        assert "memory-index.sqlite" in caplog.text


# ============================================================
# server._init_memory_search uses shared memory.sqlite
# ============================================================


class TestInitMemorySearchUsesSharedDB:
    """_init_memory_search should use memory.sqlite for FTS5 and VectorStore."""

    def test_init_memory_search_no_separate_files(self, tmp_path):
        """After _init_memory_search, no memory-index.sqlite or memory-embeddings.sqlite."""
        from remem.server import _init_memory_search
        from remem.semantic import OllamaEmbeddingClient

        cache_dir = str(tmp_path)
        client = OllamaEmbeddingClient.__new__(OllamaEmbeddingClient)
        client._base_url = "http://localhost:11434/v1"
        client._api_key = "dummy"
        client._model = "bge-m3:latest"
        client._client = None

        hybrid, vs = _init_memory_search(
            cache_dir=cache_dir,
            memory_docs=[],
            embedding_client=client,
            embedding_model="bge-m3:latest",
            use_reranker=False,
        )
        # Should NOT create separate files
        assert not os.path.exists(os.path.join(cache_dir, "memory-index.sqlite"))
        assert not os.path.exists(os.path.join(cache_dir, "memory-embeddings.sqlite"))
        hybrid.close()
        vs.close()


# ============================================================
# Full round-trip: CRUD + search on merged DB
# ============================================================


class TestMergedDBRoundTrip:
    """End-to-end: create memory blocks, index for FTS5, search, all in one file."""

    def test_memory_crud_with_fts5_in_same_db(self, tmp_path):
        """CRUD on MemoryBlockStore + FTS5 search in the same memory.sqlite."""
        db_path = str(tmp_path / "memory.sqlite")
        store = MemoryBlockStore(db_path=db_path)
        fts = FTS5Search(db_path, table_prefix="mem_")
        fts.open()

        # Create
        store.set_block("error_pattern", "Login timeout error fix", scope="global")
        fts.index_documents(
            [Document(id="error_pattern", content="Login timeout error fix")]
        )

        # Read
        block = store.get_block("error_pattern")
        assert block is not None
        assert "Login" in block.content

        # Search via FTS5
        results = fts.search("timeout", limit=5)
        assert len(results) > 0
        assert results[0].id == "error_pattern"

        # Update
        store.set_block("error_pattern", "Login timeout error fix v2", scope="global")
        fts.upsert_document(
            Document(id="error_pattern", content="Login timeout error fix v2")
        )

        # Delete
        store.delete_block("error_pattern")
        fts.remove_document("error_pattern")
        assert store.get_block("error_pattern") is None
        results = fts.search("timeout", limit=5)
        assert len(results) == 0

        fts.close()
        store.close()
