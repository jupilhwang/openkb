# tests/test_recall_compaction.py
"""RED-phase tests for recall compaction improvements (issue #3).

Tests cover four areas:
1. Decay-ordered recall (recall_pack should use decay scoring, not alphabetical)
2. Project isolation (no cross-project contamination in recall)
3. Compact recall pack (new compact_recall_pack() method)
4. Reduced per-section limits for compact output
"""

from datetime import datetime, timedelta, timezone

import pytest

from remem.memory_blocks import MemoryBlockStore


@pytest.fixture
def store(tmp_path):
    db_path = str(tmp_path / "memory.sqlite")
    s = MemoryBlockStore(db_path=db_path)
    yield s
    s.close()


def _set_created_at(store: MemoryBlockStore, label: str, dt: datetime) -> None:
    """Directly update created_at in SQLite to simulate block age."""
    store._conn.execute(
        "UPDATE memory_blocks SET created_at = ? WHERE label = ?",
        (dt.isoformat(), label),
    )
    store._conn.commit()


# ============================================================
# 1. Decay-ordered recall
# ============================================================


class TestRecallDecayOrdering:
    """recall_pack should return blocks ordered by decay score (highest first),
    not alphabetically by label."""

    def test_recall_pack_returns_highest_importance_first(self, store):
        """Blocks with higher importance should appear before lower ones."""
        # Create error-pattern blocks with varying importance
        store.set_block(
            "ErrorPattern_0001_low",
            "low importance error",
            scope="global",
            importance=0.1,
        )
        store.set_block(
            "ErrorPattern_0002_mid",
            "mid importance error",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_0003_high",
            "high importance error",
            scope="global",
            importance=0.9,
        )

        result = store.recall_pack("session_start")
        error_blocks = result.get("error_patterns", [])
        assert len(error_blocks) == 3

        # Current behavior: alphabetical (0001, 0002, 0003)
        # Expected behavior: decay-ordered (0003 highest, then 0002, then 0001)
        labels = [b.label for b in error_blocks]
        assert labels[0] == "ErrorPattern_0003_high", (
            f"Expected highest-importance block first, got: {labels}"
        )
        assert labels[-1] == "ErrorPattern_0001_low", (
            f"Expected lowest-importance block last, got: {labels}"
        )

    def test_recall_pack_prefers_recent_over_stale(self, store):
        """Between two blocks with equal importance, the more recent one
        should appear first due to lower decay."""
        now = datetime.now(timezone.utc)
        old_date = now - timedelta(days=90)

        # Create two error-pattern blocks with same importance
        store.set_block(
            "ErrorPattern_1001_old",
            "old error pattern",
            scope="global",
            importance=0.7,
        )
        store.set_block(
            "ErrorPattern_1002_new",
            "new error pattern",
            scope="global",
            importance=0.7,
        )

        # Make the first block appear old
        _set_created_at(store, "ErrorPattern_1001_old", old_date)

        result = store.recall_pack("session_start")
        error_blocks = result.get("error_patterns", [])
        assert len(error_blocks) == 2

        labels = [b.label for b in error_blocks]
        # The recent block should come first (higher decay score)
        assert labels[0] == "ErrorPattern_1002_new", (
            f"Expected recent block first, got: {labels}. "
            "recall_pack may be using alphabetical ordering instead of decay."
        )


# ============================================================
# 2. Project isolation
# ============================================================


class TestRecallProjectIsolation:
    """recall_pack with project should not include blocks from other projects."""

    def test_recall_excludes_other_project_blocks(self, store):
        """Recall for project A must not include project B blocks,
        and results should be decay-ordered (not alphabetical)."""
        # Project A blocks with different importance
        store.set_block(
            "ErrorPattern_2001_projA_low",
            "low importance error in project A",
            scope="project",
            project="project-alpha",
            importance=0.3,
        )
        store.set_block(
            "ErrorPattern_2004_projA_high",
            "high importance error in project A",
            scope="project",
            project="project-alpha",
            importance=0.9,
        )
        # Project B block
        store.set_block(
            "ErrorPattern_2002_projB",
            "error in project B",
            scope="project",
            project="project-beta",
            importance=0.8,
        )
        # Global block (no project)
        store.set_block(
            "ErrorPattern_2003_global",
            "global error pattern",
            scope="global",
            importance=0.6,
        )

        result = store.recall_pack("session_start", project="project-alpha")
        error_blocks = result.get("error_patterns", [])
        labels = [b.label for b in error_blocks]

        # Project A blocks should be present
        assert "ErrorPattern_2001_projA_low" in labels, (
            "Project A block missing from recall"
        )
        assert "ErrorPattern_2004_projA_high" in labels, (
            "Project A high-importance block missing from recall"
        )
        # Global block should be present (relevant to all projects)
        assert "ErrorPattern_2003_global" in labels, "Global block missing from recall"
        # Project B block must NOT be present
        assert "ErrorPattern_2002_projB" not in labels, (
            f"Project B block leaked into project A recall: {labels}"
        )
        # Results should be decay-ordered: high importance first
        assert labels[0] == "ErrorPattern_2004_projA_high", (
            f"Expected highest-importance block first in project recall, "
            f"got: {labels}. recall_pack may be using alphabetical ordering."
        )

    def test_recall_with_project_filters_stale_global_blocks(self, store):
        """Stale, low-importance global blocks should be excluded from
        project-scoped recall. High-importance global blocks should remain."""
        now = datetime.now(timezone.utc)
        old_date = now - timedelta(days=180)

        # Stale global block: low importance, created long ago
        store.set_block(
            "ErrorPattern_3001_stale_global",
            "very old global error",
            scope="global",
            importance=0.1,
        )
        _set_created_at(store, "ErrorPattern_3001_stale_global", old_date)

        # Fresh global block: high importance
        store.set_block(
            "ErrorPattern_3002_fresh_global",
            "important global error",
            scope="global",
            importance=0.8,
        )

        # Project-specific block
        store.set_block(
            "ErrorPattern_3003_proj",
            "project error",
            scope="project",
            project="my-project",
            importance=0.5,
        )

        result = store.recall_pack("session_start", project="my-project")
        error_blocks = result.get("error_patterns", [])
        labels = [b.label for b in error_blocks]

        # High-importance global block should be included
        assert "ErrorPattern_3002_fresh_global" in labels, (
            "High-importance global block should be included in project recall"
        )
        # Project block should be included
        assert "ErrorPattern_3003_proj" in labels, (
            "Project-specific block should be included"
        )
        # Stale low-importance global block should be filtered out
        assert "ErrorPattern_3001_stale_global" not in labels, (
            f"Stale global block (importance=0.1, 180 days old) should be "
            f"filtered from project recall. Got: {labels}"
        )

    def test_recall_keeps_fresh_global_block_without_last_accessed(self, store):
        """A global block with importance < threshold but no last_accessed
        should be kept (assumed fresh), not filtered out."""
        store.set_block(
            "ErrorPattern_3010_no_access",
            "fresh global error with no access history",
            scope="global",
            importance=0.1,  # Below _GLOBAL_MIN_IMPORTANCE
        )
        # Don't set last_accessed — it should be None by default

        result = store.recall_pack("session_start", project="my-project")
        error_blocks = result.get("error_patterns", [])
        labels = [b.label for b in error_blocks]

        assert "ErrorPattern_3010_no_access" in labels, (
            "Block with no last_accessed should be kept (assumed fresh), "
            f"but was filtered out. Got: {labels}"
        )


# ============================================================
# 3. Compact recall pack
# ============================================================


class TestCompactRecallPack:
    """compact_recall_pack() should return a compact string representation
    instead of a dict of lists."""

    def test_compact_recall_pack_returns_string(self, store):
        """compact_recall_pack() must return a str, not a dict."""
        store.set_block(
            "ErrorPattern_4001_test",
            "some error content",
            scope="global",
            importance=0.5,
        )
        result = store.compact_recall_pack("session_start")
        assert isinstance(result, str), f"Expected str, got {type(result).__name__}"

    def test_compact_recall_pack_includes_section_headers(self, store):
        """Output should include markdown section headers for each category."""
        store.set_block(
            "ErrorPattern_4010_hdr",
            "error content",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "Reflexion_4011_hdr",
            "reflexion content",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "SessionSnapshot_4012",
            "snapshot content",
            scope="global",
            importance=0.5,
        )

        result = store.compact_recall_pack("session_start")

        assert (
            "## error_patterns" in result.lower()
            or "## error patterns" in result.lower()
        ), f"Missing error_patterns section header in compact output:\n{result}"
        assert "## reflexions" in result.lower(), (
            f"Missing reflexions section header in compact output:\n{result}"
        )
        assert "## snapshots" in result.lower(), (
            f"Missing snapshots section header in compact output:\n{result}"
        )

    def test_compact_recall_pack_truncates_content(self, store):
        """Individual block content should be truncated, not dumped in full."""
        long_content = "x" * 2000
        store.set_block(
            "ErrorPattern_4020_trunc",
            long_content,
            scope="global",
            importance=0.5,
        )

        result = store.compact_recall_pack("session_start")

        # The full 2000-char content should NOT appear verbatim
        assert long_content not in result, (
            "Full block content should be truncated in compact output"
        )
        # But some portion should be present (at least a truncated snippet)
        assert "xxx" in result, (
            "Compact output should include at least a truncated snippet"
        )

    def test_compact_recall_pack_shows_counts(self, store):
        """Section headers should include counts, e.g. '## error_patterns (3)'."""
        for i in range(3):
            store.set_block(
                f"ErrorPattern_40{30 + i}_cnt",
                f"error {i}",
                scope="global",
                importance=0.5,
            )

        result = store.compact_recall_pack("session_start")

        # Look for count annotation in the section header
        assert "(3)" in result, (
            f"Expected count '(3)' in section header. Got:\n{result}"
        )


# ============================================================
# 4. Reduced per-section limits for compact output
# ============================================================


class TestRecallReducedLimits:
    """compact_recall_pack() should enforce a tighter default limit per section."""

    def test_compact_recall_default_limit_is_10(self, store):
        """With 20 error-pattern blocks, compact_recall_pack() should return
        at most 10 per section by default."""
        for i in range(20):
            store.set_block(
                f"ErrorPattern_50{i:02d}_limit",
                f"error content {i}",
                scope="global",
                importance=0.5,
            )

        result = store.compact_recall_pack("session_start")

        # Count how many error-pattern entries appear in the output.
        # Each block should produce a line with its label.
        error_label_count = sum(
            1
            for line in result.splitlines()
            if "ErrorPattern_50" in line and "limit" in line
        )
        assert error_label_count <= 10, (
            f"Expected at most 10 error-pattern entries in compact output, "
            f"got {error_label_count}"
        )
