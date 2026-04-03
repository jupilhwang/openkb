# tests/test_memory_blocks.py
import logging
import os
import pytest
from remem.memory_blocks import MemoryBlock, MemoryBlockStore


@pytest.fixture
def store(tmp_path):
    db_path = str(tmp_path / "memory.sqlite")
    s = MemoryBlockStore(db_path=db_path)
    yield s
    s.close()


@pytest.fixture
def store_with_files(tmp_path):
    """Store pre-loaded with test blocks (no .md files needed)."""
    db_path = str(tmp_path / "memory.sqlite")
    s = MemoryBlockStore(db_path=db_path)
    s.set_block(
        "persona",
        "## Behavior\n- Always respond helpfully",
        scope="global",
        description="Agent behavior",
    )
    s.set_block(
        "project",
        "Current project: test",
        scope="project",
        description="Project context",
    )
    yield s
    s.close()


def test_memory_block_dataclass():
    block = MemoryBlock(
        label="persona", description="test", content="hello", scope="global"
    )
    assert block.label == "persona"
    assert block.limit == 5000
    assert block.read_only == False


def test_list_all_blocks(store_with_files):
    blocks = store_with_files.list_blocks()
    labels = [b.label for b in blocks]
    assert "persona" in labels
    assert "project" in labels


def test_list_global_blocks(store_with_files):
    blocks = store_with_files.list_blocks(scope="global")
    assert all(b.scope == "global" for b in blocks)
    labels = [b.label for b in blocks]
    assert "persona" in labels
    assert "project" not in labels


def test_list_project_blocks(store_with_files):
    blocks = store_with_files.list_blocks(scope="project")
    assert all(b.scope == "project" for b in blocks)
    labels = [b.label for b in blocks]
    assert "project" in labels
    assert "persona" not in labels


def test_set_new_block(store):
    block = store.set_block(
        "human", "User info here", scope="global", description="About the user"
    )
    assert block.label == "human"
    assert block.content == "User info here"
    assert block.scope == "global"

    # Should be persisted
    blocks = store.list_blocks()
    labels = [b.label for b in blocks]
    assert "human" in labels


def test_set_overwrites_existing_block(store_with_files):
    store_with_files.set_block("persona", "New content", scope="global")
    block = store_with_files.get_block("persona")
    assert block is not None
    assert block.content == "New content"


def test_get_block_by_label(store_with_files):
    block = store_with_files.get_block("persona")
    assert block is not None
    assert block.label == "persona"
    assert "Behavior" in block.content


def test_get_nonexistent_block(store):
    block = store.get_block("nonexistent")
    assert block is None


def test_replace_in_block(store_with_files):
    block = store_with_files.replace_in_block(
        "persona", "Always respond helpfully", "Always respond concisely"
    )
    assert "concisely" in block.content
    assert "helpfully" not in block.content


def test_replace_nonexistent_string_raises(store_with_files):
    with pytest.raises(ValueError, match="not found"):
        store_with_files.replace_in_block(
            "persona", "NONEXISTENT_STRING", "replacement"
        )


def test_block_content_trimmed_to_limit(store):
    store.set_block("small", "x" * 100, scope="global", limit=50)
    block = store.get_block("small")
    # Content should not exceed limit chars
    assert len(block.content) <= 50


def test_read_only_block_cannot_be_set(store_with_files):
    # Make persona read_only
    store_with_files.set_block("locked", "content", scope="global", read_only=True)
    with pytest.raises(ValueError, match="read.only"):
        store_with_files.set_block("locked", "new content", scope="global")


def test_set_block_can_set_read_only_back_to_false(store):
    """Regression: read_only=False was falsy so it could never override existing True."""
    store.set_block("flag_block", "initial", scope="global", read_only=False)
    block = store.get_block("flag_block")
    assert block.read_only is False

    # Update content without changing read_only (should stay False)
    store.set_block("flag_block", "updated", scope="global", read_only=False)
    block = store.get_block("flag_block")
    assert block.read_only is False
    assert block.content == "updated"


def test_set_block_can_set_limit_to_exactly_5000(store):
    """Regression: limit != 5000 sentinel meant you could never explicitly set limit=5000."""
    store.set_block("lim_block", "hello", scope="global", limit=100)
    block = store.get_block("lim_block")
    assert block.limit == 100

    # Explicitly override to 5000
    store.set_block("lim_block", "hello", scope="global", limit=5000)
    block = store.get_block("lim_block")
    assert block.limit == 5000


def test_set_block_inherits_limit_when_not_specified(store):
    """When limit is not passed on update, existing limit should be preserved."""
    store.set_block("inh_block", "content", scope="global", limit=200)
    # Update without specifying limit
    store.set_block("inh_block", "new content", scope="global")
    block = store.get_block("inh_block")
    assert block.limit == 200


def test_set_block_new_block_defaults_limit_5000(store):
    """New block with no limit specified should default to 5000."""
    store.set_block("def_block", "content", scope="global")
    block = store.get_block("def_block")
    assert block.limit == 5000
    assert block.read_only is False


# --- delete_block tests ---


def test_delete_block(store):
    """Set a block, delete it, verify get_block returns None."""
    store.set_block("deleteme", "bye", scope="global", description="temp")

    result = store.delete_block("deleteme")
    assert result is True
    assert store.get_block("deleteme") is None


def test_delete_block_read_only_raises(store):
    """Deleting a read-only block should raise ValueError."""
    store.set_block("locked", "content", scope="global", read_only=True)
    with pytest.raises(ValueError, match="read.only"):
        store.delete_block("locked")


def test_delete_block_not_found_raises(store):
    """Deleting a non-existent block should raise ValueError."""
    with pytest.raises(ValueError, match="not found"):
        store.delete_block("ghost")


# --- update_block_meta tests ---


def test_update_block_meta_changes_description(store):
    """Update description via update_block_meta; content must remain unchanged."""
    store.set_block("desc_block", "original content", scope="global", description="old")
    updated = store.update_block_meta("desc_block", description="new description")
    assert updated.description == "new description"
    assert updated.content == "original content"

    reloaded = store.get_block("desc_block")
    assert reloaded.description == "new description"
    assert reloaded.content == "original content"


def test_update_block_meta_changes_project(store):
    """Create block with project=None, update to project='myproj', verify."""
    store.set_block("proj_block", "data", scope="global")
    block = store.get_block("proj_block")
    assert block.project is None

    updated = store.update_block_meta("proj_block", project="myproj")
    assert updated.project == "myproj"

    reloaded = store.get_block("proj_block")
    assert reloaded.project == "myproj"


def test_update_block_meta_scope_change(store):
    """Change scope from global to project; verify scope updated in DB."""
    store.set_block("moveme", "content", scope="global")
    block = store.get_block("moveme")
    assert block.scope == "global"

    store.update_block_meta("moveme", scope="project")

    reloaded = store.get_block("moveme")
    assert reloaded is not None
    assert reloaded.scope == "project"
    assert reloaded.content == "content"


def test_update_block_meta_read_only_raises(store):
    """Updating metadata of a read-only block should raise ValueError."""
    store.set_block("readonly_meta", "content", scope="global", read_only=True)
    with pytest.raises(ValueError, match="read.only"):
        store.update_block_meta("readonly_meta", description="nope")


# --- project filtering tests ---


def test_list_blocks_project_filter(store):
    """Create blocks with different projects; filter returns correct subset."""
    store.set_block("a", "content a", scope="global", project="alpha")
    store.set_block("b", "content b", scope="global", project="beta")
    store.set_block("c", "content c", scope="global", project=None)

    alpha_blocks = store.list_blocks(project="alpha")
    labels = [b.label for b in alpha_blocks]
    assert "a" in labels
    assert "b" not in labels
    assert "c" not in labels

    none_blocks = store.list_blocks(project=None)
    # project=None filter means no filter (returns all)
    assert len(none_blocks) == 3


def test_set_block_preserves_existing_project(store):
    """Re-setting a block without project param preserves existing project."""
    store.set_block("keep_proj", "v1", scope="global", project="preserved")
    # Re-set without passing project (uses _UNSET sentinel)
    store.set_block("keep_proj", "v2", scope="global")
    block = store.get_block("keep_proj")
    assert block.content == "v2"
    assert block.project == "preserved"


def test_project_field_roundtrip(store):
    """Set block with project, get it back, verify project value persists."""
    store.set_block("rt_block", "data", scope="global", project="myproject")
    block = store.get_block("rt_block")
    assert block is not None
    assert block.project == "myproject"
    assert block.label == "rt_block"
    assert block.content == "data"


# --- label validation tests ---


def test_set_block_rejects_path_traversal(store):
    """Labels with ../, /, or \\ must be rejected."""
    with pytest.raises(ValueError, match="invalid characters"):
        store.set_block("../evil", "hack", scope="global")
    with pytest.raises(ValueError, match="invalid characters"):
        store.set_block("foo/bar", "hack", scope="global")
    with pytest.raises(ValueError, match="invalid characters"):
        store.set_block("foo\\bar", "hack", scope="global")
    with pytest.raises(ValueError, match="invalid characters"):
        store.set_block("a..b", "hack", scope="global")


def test_set_block_rejects_empty_label(store):
    """Empty string label must be rejected."""
    with pytest.raises(ValueError, match="cannot be empty"):
        store.set_block("", "content", scope="global")
    with pytest.raises(ValueError, match="cannot be empty"):
        store.set_block("   ", "content", scope="global")


# --- tags field tests ---


def test_memory_block_has_tags_field_default_empty():
    """MemoryBlock.tags defaults to empty list."""
    block = MemoryBlock(
        label="test", description="desc", content="body", scope="global"
    )
    assert block.tags == []


def test_set_block_with_tags(store):
    """set_block accepts tags parameter and stores them."""
    block = store.set_block(
        "tagged", "content", scope="global", tags=["error", "python"]
    )
    assert block.tags == ["error", "python"]

    reloaded = store.get_block("tagged")
    assert reloaded.tags == ["error", "python"]


def test_set_block_inherits_tags_when_not_specified(store):
    """Re-setting a block without tags preserves existing tags."""
    store.set_block("keep_tags", "v1", scope="global", tags=["original"])
    store.set_block("keep_tags", "v2", scope="global")
    block = store.get_block("keep_tags")
    assert block.content == "v2"
    assert block.tags == ["original"]


def test_update_block_meta_with_tags(store):
    """update_block_meta accepts tags parameter and updates them."""
    store.set_block("meta_tags", "content", scope="global", tags=["old"])
    updated = store.update_block_meta("meta_tags", tags=["new", "updated"])
    assert updated.tags == ["new", "updated"]

    reloaded = store.get_block("meta_tags")
    assert reloaded.tags == ["new", "updated"]


def test_update_block_meta_preserves_tags_when_not_specified(store):
    """update_block_meta without tags preserves existing tags."""
    store.set_block("preserve_tags", "content", scope="global", tags=["keep"])
    updated = store.update_block_meta("preserve_tags", description="new desc")
    assert updated.tags == ["keep"]


def test_list_blocks_filter_by_tags_and_condition(store):
    """list_blocks with tags filter uses AND condition."""
    store.set_block("t1", "c1", scope="global", tags=["error", "python"])
    store.set_block("t2", "c2", scope="global", tags=["error", "js"])
    store.set_block("t3", "c3", scope="global", tags=["info"])

    # Filter for blocks with BOTH "error" AND "python"
    result = store.list_blocks(tags=["error", "python"])
    labels = [b.label for b in result]
    assert "t1" in labels
    assert "t2" not in labels
    assert "t3" not in labels


def test_list_blocks_filter_by_single_tag(store):
    """list_blocks with single tag filter returns all blocks having that tag."""
    store.set_block("s1", "c1", scope="global", tags=["error", "python"])
    store.set_block("s2", "c2", scope="global", tags=["error", "js"])
    store.set_block("s3", "c3", scope="global", tags=["info"])

    result = store.list_blocks(tags=["error"])
    labels = [b.label for b in result]
    assert "s1" in labels
    assert "s2" in labels
    assert "s3" not in labels


def test_list_blocks_no_tag_filter_returns_all(store):
    """list_blocks without tags filter returns all blocks."""
    store.set_block("n1", "c1", scope="global", tags=["a"])
    store.set_block("n2", "c2", scope="global")

    result = store.list_blocks()
    labels = [b.label for b in result]
    assert "n1" in labels
    assert "n2" in labels


# --- _resolve_block_params helper tests ---


class TestResolveBlockParams:
    """Tests for _resolve_block_params helper extracted from set_block."""

    def test_function_exists(self):
        from remem.memory_blocks import _resolve_block_params

        assert callable(_resolve_block_params)

    def test_new_block_uses_defaults(self):
        from remem.memory_blocks import _resolve_block_params, _UNSET

        desc, limit, ro, project, tags = _resolve_block_params(
            existing=None,
            description="",
            limit=None,
            read_only=None,
            project=_UNSET,
            tags=_UNSET,
        )
        assert desc == ""
        assert limit == 5000
        assert ro is False
        assert project is None
        assert tags == []

    def test_existing_block_inherits_values(self):
        from remem.memory_blocks import _resolve_block_params, MemoryBlock, _UNSET

        existing = MemoryBlock(
            label="test",
            description="old desc",
            content="body",
            scope="global",
            project="myproj",
            limit=2000,
            read_only=False,
            tags=["a", "b"],
        )
        desc, limit, ro, project, tags = _resolve_block_params(
            existing=existing,
            description="",
            limit=None,
            read_only=None,
            project=_UNSET,
            tags=_UNSET,
        )
        assert desc == "old desc"
        assert limit == 2000
        assert ro is False
        assert project == "myproj"
        assert tags == ["a", "b"]

    def test_explicit_values_override_existing(self):
        from remem.memory_blocks import _resolve_block_params, MemoryBlock, _UNSET

        existing = MemoryBlock(
            label="test",
            description="old",
            content="body",
            scope="global",
            limit=2000,
            read_only=False,
            tags=["old"],
        )
        desc, limit, ro, project, tags = _resolve_block_params(
            existing=existing,
            description="new desc",
            limit=3000,
            read_only=True,
            project="newproj",
            tags=["new"],
        )
        assert desc == "new desc"
        assert limit == 3000
        assert ro is True
        assert project == "newproj"
        assert tags == ["new"]


# --- close() tests ---


def test_get_block_with_corrupt_tags_json(store, caplog):
    """get_block() returns block with empty tags when tags column has invalid JSON."""
    import json

    store._conn.execute(
        "INSERT INTO memory_blocks "
        '(label, content, description, scope, project, tags, "limit", '
        "read_only, created_at, updated_at) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        (
            "corrupt-block",
            "some content",
            "desc",
            "global",
            None,
            "BROKEN JSON{{{",
            5000,
            0,
            "2026-03-23T00:00:00",
            None,
        ),
    )
    store._conn.commit()

    with caplog.at_level(logging.WARNING):
        block = store.get_block("corrupt-block")

    assert block is not None
    assert block.label == "corrupt-block"
    assert block.content == "some content"
    assert block.tags == []
    assert "Invalid tags JSON" in caplog.text


def test_close_is_idempotent(tmp_path):
    """Calling close() twice should not raise."""
    db_path = str(tmp_path / "memory.sqlite")
    store = MemoryBlockStore(db_path=db_path)
    store.close()
    store.close()  # Should not raise


# --- Self-Improving Memory: importance, decay, frequency, archive ---


class TestImportanceField:
    """Tests for importance field on memory blocks."""

    def test_set_block_with_importance(self, store):
        """set_block accepts importance parameter and stores it."""
        block = store.set_block("imp_block", "content", scope="global", importance=0.9)
        assert block.importance == 0.9

    def test_set_block_default_importance(self, store):
        """New block without importance defaults to 0.5."""
        block = store.set_block("def_imp", "content", scope="global")
        assert block.importance == 0.5

    def test_importance_persists_in_db(self, store):
        """Importance is stored in DB and returned on get."""
        store.set_block("persist_imp", "data", scope="global", importance=0.8)
        block = store.get_block("persist_imp")
        assert block is not None
        assert block.importance == 0.8

    def test_importance_clamped_to_valid_range(self, store):
        """Importance values are clamped to [0.0, 1.0]."""
        block_high = store.set_block("clamp_hi", "c", scope="global", importance=1.5)
        assert block_high.importance <= 1.0
        block_low = store.set_block("clamp_lo", "c", scope="global", importance=-0.5)
        assert block_low.importance >= 0.0


class TestFrequencyTracking:
    """Tests for frequency tracking and last_accessed."""

    def test_new_block_has_zero_frequency(self, store):
        """New blocks start with frequency=0."""
        block = store.set_block("freq_new", "content", scope="global")
        assert block.frequency == 0

    def test_increment_frequency(self, store):
        """increment_frequency increases frequency by 1."""
        store.set_block("freq_inc", "content", scope="global")
        store.increment_frequency("freq_inc")
        block = store.get_block("freq_inc")
        assert block.frequency == 1

    def test_increment_frequency_updates_last_accessed(self, store):
        """increment_frequency updates last_accessed timestamp."""
        store.set_block("freq_ts", "content", scope="global")
        store.increment_frequency("freq_ts")
        block = store.get_block("freq_ts")
        assert block.last_accessed is not None
        assert len(block.last_accessed) > 0

    def test_increment_frequency_multiple_times(self, store):
        """Multiple increments accumulate correctly."""
        store.set_block("freq_multi", "content", scope="global")
        store.increment_frequency("freq_multi")
        store.increment_frequency("freq_multi")
        store.increment_frequency("freq_multi")
        block = store.get_block("freq_multi")
        assert block.frequency == 3


class TestArchiving:
    """Tests for archiving memory blocks."""

    def test_new_block_is_not_archived(self, store):
        """New blocks are not archived."""
        block = store.set_block("arch_new", "content", scope="global")
        assert block.archived is False

    def test_archive_block(self, store):
        """archive_block sets archived=True."""
        store.set_block("arch_me", "content", scope="global")
        store.archive_block("arch_me")
        block = store.get_block("arch_me")
        assert block.archived is True

    def test_list_blocks_excludes_archived_by_default(self, store):
        """list_with_decay excludes archived blocks by default."""
        store.set_block("active_one", "content", scope="global")
        store.set_block("archived_one", "content", scope="global")
        store.archive_block("archived_one")
        blocks = store.list_with_decay(scope="all")
        labels = [b.label for b in blocks]
        assert "active_one" in labels
        assert "archived_one" not in labels

    def test_list_blocks_includes_archived_when_requested(self, store):
        """list_with_decay includes archived blocks when include_archived=True."""
        store.set_block("active_two", "content", scope="global")
        store.set_block("archived_two", "content", scope="global")
        store.archive_block("archived_two")
        blocks = store.list_with_decay(scope="all", include_archived=True)
        labels = [b.label for b in blocks]
        assert "active_two" in labels
        assert "archived_two" in labels


class TestDecayScoring:
    """Tests for temporal decay scoring."""

    def test_get_with_decay_returns_decay_score(self, store):
        """get_with_decay returns a dict with decay_score."""
        store.set_block("decay_test", "content", scope="global", importance=1.0)
        result = store.get_with_decay("decay_test")
        assert result is not None
        assert "decay_score" in result
        assert isinstance(result["decay_score"], float)

    def test_get_with_decay_nonexistent_returns_none(self, store):
        """get_with_decay returns None for nonexistent block."""
        result = store.get_with_decay("nonexistent_decay")
        assert result is None

    def test_decay_score_decreases_with_higher_lambda(self, store):
        """Higher decay_lambda produces lower decay_score."""
        store.set_block("lambda_test", "content", scope="global", importance=1.0)
        result_low = store.get_with_decay("lambda_test", decay_lambda=0.01)
        result_high = store.get_with_decay("lambda_test", decay_lambda=1.0)
        # With same age, higher lambda should give equal or lower score
        assert result_high["decay_score"] <= result_low["decay_score"]

    def test_list_with_decay_sorted_by_decay_score(self, store):
        """list_with_decay returns blocks sorted by decay_score descending."""
        store.set_block("high_imp", "c", scope="global", importance=1.0)
        store.set_block("low_imp", "c", scope="global", importance=0.1)
        blocks = store.list_with_decay(scope="all")
        if len(blocks) >= 2:
            scores = [b.decay_score for b in blocks]
            assert scores == sorted(scores, reverse=True)


class TestConsolidation:
    """Tests for the consolidate method."""

    def test_consolidate_returns_stats(self, store):
        """consolidate returns a dict with stats."""
        store.set_block("cons_block", "content", scope="global", importance=0.01)
        result = store.consolidate(decay_threshold=999.0)
        assert isinstance(result, dict)
        assert "archived_count" in result

    def test_consolidate_archives_low_decay_blocks(self, store):
        """consolidate archives blocks with decay below threshold."""
        store.set_block("low_decay", "content", scope="global", importance=0.001)
        result = store.consolidate(decay_threshold=999.0)
        block = store.get_block("low_decay")
        assert block.archived is True
        assert result["archived_count"] >= 1

    def test_consolidate_accepts_similarity_threshold(self, store):
        """consolidate() should accept similarity_threshold parameter."""
        import inspect

        sig = inspect.signature(store.consolidate)
        assert "similarity_threshold" in sig.parameters

    def test_consolidate_returns_dedup_archived_count(self, store):
        """consolidate() return dict should contain dedup_archived_count."""
        store.set_block("cons_check", "content", scope="global", importance=0.5)
        result = store.consolidate(decay_threshold=0.0)
        assert "dedup_archived_count" in result


class TestGetStats:
    """Tests for get_stats method."""

    def test_get_stats_returns_dict(self, store):
        """get_stats returns a dict with expected keys."""
        store.set_block("stats_block", "content", scope="global")
        stats = store.get_stats()
        assert isinstance(stats, dict)
        assert "total" in stats
        assert "active" in stats
        assert "archived" in stats
        assert "avg_importance" in stats

    def test_get_stats_counts_correctly(self, store):
        """get_stats counts total, active, archived correctly."""
        store.set_block("active_stat", "c", scope="global")
        store.set_block("arch_stat", "c", scope="global")
        store.archive_block("arch_stat")
        stats = store.get_stats()
        assert stats["total"] == 2
        assert stats["active"] == 1
        assert stats["archived"] == 1


# --- Phase 1: Retention Score ---


class TestRetentionScore:
    """Tests for compute_retention_score on MemoryBlockStore."""

    def test_compute_retention_score_exists(self, store):
        """compute_retention_score method exists on MemoryBlockStore."""
        assert callable(getattr(store, "compute_retention_score", None))

    def test_retention_score_uses_importance(self, store):
        """Higher importance → higher retention score, all else equal."""
        store.set_block("high_imp", "c", scope="global", importance=0.9)
        store.set_block("low_imp", "c", scope="global", importance=0.1)
        high = store.compute_retention_score("high_imp")
        low = store.compute_retention_score("low_imp")
        assert high > low

    def test_retention_score_uses_last_accessed_over_created_at(self, store):
        """When last_accessed is present, retention uses it for recency instead of created_at."""
        store.set_block("accessed", "c", scope="global", importance=0.5)
        store.increment_frequency("accessed")  # sets last_accessed to now
        score = store.compute_retention_score("accessed")
        # Score should be positive (recently accessed)
        assert score > 0

    def test_retention_score_includes_capped_frequency_bonus(self, store):
        """Frequency contributes to retention score, but is capped."""
        store.set_block("freq0", "c", scope="global", importance=0.5)
        store.set_block("freq_many", "c", scope="global", importance=0.5)
        for _ in range(100):
            store.increment_frequency("freq_many")
        score_0 = store.compute_retention_score("freq0")
        score_many = store.compute_retention_score("freq_many")
        assert score_many > score_0
        # Frequency bonus should be capped — not proportional to 100 increments
        # The difference should be bounded
        assert score_many - score_0 < 1.0  # reasonable cap

    def test_retention_score_nonexistent_block_raises(self, store):
        """compute_retention_score raises ValueError for nonexistent block."""
        with pytest.raises(ValueError, match="not found"):
            store.compute_retention_score("nonexistent")


# --- Phase 1: Capacity Constants ---


class TestCapacityConstants:
    """Tests for capacity control constants."""

    def test_memory_max_entries_constant_exists(self):
        """MEMORY_MAX_ENTRIES constant exists in memory_blocks module."""
        from remem.memory_blocks import MEMORY_MAX_ENTRIES

        assert isinstance(MEMORY_MAX_ENTRIES, int)
        assert MEMORY_MAX_ENTRIES > 0

    def test_memory_max_bytes_constant_exists(self):
        """MEMORY_MAX_BYTES constant exists in memory_blocks module."""
        from remem.memory_blocks import MEMORY_MAX_BYTES

        assert isinstance(MEMORY_MAX_BYTES, int)
        assert MEMORY_MAX_BYTES > 0


# --- Phase 1: Protected Tags ---


class TestProtectedTags:
    """Tests for PROTECTED_TAGS constant."""

    def test_protected_tags_constant_exists(self):
        """PROTECTED_TAGS constant exists."""
        from remem.memory_blocks import PROTECTED_TAGS

        assert isinstance(PROTECTED_TAGS, (set, frozenset))

    def test_protected_tags_contains_required_values(self):
        """PROTECTED_TAGS contains at minimum: user-preference, protected, pinned."""
        from remem.memory_blocks import PROTECTED_TAGS

        assert "user-preference" in PROTECTED_TAGS
        assert "protected" in PROTECTED_TAGS
        assert "pinned" in PROTECTED_TAGS


# --- Phase 1: Capacity Enforcement ---


class TestEnforceCapacity:
    """Tests for enforce_capacity method on MemoryBlockStore."""

    def test_enforce_capacity_exists(self, store):
        """enforce_capacity method exists on MemoryBlockStore."""
        assert callable(getattr(store, "enforce_capacity", None))

    def test_enforce_capacity_noop_when_under_limits(self, store):
        """enforce_capacity does nothing when under both limits."""
        store.set_block("safe", "small content", scope="global", importance=0.5)
        result = store.enforce_capacity()
        assert result["archived_count"] == 0

    def test_enforce_capacity_archives_lowest_retention_over_entry_limit(self, store):
        """When over entry limit, archives lowest retention blocks."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 5
        try:
            # Create blocks exceeding entry limit
            for i in range(10):
                store.set_block(
                    f"block_{i:04d}",
                    f"content {i}",
                    scope="global",
                    importance=i / 10,  # ascending importance
                )
            # Post-write enforcement runs on each set_block, so active <= limit
            stats = store.get_stats()
            assert stats["active"] <= mb.MEMORY_MAX_ENTRIES
            # Total rows still exist (archival, not deletion)
            assert stats["total"] == 10
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_enforce_capacity_archives_lowest_retention_over_bytes_limit(self, store):
        """When over bytes limit, archives lowest retention blocks."""
        from remem import memory_blocks as mb

        orig_max_bytes = mb.MEMORY_MAX_BYTES
        mb.MEMORY_MAX_BYTES = 500  # very small to trigger byte limit
        try:
            for i in range(5):
                store.set_block(
                    f"big_{i}",
                    "x" * 200,  # each block 200 bytes
                    scope="global",
                    importance=i / 5,
                    limit=1000,
                )
            # Total content of active blocks should be under byte limit
            active_bytes = store._conn.execute(
                "SELECT COALESCE(SUM(LENGTH(content)), 0) "
                "FROM memory_blocks WHERE archived = 0"
            ).fetchone()[0]
            assert active_bytes <= mb.MEMORY_MAX_BYTES
        finally:
            mb.MEMORY_MAX_BYTES = orig_max_bytes

    def test_enforce_capacity_never_archives_read_only(self, store):
        """read_only blocks are never auto-archived even with lowest retention."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2  # force capacity pressure
        try:
            store.set_block(
                "ro_block", "keep me", scope="global", read_only=True, importance=0.0
            )
            store.set_block("normal_low", "low", scope="global", importance=0.01)
            store.set_block("normal_high", "high", scope="global", importance=0.9)
            result = store.enforce_capacity()
            # read_only block must NOT be archived
            ro = store.get_block("ro_block")
            assert ro.archived is False
            # normal_low should be archived instead
            low = store.get_block("normal_low")
            assert low.archived is True
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_enforce_capacity_never_archives_protected_tags(self, store):
        """Blocks with protected tags are never auto-archived."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2  # force capacity pressure
        try:
            store.set_block(
                "user_pref",
                "preferences",
                scope="global",
                importance=0.0,
                tags=["user-preference"],
            )
            store.set_block(
                "pinned_note",
                "pinned",
                scope="global",
                importance=0.0,
                tags=["pinned"],
            )
            store.set_block("expendable", "bye", scope="global", importance=0.01)
            result = store.enforce_capacity()
            # Protected blocks must NOT be archived
            assert store.get_block("user_pref").archived is False
            assert store.get_block("pinned_note").archived is False
            # expendable should be archived
            assert store.get_block("expendable").archived is True
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_enforce_capacity_returns_stats(self, store):
        """enforce_capacity returns a dict with archived_count and reason."""
        result = store.enforce_capacity()
        assert isinstance(result, dict)
        assert "archived_count" in result


# --- Phase 1: list_blocks Excludes Archived by Default ---


class TestListBlocksArchivedFilter:
    """Tests for list_blocks default archived exclusion."""

    def test_list_blocks_excludes_archived_by_default(self, store):
        """list_blocks() excludes archived blocks by default."""
        store.set_block("active", "content", scope="global")
        store.set_block("gone", "content", scope="global")
        store.archive_block("gone")
        blocks = store.list_blocks()
        labels = [b.label for b in blocks]
        assert "active" in labels
        assert "gone" not in labels

    def test_list_blocks_includes_archived_when_requested(self, store):
        """list_blocks(include_archived=True) includes archived blocks."""
        store.set_block("active", "content", scope="global")
        store.set_block("gone", "content", scope="global")
        store.archive_block("gone")
        blocks = store.list_blocks(include_archived=True)
        labels = [b.label for b in blocks]
        assert "active" in labels
        assert "gone" in labels


# --- Phase 1: Stats Capacity Info ---


class TestGetStatsCapacityInfo:
    """Tests for capacity/retention info in get_stats."""

    def test_get_stats_includes_capacity_entries(self, store):
        """get_stats returns capacity_entries_max and capacity_entries_used."""
        store.set_block("s1", "c", scope="global")
        stats = store.get_stats()
        assert "capacity_entries_max" in stats
        assert "capacity_entries_used" in stats

    def test_get_stats_includes_capacity_bytes(self, store):
        """get_stats returns capacity_bytes_max and capacity_bytes_used."""
        store.set_block("s2", "some content", scope="global")
        stats = store.get_stats()
        assert "capacity_bytes_max" in stats
        assert "capacity_bytes_used" in stats

    def test_get_stats_capacity_used_reflects_active_only(self, store):
        """Capacity used counts only active (non-archived) blocks."""
        store.set_block("a1", "content", scope="global")
        store.set_block("a2", "content", scope="global")
        store.archive_block("a2")
        stats = store.get_stats()
        assert stats["capacity_entries_used"] == 1


# --- Phase 1: Consolidate Triggers Enforcement ---


class TestConsolidateTriggersEnforcement:
    """Tests for consolidate calling enforce_capacity."""

    def test_consolidate_enforces_capacity(self, store):
        """consolidate() should also run enforce_capacity at the end."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2
        try:
            store.set_block("c1", "content", scope="global", importance=0.9)
            store.set_block("c2", "content", scope="global", importance=0.8)
            store.set_block("c3", "content", scope="global", importance=0.01)
            result = store.consolidate(
                decay_threshold=0.0
            )  # low threshold so decay doesn't archive
            # enforce_capacity should have archived at least 1 block
            stats = store.get_stats()
            assert stats["active"] <= mb.MEMORY_MAX_ENTRIES
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max


# ============================================================
# Phase 1 Regression Tests — QA Findings
# ============================================================


class TestRetentionFormulaCorrectness:
    """Exact regression tests for the approved retention formula.

    Approved formula (design doc §4.2):
        retention_score = importance * exp(-0.03 * age_days) + min(frequency / 20, 0.3)
        age_days = days since last_accessed (or created_at if never accessed)
    """

    def test_fresh_block_zero_frequency_score_equals_importance(self, store):
        """A brand-new block (age≈0, freq=0) → retention ≈ importance."""
        store.set_block("fresh", "c", scope="global", importance=0.7)
        score = store.compute_retention_score("fresh")
        # age ~ 0 so decay ≈ 1.0, freq bonus = 0
        assert abs(score - 0.7) < 0.01

    def test_frequency_bonus_cap_is_0_3(self, store):
        """Frequency bonus caps at 0.3, never exceeds it.

        Note: importance auto-escalation bumps importance from 0.0 to 0.15
        at thresholds 10, 25, 50. So total score = escalated_importance + freq_bonus.
        We verify freq_bonus is capped by checking: score - escalated_importance ≈ 0.3.
        """
        store.set_block("freq_cap", "c", scope="global", importance=0.0)
        for _ in range(100):
            store.increment_frequency("freq_cap")
        block = store.get_block("freq_cap")
        score = store.compute_retention_score("freq_cap")
        # importance escalated from 0.0 → 0.15 (three thresholds at +0.05 each)
        # freq_bonus = min(100/20, 0.3) = 0.3
        # score = 0.15 * ~1.0 + 0.3 = ~0.45
        freq_bonus = score - block.importance  # isolate frequency bonus
        assert abs(freq_bonus - 0.3) < 0.01

    def test_frequency_bonus_at_6_equals_0_3(self, store):
        """At freq=6: min(6/20, 0.3) = 0.3 (cap reached)."""
        store.set_block("freq6", "c", scope="global", importance=0.0)
        for _ in range(6):
            store.increment_frequency("freq6")
        score = store.compute_retention_score("freq6")
        assert abs(score - 0.3) < 0.01

    def test_frequency_bonus_at_3_equals_0_15(self, store):
        """At freq=3: min(3/20, 0.3) = 0.15."""
        store.set_block("freq3", "c", scope="global", importance=0.0)
        for _ in range(3):
            store.increment_frequency("freq3")
        score = store.compute_retention_score("freq3")
        assert abs(score - 0.15) < 0.01

    def test_retention_uses_last_accessed_not_created_at(self, store):
        """When last_accessed is set, age_days is from last_accessed, not created_at."""
        import math
        from datetime import datetime, timedelta, timezone

        # Create block with old created_at but recent last_accessed
        old_date = (datetime.now(timezone.utc) - timedelta(days=100)).isoformat()
        store._conn.execute(
            "INSERT INTO memory_blocks "
            '(label, content, description, scope, tags, "limit", '
            "read_only, created_at, updated_at, importance, frequency, "
            "last_accessed, archived) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (
                "old_created",
                "content",
                "",
                "global",
                "[]",
                5000,
                0,
                old_date,
                old_date,
                0.5,
                0,
                datetime.now(timezone.utc).isoformat(),  # recently accessed
                0,
            ),
        )
        store._conn.commit()
        score = store.compute_retention_score("old_created")
        # If using last_accessed (just now), decay ≈ 1.0, so score ≈ 0.5
        # If using created_at (100 days ago), decay = 0.5 * exp(-3.0) ≈ 0.025
        assert score > 0.4, (
            f"Score {score} suggests created_at used instead of last_accessed"
        )


class TestWritePathEnforcement:
    """set_block must trigger capacity enforcement after writing."""

    def test_set_block_triggers_capacity_enforcement(self, store):
        """After set_block, active count must not exceed MEMORY_MAX_ENTRIES."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 3
        try:
            for i in range(5):
                store.set_block(
                    f"write_{i}",
                    f"content {i}",
                    scope="global",
                    importance=i / 10,
                )
            # After writing 5 blocks with limit 3, active should be <= 3
            active = store._conn.execute(
                "SELECT COUNT(*) FROM memory_blocks WHERE archived = 0"
            ).fetchone()[0]
            assert active <= mb.MEMORY_MAX_ENTRIES
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_set_block_archives_lowest_retention_on_overflow(self, store):
        """On overflow, the lowest-retention block gets archived, not random."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2
        try:
            store.set_block("low", "c", scope="global", importance=0.1)
            store.set_block("high", "c", scope="global", importance=0.9)
            # This 3rd write should trigger enforcement
            store.set_block("medium", "c", scope="global", importance=0.5)
            low_block = store.get_block("low")
            high_block = store.get_block("high")
            # Low importance block should be archived
            assert low_block.archived is True
            assert high_block.archived is False
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max


class TestProtectedOverCapacity:
    """Even when over capacity, protected blocks must never be archived."""

    def test_all_protected_blocks_survive_capacity_pressure(self, store):
        """If all blocks are protected, capacity cannot be enforced — no archival."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 1
        try:
            store.set_block(
                "pref1",
                "c",
                scope="global",
                importance=0.0,
                tags=["user-preference"],
            )
            store.set_block(
                "pref2",
                "c",
                scope="global",
                importance=0.0,
                tags=["protected"],
            )
            store.set_block(
                "pref3",
                "c",
                scope="global",
                importance=0.0,
                tags=["pinned"],
            )
            result = store.enforce_capacity()
            # All blocks protected → nothing archived even though over capacity
            assert result["archived_count"] == 0
            assert store.get_block("pref1").archived is False
            assert store.get_block("pref2").archived is False
            assert store.get_block("pref3").archived is False
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_mixed_protected_and_normal_under_capacity_pressure(self, store):
        """With mixed blocks, only non-protected blocks are archived."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2
        try:
            store.set_block(
                "safe",
                "c",
                scope="global",
                importance=0.0,
                tags=["user-preference"],
            )
            store.set_block("expendable1", "c", scope="global", importance=0.01)
            store.set_block("expendable2", "c", scope="global", importance=0.02)
            store.enforce_capacity()
            assert store.get_block("safe").archived is False
            # At least one expendable archived
            archived = sum(
                1
                for lbl in ["expendable1", "expendable2"]
                if store.get_block(lbl).archived
            )
            assert archived >= 1
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max


class TestNoAutoDelete:
    """Phase 1 is archival-only: no automatic permanent deletion."""

    def test_enforce_capacity_never_deletes_rows(self, store):
        """enforce_capacity archives but never deletes rows from the database."""
        from remem import memory_blocks as mb

        orig_max = mb.MEMORY_MAX_ENTRIES
        mb.MEMORY_MAX_ENTRIES = 2
        try:
            for i in range(5):
                store.set_block(f"nd_{i}", f"c{i}", scope="global", importance=0.01)
            before_total = store._conn.execute(
                "SELECT COUNT(*) FROM memory_blocks"
            ).fetchone()[0]
            store.enforce_capacity()
            after_total = store._conn.execute(
                "SELECT COUNT(*) FROM memory_blocks"
            ).fetchone()[0]
            # Row count must not decrease — archival only, no deletion
            assert after_total == before_total
        finally:
            mb.MEMORY_MAX_ENTRIES = orig_max

    def test_consolidate_never_deletes_rows(self, store):
        """consolidate archives but never deletes rows."""
        for i in range(5):
            store.set_block(f"cd_{i}", f"c{i}", scope="global", importance=0.001)
        before_total = store._conn.execute(
            "SELECT COUNT(*) FROM memory_blocks"
        ).fetchone()[0]
        store.consolidate(decay_threshold=999.0)
        after_total = store._conn.execute(
            "SELECT COUNT(*) FROM memory_blocks"
        ).fetchone()[0]
        assert after_total == before_total


class TestConsolidateUsesRetentionScore:
    """consolidate must use the full retention score (with last_accessed + freq bonus),
    not just the decay_score (created_at only)."""

    def test_consolidate_spares_recently_accessed_block(self, store):
        """A block with old created_at but recent access should NOT be archived
        if its retention score is above threshold (thanks to last_accessed)."""
        from datetime import datetime, timedelta, timezone

        old_date = (datetime.now(timezone.utc) - timedelta(days=200)).isoformat()
        now = datetime.now(timezone.utc).isoformat()
        store._conn.execute(
            "INSERT INTO memory_blocks "
            '(label, content, description, scope, tags, "limit", '
            "read_only, created_at, updated_at, importance, frequency, "
            "last_accessed, archived) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (
                "old_but_active",
                "content",
                "",
                "global",
                "[]",
                5000,
                0,
                old_date,
                now,
                0.5,
                10,  # freq=10 → bonus=0.3 (capped)
                now,  # recently accessed
                0,
            ),
        )
        store._conn.commit()
        # With last_accessed = now: retention = 0.5 * 1.0 + 0.3 = 0.8 (above 0.1)
        # With created_at only: decay = 0.5 * exp(-0.03*200) ≈ 0.001 (below 0.1)
        store.consolidate(decay_threshold=0.1)
        block = store.get_block("old_but_active")
        assert block.archived is False, (
            "Block with recent last_accessed was incorrectly archived — "
            "consolidate may be using created_at instead of retention score"
        )


class TestEnvBackedCapacityDefaults:
    """Capacity knobs must read from environment variables."""

    def test_memory_max_entries_reads_from_env(self, monkeypatch, tmp_path):
        """MEMORY_MAX_ENTRIES env var overrides the default."""
        monkeypatch.setenv("MEMORY_MAX_ENTRIES", "42")
        # Re-import to pick up env var
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["max_entries"] == 42

    def test_memory_max_bytes_reads_from_env(self, monkeypatch, tmp_path):
        """MEMORY_MAX_BYTES env var overrides the default."""
        monkeypatch.setenv("MEMORY_MAX_BYTES", "999999")
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["max_bytes"] == 999999

    def test_default_max_entries_is_2000(self, monkeypatch, tmp_path):
        """Default MEMORY_MAX_ENTRIES (no env var) is 2000 per design."""
        monkeypatch.delenv("MEMORY_MAX_ENTRIES", raising=False)
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["max_entries"] == 2000

    def test_default_max_bytes_is_10mb(self, monkeypatch, tmp_path):
        """Default MEMORY_MAX_BYTES (no env var) is 10485760 per design."""
        monkeypatch.delenv("MEMORY_MAX_BYTES", raising=False)
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["max_bytes"] == 10_485_760


class TestStatsRetentionHealth:
    """get_stats must include retention-health visibility."""

    def test_stats_includes_retention_score_distribution(self, store):
        """get_stats returns retention score distribution buckets."""
        store.set_block("h1", "c", scope="global", importance=0.9)
        store.set_block("h2", "c", scope="global", importance=0.1)
        stats = store.get_stats()
        assert "retention_health" in stats
        health = stats["retention_health"]
        assert "avg_retention_score" in health
        assert "min_retention_score" in health
        assert "max_retention_score" in health
        assert "at_risk_count" in health  # blocks with retention < archive threshold


# ============================================================
# Phase 2: Similarity-Merge MVP — Dedup by Archival
# ============================================================


class TestSimilarityDedupDetection:
    """Tests for near-duplicate detection during consolidation."""

    def test_consolidate_archives_near_duplicate_blocks(self, store):
        """Two blocks with same label prefix and near-identical content:
        consolidate should archive the one with lower retention score."""
        store.set_block(
            "ErrorPattern_2603281000_login-fail",
            "Trigger: user login\nMistake: wrong password check\nRule: validate first",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_login-fail",
            "Trigger: user login\nMistake: wrong password check\nRule: validate first",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        assert result["dedup_archived_count"] >= 1
        # Higher importance block should survive
        high = store.get_block("ErrorPattern_2603281030_login-fail")
        low = store.get_block("ErrorPattern_2603281000_login-fail")
        assert high.archived is False
        assert low.archived is True

    def test_consolidate_keeps_highest_retention_on_dedup(self, store):
        """Among duplicates, the block with highest retention score survives."""
        store.set_block(
            "Reflexion_2603281000_task-a",
            "What went well: fast\nWhat went wrong: tests\nRule: run all tests",
            scope="global",
            importance=0.3,
        )
        store.set_block(
            "Reflexion_2603281030_task-a",
            "What went well: fast\nWhat went wrong: tests\nRule: run all tests",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        survivor = store.get_block("Reflexion_2603281030_task-a")
        archived = store.get_block("Reflexion_2603281000_task-a")
        assert survivor.archived is False
        assert archived.archived is True


class TestSimilarityThresholdBehavior:
    """Tests for configurable similarity threshold."""

    def test_threshold_1_0_means_no_dedup(self, store):
        """With threshold=1.0, only exact-content duplicates would match.
        Near-duplicates should survive."""
        store.set_block(
            "ErrorPattern_2603281000_a",
            "Trigger: user login attempt\nMistake: wrong check\nRule: validate",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_a",
            "Trigger: user login attempt\nMistake: wrong check\nRule: validate input",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=1.0)
        # Both should survive because content is not EXACTLY identical
        a = store.get_block("ErrorPattern_2603281000_a")
        b = store.get_block("ErrorPattern_2603281030_a")
        assert a.archived is False
        assert b.archived is False
        assert result["dedup_archived_count"] == 0

    def test_default_threshold_is_0_8(self, store):
        """consolidate() default similarity_threshold should be 0.8."""
        import inspect

        sig = inspect.signature(store.consolidate)
        default = sig.parameters["similarity_threshold"].default
        assert default == 0.8

    def test_low_threshold_deduplicates_loosely_similar(self, store):
        """With low threshold (0.5), even loosely similar blocks get deduped."""
        store.set_block(
            "ErrorPattern_2603281000_x",
            "Trigger: user login\nMistake: wrong check",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_x",
            "Trigger: user login fails\nMistake: wrong validation logic applied",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.5)
        assert result["dedup_archived_count"] >= 1


class TestSimilarityProtectedImmunity:
    """Protected/read_only blocks must never be archived by dedup."""

    def test_read_only_blocks_never_deduped(self, store):
        """read_only blocks survive even if they are duplicates."""
        store.set_block(
            "ErrorPattern_2603281000_ro",
            "Trigger: same content for testing dedup",
            scope="global",
            importance=0.1,
            read_only=True,
        )
        store.set_block(
            "ErrorPattern_2603281030_ro",
            "Trigger: same content for testing dedup",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        ro_block = store.get_block("ErrorPattern_2603281000_ro")
        assert ro_block.archived is False

    def test_protected_tag_blocks_never_deduped(self, store):
        """Blocks with protected tags survive even if they are duplicates."""
        store.set_block(
            "ErrorPattern_2603281000_prot",
            "Trigger: same content for dedup test",
            scope="global",
            importance=0.1,
            tags=["user-preference"],
        )
        store.set_block(
            "ErrorPattern_2603281030_prot",
            "Trigger: same content for dedup test",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        prot_block = store.get_block("ErrorPattern_2603281000_prot")
        assert prot_block.archived is False


class TestLabelPrefixGrouping:
    """Blocks are only compared within the same label-prefix group."""

    def test_different_prefix_blocks_not_compared(self, store):
        """Blocks with different label prefixes should never be deduped
        against each other, even if content is identical."""
        store.set_block(
            "ErrorPattern_2603281000_same",
            "Identical content for cross-prefix test",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "Reflexion_2603281000_same",
            "Identical content for cross-prefix test",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        # Both should survive: different prefixes
        ep = store.get_block("ErrorPattern_2603281000_same")
        ref = store.get_block("Reflexion_2603281000_same")
        assert ep.archived is False
        assert ref.archived is False
        assert result["dedup_archived_count"] == 0

    def test_same_prefix_blocks_are_compared(self, store):
        """Blocks with the same label prefix ARE compared and deduped."""
        store.set_block(
            "SessionSnapshot_2603281000",
            "Session data: loaded 5 patterns, 3 prefs",
            scope="global",
            importance=0.3,
        )
        store.set_block(
            "SessionSnapshot_2603281030",
            "Session data: loaded 5 patterns, 3 prefs",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        assert result["dedup_archived_count"] >= 1
        survivor = store.get_block("SessionSnapshot_2603281030")
        archived = store.get_block("SessionSnapshot_2603281000")
        assert survivor.archived is False
        assert archived.archived is True

    def test_blocks_without_underscore_prefix_not_grouped(self, store):
        """Blocks without a recognized prefix pattern (no underscore)
        should not be grouped with each other for dedup."""
        store.set_block(
            "persona",
            "Agent behavior rules",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "project",
            "Agent behavior rules",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        # Neither should be archived: no prefix grouping
        assert store.get_block("persona").archived is False
        assert store.get_block("project").archived is False
        assert result["dedup_archived_count"] == 0


# ============================================================
# Phase 2: Grace Period & Hard Deletion
# ============================================================


class TestArchivedAtColumn:
    """Tests for archived_at column migration and recording."""

    def test_archived_at_column_exists_after_migration(self, store):
        """archived_at column exists in the schema after migration."""
        cols = [
            row[1]
            for row in store._conn.execute(
                "PRAGMA table_info(memory_blocks)"
            ).fetchall()
        ]
        assert "archived_at" in cols

    def test_archive_block_sets_archived_at(self, store):
        """archive_block() records archived_at timestamp."""
        store.set_block("arch_at", "content", scope="global")
        store.archive_block("arch_at")
        row = store._conn.execute(
            "SELECT archived_at FROM memory_blocks WHERE label = ?",
            ("arch_at",),
        ).fetchone()
        assert row["archived_at"] is not None
        assert len(row["archived_at"]) > 0

    def test_archive_block_sets_archived_at_iso_format(self, store):
        """archived_at is a valid ISO 8601 timestamp."""
        from datetime import datetime

        store.set_block("arch_iso", "content", scope="global")
        store.archive_block("arch_iso")
        row = store._conn.execute(
            "SELECT archived_at FROM memory_blocks WHERE label = ?",
            ("arch_iso",),
        ).fetchone()
        # Should not raise ValueError
        dt = datetime.fromisoformat(row["archived_at"])
        assert dt is not None

    def test_new_block_has_no_archived_at(self, store):
        """New active blocks have archived_at = NULL."""
        store.set_block("no_arch_at", "content", scope="global")
        row = store._conn.execute(
            "SELECT archived_at FROM memory_blocks WHERE label = ?",
            ("no_arch_at",),
        ).fetchone()
        assert row["archived_at"] is None


class TestPurgeExpired:
    """Tests for purge_expired method."""

    def test_purge_expired_method_exists(self, store):
        """purge_expired method exists on MemoryBlockStore."""
        assert callable(getattr(store, "purge_expired", None))

    def test_purge_deletes_expired_archived_blocks(self, store):
        """purge_expired deletes archived blocks older than grace_days."""
        from datetime import datetime, timedelta, timezone

        store.set_block("old_arch", "content", scope="global")
        # Manually set archived=1 and archived_at to 60 days ago
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "old_arch"),
        )
        store._conn.commit()

        result = store.purge_expired(grace_days=30)
        assert result["purged_count"] >= 1
        # Block should be permanently gone
        assert store.get_block("old_arch") is None

    def test_purge_respects_grace_period(self, store):
        """purge_expired does NOT delete recently-archived blocks."""
        from datetime import datetime, timedelta, timezone

        store.set_block("recent_arch", "content", scope="global")
        # Archived 5 days ago (within 30-day grace)
        recent_date = (datetime.now(timezone.utc) - timedelta(days=5)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (recent_date, "recent_arch"),
        )
        store._conn.commit()

        result = store.purge_expired(grace_days=30)
        assert result["purged_count"] == 0
        # Block still exists
        assert store.get_block("recent_arch") is not None

    def test_purge_skips_read_only_blocks(self, store):
        """purge_expired never deletes read_only blocks even if expired."""
        from datetime import datetime, timedelta, timezone

        store.set_block("ro_expired", "keep me", scope="global", read_only=True)
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "ro_expired"),
        )
        store._conn.commit()

        result = store.purge_expired(grace_days=30)
        assert result["purged_count"] == 0
        assert store.get_block("ro_expired") is not None

    def test_purge_skips_protected_tag_blocks(self, store):
        """purge_expired never deletes blocks with protected tags."""
        from datetime import datetime, timedelta, timezone

        store.set_block(
            "prot_expired",
            "keep me",
            scope="global",
            tags=["user-preference"],
        )
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "prot_expired"),
        )
        store._conn.commit()

        result = store.purge_expired(grace_days=30)
        assert result["purged_count"] == 0
        assert store.get_block("prot_expired") is not None

    def test_purge_does_not_touch_active_blocks(self, store):
        """purge_expired ignores non-archived blocks entirely."""
        store.set_block("still_active", "content", scope="global")
        result = store.purge_expired(grace_days=0)
        assert result["purged_count"] == 0
        assert store.get_block("still_active") is not None

    def test_purge_returns_stats(self, store):
        """purge_expired returns dict with purged_count."""
        result = store.purge_expired(grace_days=30)
        assert isinstance(result, dict)
        assert "purged_count" in result


class TestConsolidateWiresPurge:
    """Tests for consolidate() calling purge_expired."""

    def test_consolidate_returns_purged_count(self, store):
        """consolidate() return dict should contain purged_count."""
        result = store.consolidate(decay_threshold=0.0)
        assert "purged_count" in result

    def test_consolidate_purges_expired_blocks(self, store):
        """consolidate() should purge expired archived blocks."""
        from datetime import datetime, timedelta, timezone

        store.set_block("to_purge", "content", scope="global")
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "to_purge"),
        )
        store._conn.commit()

        store.consolidate(decay_threshold=0.0)
        # Block should be permanently deleted
        assert store.get_block("to_purge") is None


class TestPurgeGraceConfig:
    """Tests for MEMORY_PURGE_GRACE_DAYS env var."""

    def test_grace_days_reads_from_env(self, monkeypatch):
        """MEMORY_PURGE_GRACE_DAYS env var is read by _load_capacity_config."""
        monkeypatch.setenv("MEMORY_PURGE_GRACE_DAYS", "7")
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["purge_grace_days"] == 7

    def test_default_grace_days_is_30(self, monkeypatch):
        """Default MEMORY_PURGE_GRACE_DAYS is 30."""
        monkeypatch.delenv("MEMORY_PURGE_GRACE_DAYS", raising=False)
        from remem.memory_blocks import _load_capacity_config

        config = _load_capacity_config()
        assert config["purge_grace_days"] == 30


class TestStatsPurgeEligible:
    """Tests for purge-eligible count in get_stats."""

    def test_stats_includes_purge_eligible_count(self, store):
        """get_stats returns purge_eligible_count."""
        from datetime import datetime, timedelta, timezone

        store.set_block("active_stat2", "content", scope="global")
        store.set_block("old_archived", "content", scope="global")
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "old_archived"),
        )
        store._conn.commit()

        stats = store.get_stats()
        assert "purge_eligible_count" in stats
        assert stats["purge_eligible_count"] >= 1

    def test_stats_purge_eligible_excludes_protected(self, store):
        """purge_eligible_count does not count protected blocks."""
        from datetime import datetime, timedelta, timezone

        store.set_block(
            "prot_stat",
            "content",
            scope="global",
            tags=["user-preference"],
        )
        old_date = (datetime.now(timezone.utc) - timedelta(days=60)).isoformat()
        store._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (old_date, "prot_stat"),
        )
        store._conn.commit()

        stats = store.get_stats()
        assert stats["purge_eligible_count"] == 0


# ============================================================
# Phase 2b: Similarity-Merge — Content Merging
# ============================================================


class TestSimilarityMergeContentMerged:
    """Phase 2b: When duplicates are found, survivor's content is merged."""

    def test_survivor_content_contains_unique_lines_from_all_duplicates(self, store):
        """After merge, the surviving block's content includes unique info
        from the archived duplicate that wasn't in the survivor."""
        # The LOWER-retention block has extra info "Project: auth-service"
        store.set_block(
            "ErrorPattern_2603281000_merge-a",
            "Trigger: user login\nMistake: wrong check\nRule: validate\nProject: auth-service",
            scope="global",
            importance=0.5,
        )
        # The HIGHER-retention block (survivor) does NOT have "Project: auth-service"
        store.set_block(
            "ErrorPattern_2603281030_merge-a",
            "Trigger: user login\nMistake: wrong check\nRule: validate",
            scope="global",
            importance=0.7,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        survivor = store.get_block("ErrorPattern_2603281030_merge-a")
        assert survivor.archived is False
        # Survivor should now contain the extra line merged from the archived duplicate
        assert "Project: auth-service" in survivor.content
        # AND the survivor's original lines
        assert "Trigger: user login" in survivor.content

    def test_merge_deduplicates_identical_lines(self, store):
        """Merged content should not duplicate lines that appear in both blocks."""
        store.set_block(
            "ErrorPattern_2603281000_dedup-lines",
            "Line A\nLine B\nLine C",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_dedup-lines",
            "Line A\nLine B\nLine C",
            scope="global",
            importance=0.7,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        survivor = store.get_block("ErrorPattern_2603281030_dedup-lines")
        # Should not have duplicated lines
        assert survivor.content.count("Line A") == 1
        assert survivor.content.count("Line B") == 1

    def test_merge_preserves_survivor_line_order(self, store):
        """Merged content should keep the survivor's lines in their original order."""
        store.set_block(
            "Reflexion_2603281000_order",
            "Z first\nA second",
            scope="global",
            importance=0.3,
        )
        store.set_block(
            "Reflexion_2603281030_order",
            "X first\nY second",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.5)
        survivor = store.get_block("Reflexion_2603281030_order")
        lines = survivor.content.split("\n")
        # Survivor's own lines come first in their original order
        x_idx = lines.index("X first")
        y_idx = lines.index("Y second")
        assert x_idx < y_idx


class TestSimilarityMergeRelatedToLinks:
    """Phase 2b: Merged survivor should have related_to links to archived originals."""

    def test_survivor_has_merged_from_links(self, store):
        """After merge, survivor's related_to includes merged_from links
        pointing to each archived duplicate."""
        store.set_block(
            "ErrorPattern_2603281000_link-a",
            "Trigger: user login\nMistake: wrong check\nRule: validate",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_link-a",
            "Trigger: user login\nMistake: wrong check\nRule: validate",
            scope="global",
            importance=0.7,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        survivor = store.get_block("ErrorPattern_2603281030_link-a")
        archived_label = "ErrorPattern_2603281000_link-a"
        merged_labels = [
            r["label"] for r in survivor.related_to if r["relation"] == "merged_from"
        ]
        assert archived_label in merged_labels

    def test_merged_from_link_has_correct_relation(self, store):
        """Each merged_from link uses the relation type 'merged_from'."""
        store.set_block(
            "ErrorPattern_2603281000_rel-type",
            "Same content for both",
            scope="global",
            importance=0.3,
        )
        store.set_block(
            "ErrorPattern_2603281030_rel-type",
            "Same content for both",
            scope="global",
            importance=0.8,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        survivor = store.get_block("ErrorPattern_2603281030_rel-type")
        merge_rels = [r for r in survivor.related_to if r["relation"] == "merged_from"]
        assert len(merge_rels) >= 1
        assert merge_rels[0]["label"] == "ErrorPattern_2603281000_rel-type"

    def test_multiple_duplicates_all_linked(self, store):
        """When 3+ near-duplicates exist, survivor links to ALL archived ones."""
        for i in range(3):
            ts = f"260328{1000 + i * 30:04d}"
            store.set_block(
                f"ErrorPattern_{ts}_multi",
                "Trigger: same\nMistake: same\nRule: same",
                scope="global",
                importance=0.3 + i * 0.2,
            )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        # Highest importance (0.7) should survive
        survivor = store.get_block("ErrorPattern_2603281060_multi")
        merge_rels = [r for r in survivor.related_to if r["relation"] == "merged_from"]
        assert len(merge_rels) == 2  # 2 archived duplicates


class TestMergeContentFalseUsesPhase1:
    """Phase 2b: merge_content=False should use Phase 1 archive-only behavior."""

    def test_consolidate_accepts_merge_content_param(self, store):
        """consolidate() should accept a merge_content parameter."""
        import inspect

        sig = inspect.signature(store.consolidate)
        assert "merge_content" in sig.parameters

    def test_merge_content_false_does_not_merge(self, store):
        """With merge_content=False, survivor's content is unchanged (no merge)."""
        original_survivor_content = (
            "Trigger: user login\nMistake: wrong check\nRule: validate"
        )
        # The LOWER-retention block has extra info
        store.set_block(
            "ErrorPattern_2603281000_nomerge",
            "Trigger: user login\nMistake: wrong check\nRule: validate\nExtra: info",
            scope="global",
            importance=0.5,
        )
        # The HIGHER-retention block (survivor)
        store.set_block(
            "ErrorPattern_2603281030_nomerge",
            original_survivor_content,
            scope="global",
            importance=0.7,
        )
        store.consolidate(
            decay_threshold=0.0, similarity_threshold=0.8, merge_content=False
        )
        survivor = store.get_block("ErrorPattern_2603281030_nomerge")
        assert survivor.archived is False
        # Content unchanged — no merge happened
        assert survivor.content == original_survivor_content
        # Extra line from archived block should NOT be present
        assert "Extra: info" not in survivor.content

    def test_merge_content_false_no_related_to_links(self, store):
        """With merge_content=False, no merged_from links are added."""
        store.set_block(
            "ErrorPattern_2603281000_nolink",
            "Same content here",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_nolink",
            "Same content here",
            scope="global",
            importance=0.7,
        )
        store.consolidate(
            decay_threshold=0.0, similarity_threshold=0.8, merge_content=False
        )
        survivor = store.get_block("ErrorPattern_2603281030_nolink")
        merge_rels = [r for r in survivor.related_to if r["relation"] == "merged_from"]
        assert len(merge_rels) == 0

    def test_merge_content_false_still_archives_duplicates(self, store):
        """Phase 1 behavior: duplicates still get archived even without merge."""
        store.set_block(
            "ErrorPattern_2603281000_arch",
            "Same content",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_arch",
            "Same content",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(
            decay_threshold=0.0, similarity_threshold=0.8, merge_content=False
        )
        assert result["dedup_archived_count"] >= 1
        low = store.get_block("ErrorPattern_2603281000_arch")
        assert low.archived is True

    def test_merge_content_default_is_true(self, store):
        """merge_content default is True."""
        import inspect

        sig = inspect.signature(store.consolidate)
        assert sig.parameters["merge_content"].default is True


class TestMergeFailureFallback:
    """Phase 2b: If merge fails, gracefully fall back to Phase 1 archive-only."""

    def test_merge_exception_falls_back_to_archive(self, store, monkeypatch):
        """If _merge_into_survivor raises, duplicate is still archived."""
        store.set_block(
            "ErrorPattern_2603281000_exc",
            "Same content for test",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_exc",
            "Same content for test",
            scope="global",
            importance=0.7,
        )

        # Monkey-patch _merge_into_survivor to raise
        def _failing_merge(*args, **kwargs):
            raise RuntimeError("Simulated merge failure")

        monkeypatch.setattr(store, "_merge_into_survivor", _failing_merge)
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        # Duplicate should still be archived (Phase 1 fallback)
        low = store.get_block("ErrorPattern_2603281000_exc")
        assert low.archived is True
        assert result["dedup_archived_count"] >= 1


class TestMergeProtectedImmunity:
    """Phase 2b: Protected/read_only blocks are never merged or archived."""

    def test_read_only_blocks_not_merged(self, store):
        """read_only blocks are completely skipped during merge."""
        store.set_block(
            "ErrorPattern_2603281000_ro-merge",
            "Content with extra info",
            scope="global",
            importance=0.1,
            read_only=True,
        )
        store.set_block(
            "ErrorPattern_2603281030_ro-merge",
            "Content with extra info",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        ro_block = store.get_block("ErrorPattern_2603281000_ro-merge")
        assert ro_block.archived is False

    def test_protected_tag_blocks_not_merged(self, store):
        """Blocks with protected tags are never merged or archived."""
        store.set_block(
            "ErrorPattern_2603281000_prot-merge",
            "Trigger: same\nMistake: same",
            scope="global",
            importance=0.1,
            tags=["user-preference"],
        )
        store.set_block(
            "ErrorPattern_2603281030_prot-merge",
            "Trigger: same\nMistake: same",
            scope="global",
            importance=0.9,
        )
        store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        prot_block = store.get_block("ErrorPattern_2603281000_prot-merge")
        assert prot_block.archived is False


class TestConsolidateReturnsMergeStats:
    """Phase 2b: consolidate() returns merge statistics."""

    def test_consolidate_returns_merge_count(self, store):
        """consolidate() return dict includes merge_count."""
        store.set_block(
            "ErrorPattern_2603281000_stats",
            "Same content for stats",
            scope="global",
            importance=0.5,
        )
        store.set_block(
            "ErrorPattern_2603281030_stats",
            "Same content for stats",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        assert "merge_count" in result
        assert result["merge_count"] >= 1


class TestSimilarityDedupAlreadyArchivedSkipped:
    """Already-archived blocks should be skipped during dedup."""

    def test_already_archived_blocks_not_considered_for_dedup(self, store):
        """Blocks that are already archived should not be part of dedup."""
        store.set_block(
            "ErrorPattern_2603281000_skip",
            "Same content here",
            scope="global",
            importance=0.5,
        )
        store.archive_block("ErrorPattern_2603281000_skip")
        store.set_block(
            "ErrorPattern_2603281030_skip",
            "Same content here",
            scope="global",
            importance=0.7,
        )
        result = store.consolidate(decay_threshold=0.0, similarity_threshold=0.8)
        # The active block should NOT be archived (no active duplicate)
        active = store.get_block("ErrorPattern_2603281030_skip")
        assert active.archived is False
        assert result["dedup_archived_count"] == 0


# ============================================================
# Relationship Graph (related_to) Tests
# ============================================================


class TestRelatedToField:
    """Tests for the related_to field on MemoryBlock and MemoryBlockStore."""

    def test_memory_block_has_related_to_field(self):
        """MemoryBlock dataclass has a related_to field defaulting to empty list."""
        block = MemoryBlock(
            label="test", description="desc", content="body", scope="global"
        )
        assert hasattr(block, "related_to")
        assert block.related_to == []

    def test_set_block_with_relations(self, store):
        """set_block accepts related_to parameter and stores it."""
        relations = [
            {"label": "other_block", "relation": "derived_from"},
            {"label": "another", "relation": "relates_to"},
        ]
        block = store.set_block(
            "with_rels", "content", scope="global", related_to=relations
        )
        assert block.related_to == relations

    def test_set_block_relations_persist_in_db(self, store):
        """related_to is stored in DB and returned on get."""
        relations = [{"label": "target", "relation": "supersedes"}]
        store.set_block("persist_rels", "data", scope="global", related_to=relations)
        block = store.get_block("persist_rels")
        assert block is not None
        assert block.related_to == relations

    def test_set_block_default_related_to_is_empty(self, store):
        """New block without related_to defaults to empty list."""
        block = store.set_block("no_rels", "content", scope="global")
        assert block.related_to == []

    def test_set_block_null_related_to_stays_empty(self, store):
        """Explicitly passing None for related_to results in empty list."""
        block = store.set_block("null_rels", "content", scope="global", related_to=None)
        assert block.related_to == []

    def test_get_block_returns_related_to(self, store):
        """get_block returns related_to field."""
        relations = [{"label": "dep", "relation": "caused_by"}]
        store.set_block("get_rels", "content", scope="global", related_to=relations)
        block = store.get_block("get_rels")
        assert block.related_to == relations

    def test_list_blocks_returns_related_to(self, store):
        """list_blocks returns blocks with related_to field populated."""
        relations = [{"label": "peer", "relation": "relates_to"}]
        store.set_block("list_rels", "content", scope="global", related_to=relations)
        blocks = store.list_blocks()
        block = next(b for b in blocks if b.label == "list_rels")
        assert block.related_to == relations

    def test_set_block_preserves_related_to_on_update(self, store):
        """Re-setting a block without related_to preserves existing relations."""
        relations = [{"label": "keep_me", "relation": "derived_from"}]
        store.set_block("preserve_rels", "v1", scope="global", related_to=relations)
        # Re-set without related_to
        store.set_block("preserve_rels", "v2", scope="global")
        block = store.get_block("preserve_rels")
        assert block.content == "v2"
        assert block.related_to == relations

    def test_set_block_overwrites_related_to(self, store):
        """Explicitly passing new related_to on update replaces old relations."""
        old_rels = [{"label": "old", "relation": "relates_to"}]
        new_rels = [{"label": "new", "relation": "supersedes"}]
        store.set_block("overwrite_rels", "v1", scope="global", related_to=old_rels)
        store.set_block("overwrite_rels", "v2", scope="global", related_to=new_rels)
        block = store.get_block("overwrite_rels")
        assert block.related_to == new_rels


class TestRelatedToMigration:
    """Tests for schema migration adding the related_to column."""

    def test_migration_adds_related_to_column(self, tmp_path):
        """Opening a store on an existing DB adds the related_to column."""
        db_path = str(tmp_path / "migrate.sqlite")
        # Create store (creates schema with related_to)
        s1 = MemoryBlockStore(db_path=db_path)
        s1.set_block("before_migration", "content", scope="global")
        s1.close()

        # Re-open — migration should be idempotent
        s2 = MemoryBlockStore(db_path=db_path)
        block = s2.get_block("before_migration")
        assert block is not None
        assert block.related_to == []
        s2.close()


class TestGetRelated:
    """Tests for the get_related method (1-hop expansion)."""

    def test_get_related_method_exists(self, store):
        """get_related method exists on MemoryBlockStore."""
        assert callable(getattr(store, "get_related", None))

    def test_get_related_returns_connected_blocks(self, store):
        """get_related returns blocks that reference or are referenced by the label."""
        # A -> B (A relates_to B)
        store.set_block(
            "node_a",
            "content A",
            scope="global",
            related_to=[{"label": "node_b", "relation": "relates_to"}],
        )
        store.set_block("node_b", "content B", scope="global")

        related = store.get_related("node_a")
        labels = [r["label"] for r in related]
        assert "node_b" in labels

    def test_get_related_returns_reverse_references(self, store):
        """get_related returns blocks that reference the given label (reverse edges)."""
        # A -> B (A derived_from B), query B should find A
        store.set_block(
            "child",
            "derived content",
            scope="global",
            related_to=[{"label": "parent", "relation": "derived_from"}],
        )
        store.set_block("parent", "original content", scope="global")

        related = store.get_related("parent")
        labels = [r["label"] for r in related]
        assert "child" in labels

    def test_get_related_bidirectional(self, store):
        """get_related finds both forward and reverse edges."""
        store.set_block(
            "center",
            "center node",
            scope="global",
            related_to=[{"label": "forward_target", "relation": "relates_to"}],
        )
        store.set_block(
            "reverse_source",
            "points to center",
            scope="global",
            related_to=[{"label": "center", "relation": "caused_by"}],
        )
        store.set_block("forward_target", "target", scope="global")

        related = store.get_related("center")
        labels = [r["label"] for r in related]
        assert "forward_target" in labels
        assert "reverse_source" in labels

    def test_get_related_empty_when_no_relations(self, store):
        """get_related returns empty list for block with no relations."""
        store.set_block("isolated", "alone", scope="global")
        related = store.get_related("isolated")
        assert related == []

    def test_get_related_nonexistent_label_raises(self, store):
        """get_related raises ValueError for nonexistent label."""
        with pytest.raises(ValueError, match="not found"):
            store.get_related("nonexistent_block")

    def test_get_related_includes_relation_type(self, store):
        """get_related results include the relation type."""
        store.set_block(
            "src",
            "source",
            scope="global",
            related_to=[{"label": "dst", "relation": "supersedes"}],
        )
        store.set_block("dst", "destination", scope="global")

        related = store.get_related("src")
        entry = next(r for r in related if r["label"] == "dst")
        assert entry["relation"] == "supersedes"

    def test_get_related_reverse_includes_relation_type(self, store):
        """Reverse edges include the original relation type and direction marker."""
        store.set_block(
            "from_node",
            "source",
            scope="global",
            related_to=[{"label": "to_node", "relation": "derived_from"}],
        )
        store.set_block("to_node", "target", scope="global")

        related = store.get_related("to_node")
        entry = next(r for r in related if r["label"] == "from_node")
        assert "relation" in entry
        assert entry["direction"] == "incoming"


# ============================================================
# Phase 3: Pinned Resurrection from Archive
# ============================================================


class TestUnarchiveBlock:
    """Tests for unarchive_block method on MemoryBlockStore."""

    def test_unarchive_block_method_exists(self, store):
        """unarchive_block method exists on MemoryBlockStore."""
        assert callable(getattr(store, "unarchive_block", None))

    def test_unarchive_restores_archived_block(self, store):
        """unarchive_block sets archived=False on a previously archived block."""
        store.set_block("resurrect", "content", scope="global")
        store.archive_block("resurrect")
        block = store.get_block("resurrect")
        assert block.archived is True

        result = store.unarchive_block("resurrect")
        assert result is not None
        assert result.archived is False
        # Verify in DB
        reloaded = store.get_block("resurrect")
        assert reloaded.archived is False

    def test_unarchive_clears_archived_at(self, store):
        """unarchive_block clears the archived_at timestamp."""
        store.set_block("clear_at", "content", scope="global")
        store.archive_block("clear_at")
        row = store._conn.execute(
            "SELECT archived_at FROM memory_blocks WHERE label = ?",
            ("clear_at",),
        ).fetchone()
        assert row["archived_at"] is not None

        store.unarchive_block("clear_at")
        row = store._conn.execute(
            "SELECT archived_at FROM memory_blocks WHERE label = ?",
            ("clear_at",),
        ).fetchone()
        assert row["archived_at"] is None

    def test_unarchive_resets_last_accessed_to_now(self, store):
        """unarchive_block resets last_accessed to current time (fresh retention start)."""
        from datetime import datetime, timezone

        store.set_block("reset_access", "content", scope="global")
        store.archive_block("reset_access")
        before = datetime.now(timezone.utc)

        result = store.unarchive_block("reset_access")
        assert result.last_accessed is not None
        accessed_dt = datetime.fromisoformat(result.last_accessed)
        if accessed_dt.tzinfo is None:
            accessed_dt = accessed_dt.replace(tzinfo=timezone.utc)
        # last_accessed should be very recent (within 2 seconds)
        assert (accessed_dt - before).total_seconds() < 2.0

    def test_unarchive_nonexistent_returns_none(self, store):
        """unarchive_block returns None for a label that does not exist."""
        result = store.unarchive_block("ghost_block")
        assert result is None

    def test_unarchive_active_block_returns_none(self, store):
        """unarchive_block returns None for a block that is already active."""
        store.set_block("already_active", "content", scope="global")
        result = store.unarchive_block("already_active")
        assert result is None

    def test_unarchive_protected_archived_block(self, store):
        """Protected blocks that were manually archived can be unarchived."""
        store.set_block(
            "pinned_arch",
            "pinned content",
            scope="global",
            tags=["pinned"],
        )
        store.archive_block("pinned_arch")
        block = store.get_block("pinned_arch")
        assert block.archived is True

        result = store.unarchive_block("pinned_arch")
        assert result is not None
        assert result.archived is False
        assert "pinned" in result.tags


# ============================================================
# Learning Loop Reinforcement: touch_block, auto-escalation,
# retention consistency
# ============================================================


class TestTouchBlock:
    """Tests for touch_block lightweight access method."""

    def test_touch_block_method_exists(self, store):
        """touch_block method exists on MemoryBlockStore."""
        assert callable(getattr(store, "touch_block", None))

    def test_touch_block_increments_frequency(self, store):
        """touch_block increments frequency by 1."""
        store.set_block("touch_freq", "content", scope="global")
        store.touch_block("touch_freq")
        block = store.get_block("touch_freq")
        assert block.frequency == 1

    def test_touch_block_updates_last_accessed(self, store):
        """touch_block updates last_accessed timestamp."""
        store.set_block("touch_ts", "content", scope="global")
        store.touch_block("touch_ts")
        block = store.get_block("touch_ts")
        assert block.last_accessed is not None

    def test_touch_block_multiple_times(self, store):
        """Multiple touch_block calls accumulate frequency."""
        store.set_block("touch_multi", "content", scope="global")
        for _ in range(5):
            store.touch_block("touch_multi")
        block = store.get_block("touch_multi")
        assert block.frequency == 5

    def test_touch_block_does_not_modify_content(self, store):
        """touch_block does not change content or other fields."""
        store.set_block(
            "touch_content", "original content", scope="global", importance=0.7
        )
        store.touch_block("touch_content")
        block = store.get_block("touch_content")
        assert block.content == "original content"
        assert block.importance == 0.7

    def test_touch_block_nonexistent_label_is_noop(self, store):
        """touch_block on a nonexistent label does not raise (noop)."""
        # Should not raise — just silently do nothing
        store.touch_block("nonexistent_touch")


class TestImportanceAutoEscalation:
    """Tests for automatic importance escalation at frequency thresholds."""

    def test_importance_escalates_at_threshold_10(self, store):
        """When frequency reaches 10, importance auto-bumps by +0.05."""
        store.set_block("esc_10", "content", scope="global", importance=0.5)
        for _ in range(10):
            store.increment_frequency("esc_10")
        block = store.get_block("esc_10")
        assert block.importance == pytest.approx(0.55, abs=0.001)

    def test_importance_escalates_at_threshold_25(self, store):
        """When frequency reaches 25, importance has bumped twice (+0.10 total)."""
        store.set_block("esc_25", "content", scope="global", importance=0.5)
        for _ in range(25):
            store.increment_frequency("esc_25")
        block = store.get_block("esc_25")
        assert block.importance == pytest.approx(0.60, abs=0.001)

    def test_importance_escalates_at_threshold_50(self, store):
        """When frequency reaches 50, importance has bumped three times (+0.15 total)."""
        store.set_block("esc_50", "content", scope="global", importance=0.5)
        for _ in range(50):
            store.increment_frequency("esc_50")
        block = store.get_block("esc_50")
        assert block.importance == pytest.approx(0.65, abs=0.001)

    def test_importance_never_exceeds_cap(self, store):
        """Importance auto-escalation is capped at 0.95."""
        store.set_block("esc_cap", "content", scope="global", importance=0.92)
        for _ in range(50):
            store.increment_frequency("esc_cap")
        block = store.get_block("esc_cap")
        assert block.importance <= 0.95

    def test_importance_never_lowered(self, store):
        """Auto-escalation never decreases importance."""
        store.set_block("esc_no_lower", "content", scope="global", importance=0.8)
        for _ in range(10):
            store.increment_frequency("esc_no_lower")
        block = store.get_block("esc_no_lower")
        assert block.importance >= 0.8

    def test_importance_escalation_idempotent_within_threshold(self, store):
        """Crossing the same threshold multiple times (e.g., freq 10→11) only bumps once."""
        store.set_block("esc_idem", "content", scope="global", importance=0.5)
        # Increment to 10 (crosses threshold)
        for _ in range(10):
            store.increment_frequency("esc_idem")
        block = store.get_block("esc_idem")
        imp_at_10 = block.importance
        # Increment to 11 (still between 10 and 25, no new threshold)
        store.increment_frequency("esc_idem")
        block = store.get_block("esc_idem")
        assert block.importance == imp_at_10

    def test_importance_escalation_with_high_starting_importance(self, store):
        """Starting at 0.91 and crossing threshold 10: capped at 0.95."""
        store.set_block("esc_high", "content", scope="global", importance=0.91)
        for _ in range(10):
            store.increment_frequency("esc_high")
        block = store.get_block("esc_high")
        assert block.importance <= 0.95
        assert block.importance >= 0.91


class TestRetentionScoreLastAccessedConsistency:
    """Retention score must consistently use last_accessed when available."""

    def test_retention_score_uses_last_accessed(self, store):
        """_retention_score_for_row uses last_accessed over created_at."""
        from datetime import datetime, timedelta, timezone

        old_date = (datetime.now(timezone.utc) - timedelta(days=100)).isoformat()
        now = datetime.now(timezone.utc).isoformat()
        store._conn.execute(
            "INSERT INTO memory_blocks "
            '(label, content, description, scope, tags, "limit", '
            "read_only, created_at, updated_at, importance, frequency, "
            "last_accessed, archived) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (
                "ret_la_test",
                "content",
                "",
                "global",
                "[]",
                5000,
                0,
                old_date,
                old_date,
                0.5,
                0,
                now,
                0,
            ),
        )
        store._conn.commit()
        score = store.compute_retention_score("ret_la_test")
        # With last_accessed=now: score ≈ 0.5 (age≈0)
        # With created_at only: score ≈ 0.5 * exp(-3) ≈ 0.025
        assert score > 0.4


# ============================================================
# Project Scoping: include_global parameter
# ============================================================


class TestListBlocksIncludeGlobal:
    """Tests for list_blocks with include_global parameter."""

    def test_list_blocks_with_project_filter_excludes_global(self, store):
        """list_blocks(project='proj1') returns only proj1 blocks, not global."""
        store.set_block("p1", "content", scope="global", project="proj1")
        store.set_block("p2", "content", scope="global", project="proj2")
        store.set_block("g1", "content", scope="global", project=None)
        blocks = store.list_blocks(project="proj1")
        labels = [b.label for b in blocks]
        assert "p1" in labels
        assert "p2" not in labels
        assert "g1" not in labels

    def test_list_blocks_with_include_global_returns_both(self, store):
        """list_blocks(project='proj1', include_global=True) returns proj1 + global."""
        store.set_block("p1", "content", scope="global", project="proj1")
        store.set_block("p2", "content", scope="global", project="proj2")
        store.set_block("g1", "content", scope="global", project=None)
        blocks = store.list_blocks(project="proj1", include_global=True)
        labels = [b.label for b in blocks]
        assert "p1" in labels
        assert "g1" in labels
        assert "p2" not in labels

    def test_list_blocks_no_project_returns_all(self, store):
        """list_blocks() without project returns everything (backward compat)."""
        store.set_block("p1", "content", scope="global", project="proj1")
        store.set_block("g1", "content", scope="global", project=None)
        blocks = store.list_blocks()
        labels = [b.label for b in blocks]
        assert "p1" in labels
        assert "g1" in labels


class TestListWithDecayIncludeGlobal:
    """Tests for list_with_decay with include_global parameter."""

    def test_list_with_decay_include_global(self, store):
        """list_with_decay(project='proj1', include_global=True) returns proj1 + global."""
        store.set_block(
            "dp1", "content", scope="global", project="proj1", importance=0.5
        )
        store.set_block(
            "dp2", "content", scope="global", project="proj2", importance=0.5
        )
        store.set_block("dg1", "content", scope="global", project=None, importance=0.5)
        blocks = store.list_with_decay(project="proj1", include_global=True)
        labels = [b.label for b in blocks]
        assert "dp1" in labels
        assert "dg1" in labels
        assert "dp2" not in labels
