# tests/test_vector_store.py
"""Tests for VectorStore — sqlite-vec based vector storage and search."""

import math
import pytest

from remem.vector_store import VectorStore


def _normalized_vec(seed: float, dim: int = 8) -> list[float]:
    """Create a simple normalized vector for testing."""
    vec = [(seed + i * 0.1) for i in range(dim)]
    norm = math.sqrt(sum(v * v for v in vec))
    return [v / norm for v in vec]


def test_put_and_get(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    emb = [0.1, 0.2, 0.3]
    store.put("doc1", "hello world", emb)
    result = store.get("doc1", "hello world")
    assert result is not None
    assert len(result) == 3
    assert abs(result[0] - 0.1) < 1e-5
    assert abs(result[1] - 0.2) < 1e-5
    assert abs(result[2] - 0.3) < 1e-5
    store.close()


def test_get_returns_none_for_missing(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    result = store.get("nonexistent", "content")
    assert result is None
    store.close()


def test_content_hash_invalidation(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    store.put("doc1", "original content", [0.1, 0.2])
    result = store.get("doc1", "changed content")
    assert result is None
    store.close()


def test_remove(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    store.put("doc1", "content", [0.1])
    store.remove("doc1")
    assert store.get("doc1", "content") is None
    store.close()


def test_persistence_across_instances(tmp_path):
    db = str(tmp_path / "test.sqlite")
    store1 = VectorStore(db_path=db)
    store1.put("doc1", "hello", [0.5, 0.6])
    store1.close()

    store2 = VectorStore(db_path=db)
    result = store2.get("doc1", "hello")
    assert result is not None
    assert abs(result[0] - 0.5) < 1e-5
    assert abs(result[1] - 0.6) < 1e-5
    store2.close()


def test_model_separation(tmp_path):
    db = str(tmp_path / "test.sqlite")
    store_a = VectorStore(db_path=db, model="model-a")
    store_b = VectorStore(db_path=db, model="model-b")
    store_a.put("doc1", "content", [0.1])
    store_b.put("doc1", "content", [0.9])

    result_a = store_a.get("doc1", "content")
    result_b = store_b.get("doc1", "content")
    assert result_a is not None
    assert result_b is not None
    assert abs(result_a[0] - 0.1) < 1e-5
    assert abs(result_b[0] - 0.9) < 1e-5
    store_a.close()
    store_b.close()


def test_upsert_replaces_existing(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    store.put("doc1", "v1", [0.1])
    store.put("doc1", "v2", [0.9])
    assert store.get("doc1", "v2") is not None
    assert store.get("doc1", "v1") is None  # hash changed
    store.close()


def test_search_returns_sorted_by_distance(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    dim = 8
    # vec_a is very similar to query_vec
    query_vec = _normalized_vec(1.0, dim)
    close_vec = _normalized_vec(1.01, dim)  # very close to query
    far_vec = _normalized_vec(5.0, dim)  # far from query

    store.put("close", "close content", close_vec)
    store.put("far", "far content", far_vec)

    results = store.search(query_vec, limit=5)
    assert len(results) == 2
    # Results sorted by ascending distance — closest first
    assert results[0][0] == "close"
    assert results[1][0] == "far"
    # Distance of close should be less than distance of far
    assert results[0][1] < results[1][1]
    store.close()


def test_search_limit(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    dim = 8
    for i in range(10):
        store.put(f"doc{i}", f"content {i}", _normalized_vec(float(i), dim))

    results = store.search(_normalized_vec(0.0, dim), limit=3)
    assert len(results) == 3
    store.close()


def test_has_method(tmp_path):
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    assert store.has("doc1") is False
    store.put("doc1", "content", [0.1, 0.2])
    assert store.has("doc1") is True
    store.remove("doc1")
    assert store.has("doc1") is False
    store.close()


# --- put_batch tests ---


def test_put_batch_stores_multiple(tmp_path):
    """put_batch stores all items, each retrievable and searchable."""
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    dim = 8
    items = [
        ("doc_a", "content a", _normalized_vec(1.0, dim)),
        ("doc_b", "content b", _normalized_vec(2.0, dim)),
        ("doc_c", "content c", _normalized_vec(3.0, dim)),
    ]
    store.put_batch(items)

    for doc_id, content, _ in items:
        assert store.get(doc_id, content) is not None, (
            f"{doc_id} not found after put_batch"
        )
    results = store.search(_normalized_vec(1.0, dim), limit=10)
    assert len(results) == 3
    store.close()


def test_put_batch_empty_list(tmp_path):
    """put_batch with empty list does nothing and doesn't error."""
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    store.put_batch([])
    store.close()


def test_put_batch_single_commit(tmp_path):
    """put_batch calls commit only once, not per item."""
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    dim = 8
    items = [
        ("d1", "c1", _normalized_vec(1.0, dim)),
        ("d2", "c2", _normalized_vec(2.0, dim)),
        ("d3", "c3", _normalized_vec(3.0, dim)),
    ]

    class _ConnSpy:
        """Thin proxy that counts commit() calls."""

        def __init__(self, real):
            object.__setattr__(self, "_real", real)
            object.__setattr__(self, "commit_count", 0)

        def commit(self):
            object.__setattr__(self, "commit_count", self.commit_count + 1)
            self._real.commit()

        def __getattr__(self, name):
            return getattr(self._real, name)

    spy = _ConnSpy(store._conn)
    store._conn = spy
    store.put_batch(items)
    assert spy.commit_count == 1
    store._conn = spy._real
    store.close()


# --- close idempotent test ---


def test_close_idempotent(tmp_path):
    """Calling close() twice must not raise, and _conn is None after."""
    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    store.put("doc1", "content", [0.1])
    store.close()
    assert store._conn is None
    store.close()  # second call must not raise


# --- Startup resilience tests ---


class TestVectorStoreStartupResilience:
    """VectorStore must survive sqlite_vec load failures at startup."""

    def test_survives_sqlite_vec_load_failure(self, tmp_path):
        """When sqlite_vec.load() raises, VectorStore enters degraded mode instead of crashing."""
        from unittest.mock import patch

        with patch(
            "remem.vector_store.sqlite_vec.load",
            side_effect=OSError("cannot load extension"),
        ):
            store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
            assert store._vec_available is False
            store.close()

    def test_degraded_mode_search_returns_empty(self, tmp_path):
        """In degraded mode (no vec), search returns empty results instead of crashing."""
        from unittest.mock import patch

        with patch(
            "remem.vector_store.sqlite_vec.load", side_effect=OSError("fail")
        ):
            store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
            results = store.search([0.1, 0.2, 0.3], limit=5)
            assert results == []
            store.close()

    def test_degraded_mode_put_is_noop(self, tmp_path):
        """In degraded mode, put() silently skips without crashing."""
        from unittest.mock import patch

        with patch(
            "remem.vector_store.sqlite_vec.load", side_effect=OSError("fail")
        ):
            store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
            # Should not raise
            store.put("doc1", "content", [0.1, 0.2])
            assert store.get("doc1", "content") is None
            store.close()

    def test_degraded_mode_has_returns_false(self, tmp_path):
        """In degraded mode, has() returns False."""
        from unittest.mock import patch

        with patch(
            "remem.vector_store.sqlite_vec.load", side_effect=OSError("fail")
        ):
            store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
            assert store.has("anything") is False
            store.close()

    def test_normal_mode_vec_available_true(self, tmp_path):
        """When sqlite_vec loads successfully, _vec_available is True."""
        store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
        assert store._vec_available is True
        store.close()

    def test_recovers_from_corrupt_db(self, tmp_path):
        """When DB file is corrupt, VectorStore recreates it instead of crashing."""
        db_path = str(tmp_path / "corrupt.sqlite")
        # Write garbage to simulate corruption
        with open(db_path, "wb") as f:
            f.write(b"THIS IS NOT A SQLITE FILE" * 100)
        # Should not raise — should delete corrupt file and recreate
        store = VectorStore(db_path=db_path)
        assert store._conn is not None
        store.close()

    def test_undeletable_corrupt_db_degrades_to_noop(self, tmp_path):
        """When corrupt DB can't be deleted AND recreate fails, VectorStore degrades to no-op."""
        from unittest.mock import patch

        db_path = str(tmp_path / "locked.sqlite")
        # Write garbage to simulate corruption
        with open(db_path, "wb") as f:
            f.write(b"THIS IS NOT A SQLITE FILE" * 100)

        # Prevent deletion so recovery fails
        with patch(
            "remem.vector_store.os.remove",
            side_effect=PermissionError("permission denied"),
        ):
            # Should NOT raise — should degrade to no-op mode
            store = VectorStore(db_path=db_path)
            assert store._vec_available is False
            # All operations should be safe no-ops
            assert store.search([0.1], limit=5) == []
            assert store.get("doc1", "content") is None
            store.put("doc1", "content", [0.1])  # no-op, no crash
            assert store.has("doc1") is False
            store.close()  # idempotent close
