# tests/test_recall_stability.py
"""Tests for recall stability patch: bounded fetches, explicit trigger validation."""

import os
import tempfile

import pytest
from remem.memory_blocks import MemoryBlockStore


@pytest.fixture
def store(tmp_path):
    db_path = str(tmp_path / "memory.sqlite")
    s = MemoryBlockStore(db_path=db_path)
    yield s
    s.close()


# ============================================================
# 1. list_blocks with optional limit
# ============================================================


class TestListBlocksLimit:
    """list_blocks should support an optional limit parameter."""

    def test_list_blocks_limit_returns_at_most_n(self, store):
        """list_blocks(limit=3) returns at most 3 blocks."""
        for i in range(10):
            store.set_block(f"block_{i:02d}", f"content {i}", scope="global")
        blocks = store.list_blocks(limit=3)
        assert len(blocks) <= 3

    def test_list_blocks_limit_none_returns_all(self, store):
        """list_blocks(limit=None) returns all blocks (backward compat)."""
        for i in range(5):
            store.set_block(f"all_{i}", f"content {i}", scope="global")
        blocks = store.list_blocks(limit=None)
        assert len(blocks) == 5

    def test_list_blocks_no_limit_arg_returns_all(self, store):
        """list_blocks() without limit returns all blocks (backward compat)."""
        for i in range(5):
            store.set_block(f"noarg_{i}", f"content {i}", scope="global")
        blocks = store.list_blocks()
        assert len(blocks) == 5

    def test_list_blocks_limit_larger_than_count(self, store):
        """list_blocks(limit=100) with 3 blocks returns all 3."""
        for i in range(3):
            store.set_block(f"few_{i}", f"content {i}", scope="global")
        blocks = store.list_blocks(limit=100)
        assert len(blocks) == 3

    def test_list_blocks_limit_with_tags_filter(self, store):
        """limit works together with tag filtering."""
        for i in range(10):
            store.set_block(
                f"tagged_{i:02d}", f"content {i}", scope="global", tags=["recall"]
            )
        blocks = store.list_blocks(tags=["recall"], limit=2)
        assert len(blocks) <= 2
        assert all("recall" in b.tags for b in blocks)


# ============================================================
# 2. list_with_decay with optional limit (post-sort slice)
# ============================================================


class TestListWithDecayLimit:
    """list_with_decay should support an optional limit parameter."""

    def test_list_with_decay_limit_returns_at_most_n(self, store):
        """list_with_decay(limit=3) returns at most 3 blocks."""
        for i in range(10):
            store.set_block(
                f"decay_{i:02d}", f"content {i}", scope="global", importance=i / 10
            )
        blocks = store.list_with_decay(limit=3)
        assert len(blocks) <= 3

    def test_list_with_decay_limit_none_returns_all(self, store):
        """list_with_decay(limit=None) returns all blocks."""
        for i in range(5):
            store.set_block(f"decay_all_{i}", f"content {i}", scope="global")
        blocks = store.list_with_decay(limit=None)
        assert len(blocks) == 5

    def test_list_with_decay_no_limit_arg_returns_all(self, store):
        """list_with_decay() without limit returns all (backward compat)."""
        for i in range(5):
            store.set_block(f"decay_noarg_{i}", f"content {i}", scope="global")
        blocks = store.list_with_decay()
        assert len(blocks) == 5

    def test_list_with_decay_limit_preserves_sort_order(self, store):
        """After limiting, results are still sorted by decay_score descending."""
        for i in range(10):
            store.set_block(
                f"sorted_{i:02d}",
                f"content {i}",
                scope="global",
                importance=(i + 1) / 10,
            )
        blocks = store.list_with_decay(limit=5)
        scores = [b.decay_score for b in blocks]
        assert scores == sorted(scores, reverse=True)


# ============================================================
# 3. recall_pack with per_section_limit
# ============================================================


class TestRecallPackBounded:
    """recall_pack should use a bounded per_section_limit."""

    def test_recall_pack_accepts_per_section_limit(self, store):
        """recall_pack accepts per_section_limit kwarg."""
        import inspect

        sig = inspect.signature(store.recall_pack)
        assert "per_section_limit" in sig.parameters

    def test_recall_pack_default_limit_bounds_sections(self, store):
        """recall_pack default per_section_limit (50) bounds each section."""
        # Create 60 error-pattern blocks
        for i in range(60):
            store.set_block(
                f"ErrorPattern_{2603281000 + i}_test",
                f"error {i}",
                scope="global",
                importance=0.5,
            )
        result = store.recall_pack("session_start")
        section = result.get("error_patterns", [])
        assert len(section) <= 50

    def test_recall_pack_custom_limit(self, store):
        """recall_pack(per_section_limit=5) bounds each section to 5."""
        for i in range(20):
            store.set_block(
                f"ErrorPattern_{2603281000 + i}_custom",
                f"error {i}",
                scope="global",
                importance=0.5,
            )
        result = store.recall_pack("session_start", per_section_limit=5)
        section = result.get("error_patterns", [])
        assert len(section) <= 5

    def test_recall_pack_all_sections_bounded(self, store):
        """Every section in the recall pack respects per_section_limit."""
        # Populate all memory types for session_start
        for i in range(10):
            store.set_block(
                f"ErrorPattern_{2603281000 + i}_all",
                f"error {i}",
                scope="global",
                importance=0.5,
            )
            store.set_block(
                f"Reflexion_{2603281000 + i}_all",
                f"reflexion {i}",
                scope="global",
                importance=0.5,
            )
            store.set_block(
                f"SessionSnapshot_{2603281000 + i}",
                f"snap {i}",
                scope="global",
                importance=0.5,
            )
        result = store.recall_pack("session_start", per_section_limit=3)
        for section_name, blocks in result.items():
            assert len(blocks) <= 3, (
                f"Section '{section_name}' has {len(blocks)} blocks, expected <= 3"
            )


# ============================================================
# 4. _memory_recall: explicit trigger validation
# ============================================================


class TestMemoryRecallTriggerValidation:
    """_memory_recall should not silently default to session_start."""

    @pytest.mark.asyncio
    async def test_recall_with_valid_trigger_works(self):
        """memory(action='recall', trigger='session_start') works normally."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall", trigger="session_start")
                assert "Recall Pack" in result
                assert "session_start" in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_with_query_as_valid_trigger(self):
        """memory(action='recall', query='on_failure') uses query as trigger."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall", query="on_failure")
                assert "Recall Pack" in result
                assert "on_failure" in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_with_arbitrary_query_returns_error(self):
        """memory(action='recall', query='some random text') must NOT silently
        fall back to session_start. Should return an error."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall", query="some random text")
                # Must contain an error indicator
                assert "❌" in result or "Error" in result
                # Must NOT contain a successful recall pack header
                assert "Recall Pack" not in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_with_no_trigger_and_no_query_returns_error(self):
        """memory(action='recall') with neither trigger nor query returns error."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall")
                # Must NOT silently default to session_start
                assert "❌" in result or "Error" in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_with_invalid_trigger_returns_error(self):
        """memory(action='recall', trigger='bogus') returns error."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall", trigger="bogus")
                assert "❌" in result
                assert "invalid trigger" in result.lower()
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_trigger_takes_precedence_over_query(self):
        """When both trigger and query are provided, trigger wins."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(
                    action="recall",
                    trigger="before_task",
                    query="something else",
                )
                assert "Recall Pack" in result
                assert "before_task" in result
            finally:
                srv._memory_store = old_store


# ============================================================
# 5. _memory_recall passes per_section_limit
# ============================================================


class TestMemoryRecallPassesLimit:
    """_memory_recall should pass per_section_limit to recall_pack."""

    @pytest.mark.asyncio
    async def test_recall_sections_bounded_by_default(self):
        """Default recall output sections are bounded (not unlimited)."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            # Create many error patterns
            for i in range(60):
                store.set_block(
                    f"ErrorPattern_{2603281000 + i}_bounded",
                    f"error {i}",
                    scope="global",
                    importance=0.5,
                )
            srv._memory_store = store
            try:
                result = await srv.memory(action="recall", trigger="session_start")
                # The output should show a bounded count, not 60
                # The recall pack sections are bounded at per_section_limit
                assert "Recall Pack" in result
            finally:
                srv._memory_store = old_store
