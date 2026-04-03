# tests/test_dual_purpose.py
"""G2: Dual-purpose MCP memory system — memory_type, durability,
recall packs, handoff, distill, promote, event-log exclusion."""

import os
import tempfile

import pytest
from remem.memory_blocks import MemoryBlock, MemoryBlockStore


# ============================================================
# Fixtures
# ============================================================


@pytest.fixture
def store(tmp_path):
    db_path = str(tmp_path / "memory.sqlite")
    s = MemoryBlockStore(db_path=db_path)
    yield s
    s.close()


# ============================================================
# 1. Types: MEMORY_TYPES and DURABILITY_LEVELS constants
# ============================================================


class TestMemoryTypeConstants:
    """Verify MEMORY_TYPES and DURABILITY_LEVELS exist in types.py."""

    def test_memory_types_constant_exists(self):
        from remem.types import MEMORY_TYPES

        assert isinstance(MEMORY_TYPES, (set, frozenset, tuple, list))

    def test_memory_types_contains_required_values(self):
        from remem.types import MEMORY_TYPES

        required = {
            "error-pattern",
            "reflexion",
            "session-snapshot",
            "user-preference",
            "analysis",
            "handoff",
            "event-log",
            "general",
        }
        for t in required:
            assert t in MEMORY_TYPES, f"Missing memory type: {t}"

    def test_durability_levels_constant_exists(self):
        from remem.types import DURABILITY_LEVELS

        assert isinstance(DURABILITY_LEVELS, (set, frozenset, tuple, list))

    def test_durability_levels_contains_required_values(self):
        from remem.types import DURABILITY_LEVELS

        required = {"transient", "candidate", "durable"}
        for d in required:
            assert d in DURABILITY_LEVELS, f"Missing durability level: {d}"


# ============================================================
# 2. Schema migration: memory_type and durability columns
# ============================================================


class TestSchemaMigrationNewColumns:
    """Verify migration adds memory_type and durability columns."""

    def test_memory_type_column_exists(self, store):
        cols = [
            row[1]
            for row in store._conn.execute(
                "PRAGMA table_info(memory_blocks)"
            ).fetchall()
        ]
        assert "memory_type" in cols

    def test_durability_column_exists(self, store):
        cols = [
            row[1]
            for row in store._conn.execute(
                "PRAGMA table_info(memory_blocks)"
            ).fetchall()
        ]
        assert "durability" in cols

    def test_migration_idempotent(self, tmp_path):
        """Opening store twice doesn't fail on duplicate column add."""
        db_path = str(tmp_path / "migrate.sqlite")
        s1 = MemoryBlockStore(db_path=db_path)
        s1.set_block("before", "content", scope="global")
        s1.close()
        s2 = MemoryBlockStore(db_path=db_path)
        block = s2.get_block("before")
        assert block is not None
        s2.close()


# ============================================================
# 3. MemoryBlock dataclass extension
# ============================================================


class TestMemoryBlockExtension:
    """Verify MemoryBlock has memory_type and durability fields."""

    def test_memory_block_has_memory_type(self):
        block = MemoryBlock(label="test", description="d", content="c", scope="global")
        assert hasattr(block, "memory_type")
        assert block.memory_type == "general"

    def test_memory_block_has_durability(self):
        block = MemoryBlock(label="test", description="d", content="c", scope="global")
        assert hasattr(block, "durability")
        assert block.durability == "transient"


# ============================================================
# 4. Memory type inference
# ============================================================


class TestMemoryTypeInference:
    """Verify memory_type is inferred from label prefix / tags when not explicit."""

    def test_infer_error_pattern_from_label(self, store):
        block = store.set_block(
            "ErrorPattern_2604021000_login", "content", scope="global"
        )
        assert block.memory_type == "error-pattern"

    def test_infer_reflexion_from_label(self, store):
        block = store.set_block("Reflexion_2604021000_task", "content", scope="global")
        assert block.memory_type == "reflexion"

    def test_infer_session_snapshot_from_label(self, store):
        block = store.set_block("SessionSnapshot_latest", "content", scope="global")
        assert block.memory_type == "session-snapshot"

    def test_infer_user_preference_from_label_userpref(self, store):
        block = store.set_block("UserPref_dark_mode", "content", scope="global")
        assert block.memory_type == "user-preference"

    def test_infer_user_preference_from_label_userpreference(self, store):
        block = store.set_block("UserPreference_theme", "content", scope="global")
        assert block.memory_type == "user-preference"

    def test_infer_event_log_from_tags(self, store):
        block = store.set_block(
            "EventLog_2604021000_task",
            "content",
            scope="global",
            tags=["event-log", "pdca"],
        )
        assert block.memory_type == "event-log"

    def test_default_to_general(self, store):
        block = store.set_block("some_block", "content", scope="global")
        assert block.memory_type == "general"

    def test_explicit_memory_type_overrides_inference(self, store):
        block = store.set_block(
            "ErrorPattern_2604021000_custom",
            "content",
            scope="global",
            memory_type="analysis",
        )
        assert block.memory_type == "analysis"


# ============================================================
# 5. Explicit memory_type and durability persistence
# ============================================================


class TestExplicitMemoryTypeDurability:
    """Verify explicit memory_type and durability are stored and returned."""

    def test_set_block_with_explicit_memory_type(self, store):
        block = store.set_block(
            "typed", "content", scope="global", memory_type="analysis"
        )
        assert block.memory_type == "analysis"
        reloaded = store.get_block("typed")
        assert reloaded.memory_type == "analysis"

    def test_set_block_with_explicit_durability(self, store):
        block = store.set_block(
            "durable_block", "content", scope="global", durability="durable"
        )
        assert block.durability == "durable"
        reloaded = store.get_block("durable_block")
        assert reloaded.durability == "durable"

    def test_analysis_type_defaults_to_candidate_durability(self, store):
        """When memory_type=analysis and durability not set, default to candidate."""
        block = store.set_block(
            "analysis_block", "content", scope="global", memory_type="analysis"
        )
        assert block.durability == "candidate"

    def test_analysis_type_defaults_to_higher_importance(self, store):
        """When memory_type=analysis and importance not set, default to 0.7."""
        block = store.set_block(
            "analysis_imp", "content", scope="global", memory_type="analysis"
        )
        assert block.importance >= 0.7

    def test_non_analysis_defaults_to_transient(self, store):
        """Non-analysis types default to transient durability."""
        block = store.set_block("normal", "content", scope="global")
        assert block.durability == "transient"

    def test_preserves_memory_type_on_update(self, store):
        """Re-setting a block without memory_type preserves existing."""
        store.set_block("keep_type", "v1", scope="global", memory_type="reflexion")
        store.set_block("keep_type", "v2", scope="global")
        block = store.get_block("keep_type")
        assert block.content == "v2"
        assert block.memory_type == "reflexion"


# ============================================================
# 6. Event-log exclusion: list and search
# ============================================================


class TestEventLogExclusion:
    """Event-log blocks excluded by default from list/search."""

    def test_list_blocks_excludes_event_logs_by_default(self, store):
        store.set_block("active_block", "content", scope="global")
        store.set_block(
            "EventLog_2604021000_task",
            "log data",
            scope="global",
            tags=["event-log"],
        )
        blocks = store.list_blocks()
        labels = [b.label for b in blocks]
        assert "active_block" in labels
        assert "EventLog_2604021000_task" not in labels

    def test_list_blocks_includes_event_logs_when_opt_in(self, store):
        store.set_block("active_block", "content", scope="global")
        store.set_block(
            "EventLog_2604021000_task",
            "log data",
            scope="global",
            tags=["event-log"],
        )
        blocks = store.list_blocks(include_event_logs=True)
        labels = [b.label for b in blocks]
        assert "active_block" in labels
        assert "EventLog_2604021000_task" in labels

    def test_list_blocks_includes_event_logs_by_memory_type_filter(self, store):
        store.set_block(
            "EventLog_2604021000_task",
            "log data",
            scope="global",
            tags=["event-log"],
        )
        blocks = store.list_blocks(memory_type="event-log")
        labels = [b.label for b in blocks]
        assert "EventLog_2604021000_task" in labels

    def test_list_with_decay_excludes_event_logs_by_default(self, store):
        store.set_block("active_decay", "content", scope="global")
        store.set_block(
            "EventLog_2604021000_decay",
            "log data",
            scope="global",
            tags=["event-log"],
        )
        blocks = store.list_with_decay(scope="all")
        labels = [b.label for b in blocks]
        assert "active_decay" in labels
        assert "EventLog_2604021000_decay" not in labels


# ============================================================
# 7. Filtering by memory_type and exclude_types
# ============================================================


class TestMemoryTypeFiltering:
    """Verify list/search support memory_type and exclude_types params."""

    def test_list_blocks_filter_by_memory_type(self, store):
        store.set_block(
            "ErrorPattern_2604021000_a",
            "err",
            scope="global",
        )
        store.set_block("normal_b", "norm", scope="global")
        blocks = store.list_blocks(memory_type="error-pattern")
        assert all(b.memory_type == "error-pattern" for b in blocks)

    def test_list_blocks_exclude_types(self, store):
        store.set_block(
            "ErrorPattern_2604021000_a",
            "err",
            scope="global",
        )
        store.set_block("normal_b", "norm", scope="global")
        blocks = store.list_blocks(exclude_types=["error-pattern"])
        labels = [b.label for b in blocks]
        assert "normal_b" in labels
        assert "ErrorPattern_2604021000_a" not in labels

    def test_list_with_decay_filter_by_memory_type(self, store):
        store.set_block(
            "Reflexion_2604021000_a",
            "refl",
            scope="global",
        )
        store.set_block("normal_c", "norm", scope="global")
        blocks = store.list_with_decay(scope="all", memory_type="reflexion")
        assert all(b.memory_type == "reflexion" for b in blocks)


# ============================================================
# 8. Recall pack helper
# ============================================================


class TestRecallPack:
    """Verify recall_pack store-level helper."""

    def test_recall_pack_method_exists(self, store):
        assert callable(getattr(store, "recall_pack", None))

    def test_recall_pack_session_start(self, store):
        """session_start trigger returns structured sections."""
        store.set_block(
            "SessionSnapshot_latest",
            "snapshot data",
            scope="global",
        )
        store.set_block(
            "ErrorPattern_2604021000_a",
            "error pattern",
            scope="global",
            importance=0.7,
        )
        store.set_block(
            "UserPref_theme",
            "dark mode",
            scope="global",
        )
        store.set_block(
            "Reflexion_2604021000_task",
            "reflexion data",
            scope="global",
        )
        result = store.recall_pack("session_start")
        assert isinstance(result, dict)
        assert "snapshots" in result or "session-snapshot" in str(result).lower()
        assert "error-pattern" in str(result).lower() or "error_patterns" in result

    def test_recall_pack_before_task(self, store):
        """before_task trigger returns error-patterns + analysis."""
        store.set_block(
            "ErrorPattern_2604021000_a",
            "error",
            scope="global",
            importance=0.7,
        )
        result = store.recall_pack("before_task")
        assert isinstance(result, dict)

    def test_recall_pack_excludes_event_logs_by_default(self, store):
        store.set_block(
            "EventLog_2604021000_task",
            "log",
            scope="global",
            tags=["event-log"],
        )
        store.set_block(
            "ErrorPattern_2604021000_a",
            "error",
            scope="global",
        )
        result = store.recall_pack("session_start")
        # Flatten all values to check no event-log blocks
        all_labels = []
        for section_blocks in result.values():
            if isinstance(section_blocks, list):
                for b in section_blocks:
                    if hasattr(b, "label"):
                        all_labels.append(b.label)
        assert "EventLog_2604021000_task" not in all_labels

    def test_recall_pack_includes_event_logs_when_opt_in(self, store):
        store.set_block(
            "EventLog_2604021000_task",
            "log",
            scope="global",
            tags=["event-log"],
        )
        result = store.recall_pack("session_start", include_event_logs=True)
        all_labels = []
        for section_blocks in result.values():
            if isinstance(section_blocks, list):
                for b in section_blocks:
                    if hasattr(b, "label"):
                        all_labels.append(b.label)
        assert "EventLog_2604021000_task" in all_labels

    def test_recall_pack_on_failure(self, store):
        """on_failure trigger returns broader recall."""
        store.set_block(
            "ErrorPattern_2604021000_a",
            "err",
            scope="global",
            importance=0.7,
        )
        store.set_block(
            "Reflexion_2604021000_a",
            "refl",
            scope="global",
        )
        result = store.recall_pack("on_failure")
        assert isinstance(result, dict)

    def test_recall_pack_before_delegate(self, store):
        """before_delegate trigger returns handoff-relevant blocks."""
        store.set_block(
            "SessionSnapshot_latest",
            "snap",
            scope="global",
        )
        result = store.recall_pack("before_delegate")
        assert isinstance(result, dict)


# ============================================================
# 9. Promotion support
# ============================================================


class TestPromoteBlock:
    """Verify promote_block store method."""

    def test_promote_block_method_exists(self, store):
        assert callable(getattr(store, "promote_block", None))

    def test_promote_to_candidate(self, store):
        store.set_block("promote_me", "content", scope="global")
        store.promote_block("promote_me", "candidate")
        block = store.get_block("promote_me")
        assert block.durability == "candidate"

    def test_promote_to_durable(self, store):
        store.set_block("promote_dur", "content", scope="global")
        store.promote_block("promote_dur", "durable")
        block = store.get_block("promote_dur")
        assert block.durability == "durable"

    def test_promote_nonexistent_raises(self, store):
        with pytest.raises(ValueError, match="not found"):
            store.promote_block("ghost", "durable")

    def test_durable_blocks_protected_from_auto_archival(self, store):
        """Durable blocks should be protected from auto-archival in consolidate."""
        store.set_block(
            "durable_safe",
            "content",
            scope="global",
            importance=0.001,
            durability="durable",
        )
        store.consolidate(decay_threshold=999.0)
        block = store.get_block("durable_safe")
        assert block.archived is False


# ============================================================
# 10. Backward compatibility
# ============================================================


class TestBackwardCompatibility:
    """Existing flows work unchanged when new params are absent."""

    def test_set_block_without_new_params(self, store):
        block = store.set_block("compat", "content", scope="global")
        assert block.memory_type == "general"
        assert block.durability == "transient"
        assert block.label == "compat"
        assert block.content == "content"

    def test_existing_list_blocks_unchanged(self, store):
        store.set_block("a", "c", scope="global")
        store.set_block("b", "c", scope="global")
        blocks = store.list_blocks()
        assert len(blocks) == 2

    def test_existing_search_returns_results(self, store):
        """list_with_decay still works with no memory_type filter."""
        store.set_block("x", "content", scope="global", importance=0.5)
        blocks = store.list_with_decay(scope="all")
        assert len(blocks) >= 1


# ============================================================
# 11. Server: recall action
# ============================================================


class TestServerRecallAction:
    """Verify memory(action='recall') server endpoint."""

    @pytest.mark.asyncio
    async def test_recall_action_exists(self):
        import remem.server as srv

        result = await srv.memory(action="recall")
        assert "invalid action" not in result.lower()

    @pytest.mark.asyncio
    async def test_recall_session_start(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "ErrorPattern_2604021000_a",
                "error",
                scope="global",
                importance=0.7,
            )
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="recall",
                    query="session_start",
                )
                assert "error" in result.lower() or "ErrorPattern" in result
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 12. Server: handoff action
# ============================================================


class TestServerHandoffAction:
    """Verify memory(action='handoff') server endpoint."""

    @pytest.mark.asyncio
    async def test_handoff_action_exists(self):
        import remem.server as srv

        result = await srv.memory(action="handoff")
        assert "invalid action" not in result.lower()

    @pytest.mark.asyncio
    async def test_handoff_creates_handoff_block(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="handoff",
                    label="handoff_dev_to_qa",
                    content="Task complete, needs QA review",
                )
                assert "handoff" in result.lower() or "Saved" in result
                block = store.get_block("handoff_dev_to_qa")
                assert block is not None
                assert block.memory_type == "handoff"
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid

    @pytest.mark.asyncio
    async def test_handoff_stores_related_blocks(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("source_block", "source data", scope="global")
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="handoff",
                    label="handoff_with_refs",
                    content="Handoff content",
                    related_to=[{"label": "source_block", "relation": "references"}],
                )
                block = store.get_block("handoff_with_refs")
                assert block is not None
                assert len(block.related_to) >= 1
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 13. Server: distill action
# ============================================================


class TestServerDistillAction:
    """Verify memory(action='distill') server endpoint."""

    @pytest.mark.asyncio
    async def test_distill_action_exists(self):
        import remem.server as srv

        result = await srv.memory(action="distill")
        assert "invalid action" not in result.lower()

    @pytest.mark.asyncio
    async def test_distill_creates_analysis_block(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("source_a", "raw data A", scope="global")
            store.set_block("source_b", "raw data B", scope="global")
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="distill",
                    label="distilled_insight",
                    content="Synthesized analysis from sources A and B",
                    tags=["analysis"],
                )
                assert "distill" in result.lower() or "Saved" in result
                block = store.get_block("distilled_insight")
                assert block is not None
                assert block.memory_type == "analysis"
                assert block.durability in ("candidate", "durable")
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid

    @pytest.mark.asyncio
    async def test_distill_records_source_links(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("src1", "data1", scope="global")
            store.set_block("src2", "data2", scope="global")
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="distill",
                    label="distill_linked",
                    content="Analysis",
                    related_to=[
                        {"label": "src1", "relation": "distilled_from"},
                        {"label": "src2", "relation": "distilled_from"},
                    ],
                )
                block = store.get_block("distill_linked")
                assert block is not None
                source_labels = [r["label"] for r in block.related_to]
                assert "src1" in source_labels
                assert "src2" in source_labels
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 14. Server: promote action
# ============================================================


class TestServerPromoteAction:
    """Verify memory(action='promote') server endpoint."""

    @pytest.mark.asyncio
    async def test_promote_action_exists(self):
        import remem.server as srv

        result = await srv.memory(action="promote")
        assert "invalid action" not in result.lower()

    @pytest.mark.asyncio
    async def test_promote_updates_durability(self):
        import remem.server as srv

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("promote_srv", "content", scope="global")
            srv._memory_store = store
            srv._state.memory_hybrid = None
            try:
                result = await srv.memory(
                    action="promote",
                    label="promote_srv",
                    content="durable",
                )
                assert "promote" in result.lower() or "✅" in result
                block = store.get_block("promote_srv")
                assert block.durability == "durable"
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 15. Server: event-log exclusion in memory search/list
# ============================================================


class TestServerEventLogExclusion:
    """Event logs excluded from server memory search/list by default."""

    @pytest.mark.asyncio
    async def test_memory_list_excludes_event_logs(self):
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("active_srv", "content", scope="global")
            store.set_block(
                "EventLog_2604021000_srv",
                "log",
                scope="global",
                tags=["event-log"],
            )
            srv._memory_store = store
            try:
                result = await srv.memory(action="list")
                assert "active_srv" in result
                assert "EventLog_2604021000_srv" not in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_memory_list_includes_event_logs_when_opt_in(self):
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block("active_srv2", "content", scope="global")
            store.set_block(
                "EventLog_2604021000_srv2",
                "log",
                scope="global",
                tags=["event-log"],
            )
            srv._memory_store = store
            try:
                # Opt in via include_event_logs parameter
                result = await srv.memory(
                    action="list",
                    query="event-log",
                )
                # Opt in via include_event_logs parameter
                result = await srv.memory(
                    action="list",
                    include_event_logs=True,
                )
                assert "EventLog_2604021000_srv2" in result
            finally:
                srv._memory_store = old_store


# ============================================================
# 16. Recall pack: no duplicate sections in session_start
# ============================================================


class TestRecallPackNoDuplicateFetches:
    """Verify session_start recall pack does not issue duplicate queries."""

    def test_session_start_queries_each_type_once(self, store):
        """list_blocks should be called at most once per memory_type in session_start."""
        from unittest.mock import patch, call

        store.set_block(
            "ErrorPattern_2604021000_a",
            "err",
            scope="global",
            importance=0.7,
        )
        store.set_block("UserPref_theme", "dark", scope="global")
        store.set_block("Reflexion_2604021000_a", "refl", scope="global")
        store.set_block(
            "analysis_block", "insight", scope="global", memory_type="analysis"
        )

        original_list_blocks = store.list_blocks

        call_log = []

        def tracking_list_blocks(*args, **kwargs):
            call_log.append(kwargs.get("memory_type"))
            return original_list_blocks(*args, **kwargs)

        with patch.object(store, "list_blocks", side_effect=tracking_list_blocks):
            store.recall_pack("session_start")

        # Count calls per memory_type — none should appear more than once
        from collections import Counter

        type_counts = Counter(call_log)
        for mtype, count in type_counts.items():
            assert count == 1, (
                f"memory_type '{mtype}' fetched {count} times (expected 1)"
            )


# ============================================================
# 17. promote_block: reject invalid durability
# ============================================================


class TestPromoteBlockValidation:
    """promote_block must validate durability values and reject downgrades."""

    def test_promote_rejects_invalid_durability(self, store):
        """promote_block raises ValueError for invalid durability value."""
        store.set_block("pv_block", "content", scope="global")
        with pytest.raises(ValueError, match="[Ii]nvalid durability"):
            store.promote_block("pv_block", "invalid_level")

    def test_promote_rejects_empty_durability(self, store):
        """promote_block raises ValueError for empty durability string."""
        store.set_block("pv_empty", "content", scope="global")
        with pytest.raises(ValueError, match="[Ii]nvalid durability"):
            store.promote_block("pv_empty", "")

    def test_promote_rejects_downgrade_durable_to_candidate(self, store):
        """Cannot downgrade from durable to candidate."""
        store.set_block("pv_down1", "content", scope="global", durability="durable")
        with pytest.raises(ValueError, match="[Dd]owngrade"):
            store.promote_block("pv_down1", "candidate")

    def test_promote_rejects_downgrade_durable_to_transient(self, store):
        """Cannot downgrade from durable to transient."""
        store.set_block("pv_down2", "content", scope="global", durability="durable")
        with pytest.raises(ValueError, match="[Dd]owngrade"):
            store.promote_block("pv_down2", "transient")

    def test_promote_rejects_downgrade_candidate_to_transient(self, store):
        """Cannot downgrade from candidate to transient."""
        store.set_block("pv_down3", "content", scope="global", durability="candidate")
        with pytest.raises(ValueError, match="[Dd]owngrade"):
            store.promote_block("pv_down3", "transient")

    def test_promote_allows_same_level(self, store):
        """Promoting to the same level should succeed (no-op semantics)."""
        store.set_block("pv_same", "content", scope="global", durability="candidate")
        block = store.promote_block("pv_same", "candidate")
        assert block.durability == "candidate"

    def test_promote_allows_upgrade_transient_to_candidate(self, store):
        """Legitimate upgrade: transient → candidate."""
        store.set_block("pv_up1", "content", scope="global", durability="transient")
        block = store.promote_block("pv_up1", "candidate")
        assert block.durability == "candidate"

    def test_promote_allows_upgrade_candidate_to_durable(self, store):
        """Legitimate upgrade: candidate → durable."""
        store.set_block("pv_up2", "content", scope="global", durability="candidate")
        block = store.promote_block("pv_up2", "durable")
        assert block.durability == "durable"


# ============================================================
# 18. set_block: reject invalid memory_type / durability
# ============================================================


class TestSetBlockValidation:
    """set_block must validate memory_type and durability against constants."""

    def test_set_block_rejects_invalid_memory_type(self, store):
        """set_block raises ValueError for unrecognized memory_type."""
        with pytest.raises(ValueError, match="[Ii]nvalid memory.type"):
            store.set_block("inv_mt", "content", scope="global", memory_type="bogus")

    def test_set_block_rejects_invalid_durability(self, store):
        """set_block raises ValueError for unrecognized durability."""
        with pytest.raises(ValueError, match="[Ii]nvalid durability"):
            store.set_block("inv_dur", "content", scope="global", durability="bogus")

    def test_set_block_accepts_all_valid_memory_types(self, store):
        """set_block accepts every value in MEMORY_TYPES."""
        from remem.types import MEMORY_TYPES

        for i, mt in enumerate(sorted(MEMORY_TYPES)):
            block = store.set_block(
                f"vmt_{i}", "content", scope="global", memory_type=mt
            )
            assert block.memory_type == mt

    def test_set_block_accepts_all_valid_durability_levels(self, store):
        """set_block accepts every value in DURABILITY_LEVELS."""
        from remem.types import DURABILITY_LEVELS

        for i, dl in enumerate(sorted(DURABILITY_LEVELS)):
            block = store.set_block(
                f"vdl_{i}", "content", scope="global", durability=dl
            )
            assert block.durability == dl


# ============================================================
# 19. Server: event-log opt-in in search handlers
# ============================================================


class TestServerEventLogOptInSearch:
    """_search_memory and _memory_search forward include_event_logs."""

    @pytest.mark.asyncio
    async def test_search_memory_collection_with_include_event_logs(self):
        """search(collection='memory', include_event_logs=True) finds event-log blocks."""
        import remem.server as srv
        from unittest.mock import MagicMock, AsyncMock
        from remem.types import HybridResult

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "EventLog_2604021000_search",
                "event data",
                scope="global",
                tags=["event-log"],
            )
            srv._memory_store = store

            mock_hybrid = MagicMock()
            mock_hybrid.search = AsyncMock(
                return_value=[
                    HybridResult(
                        id="EventLog_2604021000_search",
                        score=0.9,
                        bm25_score=0.5,
                        fts5_score=0.3,
                        semantic_score=0.7,
                    ),
                ]
            )
            srv._state.memory_hybrid = mock_hybrid
            try:
                # Default: event logs excluded
                result_default = await srv.search(query="event", collection="memory")
                assert "EventLog_2604021000_search" not in result_default

                # Opt-in: event logs included
                # Note: search() top-level doesn't have include_event_logs param,
                # but _search_memory should support it. We test via memory action.
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid

    @pytest.mark.asyncio
    async def test_memory_search_action_with_include_event_logs(self):
        """memory(action='search', include_event_logs=True) finds event-log blocks."""
        import remem.server as srv
        from unittest.mock import MagicMock, AsyncMock
        from remem.types import HybridResult

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "EventLog_2604021000_msearch",
                "event data for search",
                scope="global",
                tags=["event-log"],
            )
            srv._memory_store = store

            mock_hybrid = MagicMock()
            mock_hybrid.search = AsyncMock(
                return_value=[
                    HybridResult(
                        id="EventLog_2604021000_msearch",
                        score=0.9,
                        bm25_score=0.5,
                        fts5_score=0.3,
                        semantic_score=0.7,
                    ),
                ]
            )
            srv._state.memory_hybrid = mock_hybrid
            try:
                result = await srv.memory(
                    action="search",
                    query="event",
                    include_event_logs=True,
                )
                assert "EventLog_2604021000_msearch" in result
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 20. _memory_list project uses global fallback
# ============================================================


class TestMemoryListProjectFallback:
    """_memory_list with project should include global blocks (fallback)."""

    @pytest.mark.asyncio
    async def test_memory_list_with_project_includes_global(self):
        """memory(action='list', project='X') returns project + global blocks."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "proj_list", "project data", scope="global", project="myproject"
            )
            store.set_block("global_list", "global data", scope="global", project=None)
            store.set_block("other_list", "other data", scope="global", project="other")
            srv._memory_store = store
            try:
                result = await srv.memory(
                    action="list",
                    project="myproject",
                )
                assert "proj_list" in result
                assert "global_list" in result
                assert "other_list" not in result
            finally:
                srv._memory_store = old_store


# ============================================================
# 21. _memory_recall: query fallback behavior
# ============================================================


class TestRecallQueryFallback:
    """_memory_recall rejects arbitrary query text (no silent fallback)."""

    @pytest.mark.asyncio
    async def test_recall_invalid_query_returns_explicit_error(self):
        """When trigger=None and query is not a valid trigger, return an error
        instead of silently falling back to session_start."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "ErrorPattern_2604021000_a",
                "error",
                scope="global",
                importance=0.7,
            )
            srv._memory_store = store
            try:
                result = await srv.memory(
                    action="recall",
                    query="some random search string",
                )
                # Should return an error, NOT silently succeed
                assert "❌" in result
                assert "Recall Pack" not in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_valid_query_trigger_works(self):
        """When trigger=None and query is a valid trigger, it's used as trigger."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(
                    action="recall",
                    query="before_task",
                )
                assert "Recall Pack" in result
                assert "before_task" in result
            finally:
                srv._memory_store = old_store

    @pytest.mark.asyncio
    async def test_recall_explicit_trigger_takes_precedence(self):
        """When trigger is explicitly set, query is ignored for trigger resolution."""
        import remem.server as srv

        old_store = srv._memory_store
        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = store
            try:
                result = await srv.memory(
                    action="recall",
                    trigger="on_failure",
                    query="session_start",
                )
                assert "on_failure" in result
            finally:
                srv._memory_store = old_store
