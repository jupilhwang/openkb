# tests/test_project_scoping.py
"""Tests for project-aware memory system: auto-detection, path filtering, project scoping."""

import os
import tempfile

import pytest
from remem.memory_blocks import MemoryBlockStore
from remem.types import HybridResult


# ============================================================
# 1. SEARCH_EXCLUDED_PATH_PATTERNS constant
# ============================================================


class TestSearchExcludedPathPatterns:
    """Tests for the SEARCH_EXCLUDED_PATH_PATTERNS constant in types.py."""

    def test_constant_exists_and_is_tuple(self):
        """SEARCH_EXCLUDED_PATH_PATTERNS exists in types module and is immutable tuple."""
        from remem.types import SEARCH_EXCLUDED_PATH_PATTERNS

        assert isinstance(SEARCH_EXCLUDED_PATH_PATTERNS, tuple)

    def test_contains_skills_pattern(self):
        """Default excludes contain /skills/ pattern."""
        from remem.types import SEARCH_EXCLUDED_PATH_PATTERNS

        assert "/skills/" in SEARCH_EXCLUDED_PATH_PATTERNS

    def test_contains_agents_pattern(self):
        """Default excludes contain /agents/ pattern."""
        from remem.types import SEARCH_EXCLUDED_PATH_PATTERNS

        assert "/agents/" in SEARCH_EXCLUDED_PATH_PATTERNS


# ============================================================
# 2. Project auto-detection
# ============================================================


class TestProjectAutoDetection:
    """Tests for _detect_project_name function."""

    def test_detect_project_name_basic(self):
        """_detect_project_name returns basename of the search root."""
        from remem.server import _detect_project_name

        assert _detect_project_name("/Users/foo/myproject") == "myproject"

    def test_detect_project_name_trailing_slash(self):
        """Handles trailing slash correctly."""
        from remem.server import _detect_project_name

        assert _detect_project_name("/Users/foo/myproject/") == "myproject"

    def test_detect_project_name_nested(self):
        """Works with deeply nested paths."""
        from remem.server import _detect_project_name

        assert _detect_project_name("/a/b/c/deep-project") == "deep-project"


# ============================================================
# 3. search() document path exclusion
# ============================================================


class TestSearchDocumentsPathExclusion:
    """Tests for document search path exclusion."""

    @pytest.mark.asyncio
    async def test_search_documents_excludes_skills_by_default(self):
        """Document search excludes results with /skills/ in path by default."""
        import remem.server as srv
        from remem.types import Document
        from unittest.mock import MagicMock, AsyncMock

        old_state = srv._state
        srv._state = srv.AppState()

        # Create documents: one normal, one in /skills/
        docs = {
            "doc_normal": Document(
                id="doc_normal", content="Python guide", path="/project/docs/guide.md"
            ),
            "doc_skill": Document(
                id="doc_skill",
                content="Python skill",
                path="/project/skills/python/SKILL.md",
            ),
        }
        srv._state.documents = docs
        srv._state.bm25_ready = True

        mock_hybrid = MagicMock()
        mock_hybrid.search = AsyncMock(
            return_value=[
                HybridResult(
                    id="doc_normal",
                    score=0.9,
                    bm25_score=0.5,
                    fts5_score=0.3,
                    semantic_score=0.7,
                ),
                HybridResult(
                    id="doc_skill",
                    score=0.8,
                    bm25_score=0.4,
                    fts5_score=0.2,
                    semantic_score=0.6,
                ),
            ]
        )
        srv._state.hybrid = mock_hybrid

        try:
            result = await srv.search(query="python", collection="documents")
            assert "doc_normal" in result or "guide.md" in result
            assert "SKILL.md" not in result
        finally:
            srv._state = old_state

    @pytest.mark.asyncio
    async def test_search_documents_no_exclude_returns_all(self):
        """Document search with path_excludes=[] returns everything."""
        import remem.server as srv
        from remem.types import Document
        from unittest.mock import MagicMock, AsyncMock

        old_state = srv._state
        srv._state = srv.AppState()

        docs = {
            "doc_normal": Document(
                id="doc_normal", content="Python guide", path="/project/docs/guide.md"
            ),
            "doc_skill": Document(
                id="doc_skill",
                content="Python skill",
                path="/project/skills/python/SKILL.md",
            ),
        }
        srv._state.documents = docs
        srv._state.bm25_ready = True

        mock_hybrid = MagicMock()
        mock_hybrid.search = AsyncMock(
            return_value=[
                HybridResult(
                    id="doc_normal",
                    score=0.9,
                    bm25_score=0.5,
                    fts5_score=0.3,
                    semantic_score=0.7,
                ),
                HybridResult(
                    id="doc_skill",
                    score=0.8,
                    bm25_score=0.4,
                    fts5_score=0.2,
                    semantic_score=0.6,
                ),
            ]
        )
        srv._state.hybrid = mock_hybrid

        try:
            result = await srv.search(
                query="python", collection="documents", path_excludes=[]
            )
            assert "guide.md" in result
            assert "SKILL.md" in result
        finally:
            srv._state = old_state


# ============================================================
# 4. search(collection="memory") project filtering
# ============================================================


class TestSearchMemoryProjectFilter:
    """Tests for memory search with project filtering."""

    @pytest.mark.asyncio
    async def test_search_memory_with_project_returns_project_and_global(self):
        """Memory search with project returns project + global blocks."""
        import remem.server as srv
        from unittest.mock import MagicMock, AsyncMock

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid

        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "proj_block", "project data", scope="global", project="myproject"
            )
            store.set_block("global_block", "global data", scope="global", project=None)
            store.set_block(
                "other_block", "other data", scope="global", project="other"
            )
            srv._memory_store = store

            mock_hybrid = MagicMock()
            mock_hybrid.search = AsyncMock(
                return_value=[
                    HybridResult(
                        id="proj_block",
                        score=0.9,
                        bm25_score=0.5,
                        fts5_score=0.3,
                        semantic_score=0.7,
                    ),
                    HybridResult(
                        id="global_block",
                        score=0.8,
                        bm25_score=0.4,
                        fts5_score=0.2,
                        semantic_score=0.6,
                    ),
                    HybridResult(
                        id="other_block",
                        score=0.7,
                        bm25_score=0.3,
                        fts5_score=0.1,
                        semantic_score=0.5,
                    ),
                ]
            )
            srv._state.memory_hybrid = mock_hybrid

            try:
                result = await srv.search(
                    query="data", collection="memory", project="myproject"
                )
                assert "proj_block" in result
                assert "global_block" in result
                assert "other_block" not in result
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid


# ============================================================
# 5. Onboarding sets project
# ============================================================


class TestOnboardingSetsProject:
    """Tests for onboarding setting project name on blocks."""

    @pytest.mark.asyncio
    async def test_onboarding_sets_project_on_blocks(self):
        """After onboarding, project-overview has project set to detected name."""
        import remem.server as srv
        from pathlib import Path

        old_store = srv._memory_store
        old_root = srv._state.search_root
        old_project = srv._project_name

        with tempfile.TemporaryDirectory() as tmpdir:
            # Create a minimal project
            (Path(tmpdir) / "pyproject.toml").write_text("[project]\nname='test'")
            (Path(tmpdir) / "src").mkdir()
            (Path(tmpdir) / "README.md").write_text("# Test\nA test.")

            real_store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            srv._memory_store = real_store
            srv._state.search_root = tmpdir
            srv._project_name = os.path.basename(tmpdir)
            try:
                await srv.system(action="onboarding")
                overview = real_store.get_block("project-overview")
                assert overview is not None
                assert overview.project == os.path.basename(tmpdir)
            finally:
                srv._memory_store = old_store
                srv._state.search_root = old_root
                srv._project_name = old_project


# ============================================================
# 6. system(action="status") includes project name
# ============================================================


class TestSystemStatusIncludesProject:
    """Tests for system status showing detected project name."""

    @pytest.mark.asyncio
    async def test_status_includes_project_name(self):
        """system(action='status') includes the detected project name."""
        import remem.server as srv
        from unittest.mock import MagicMock

        old_project = srv._project_name
        old_scheduler = srv._maintenance_scheduler

        mock_scheduler = MagicMock()
        mock_scheduler.format_status.return_value = "Maintenance: idle"
        srv._maintenance_scheduler = mock_scheduler
        srv._project_name = "test-project"
        try:
            result = await srv.system(action="status")
            assert "test-project" in result
        finally:
            srv._project_name = old_project
            srv._maintenance_scheduler = old_scheduler


# ============================================================
# 7. search(collection="all") forwards kwargs
# ============================================================


class TestSearchAllForwardsKwargs:
    """Tests for _search_all properly forwarding project and path_excludes."""

    @pytest.mark.asyncio
    async def test_search_all_forwards_project_and_path_excludes(self):
        """search(collection='all', project='X', path_excludes=[...])
        forwards path_excludes to _search_documents and project to _search_memory."""
        import remem.server as srv
        from unittest.mock import AsyncMock, patch

        mock_doc_result = "## doc result"
        mock_mem_result = "## mem result"

        with (
            patch.object(
                srv,
                "_search_documents",
                new_callable=AsyncMock,
                return_value=mock_doc_result,
            ) as mock_search_docs,
            patch.object(
                srv,
                "_search_memory",
                new_callable=AsyncMock,
                return_value=mock_mem_result,
            ) as mock_search_mem,
        ):
            await srv.search(
                query="test",
                collection="all",
                limit=10,
                path_excludes=["/custom-exclude/"],
                project="myproject",
            )

            # _search_documents must receive path_excludes
            mock_search_docs.assert_called_once()
            doc_kwargs = mock_search_docs.call_args
            assert doc_kwargs.kwargs.get("path_excludes") == ["/custom-exclude/"]

            # _search_memory must receive project
            mock_search_mem.assert_called_once()
            mem_kwargs = mock_search_mem.call_args
            assert mem_kwargs.kwargs.get("project") == "myproject"


# ============================================================
# 8. memory(action="search") with project filtering
# ============================================================


class TestMemoryActionSearchWithProject:
    """Tests for memory(action='search', project='X') project filtering."""

    @pytest.mark.asyncio
    async def test_memory_action_search_with_project(self):
        """memory(action='search', project='X') filters by project + global."""
        import remem.server as srv
        from unittest.mock import MagicMock, AsyncMock
        from remem.types import HybridResult

        old_store = srv._memory_store
        old_hybrid = srv._state.memory_hybrid

        with tempfile.TemporaryDirectory() as tmpdir:
            store = MemoryBlockStore(db_path=os.path.join(tmpdir, "memory.sqlite"))
            store.set_block(
                "proj_block", "project data", scope="global", project="myproject"
            )
            store.set_block("global_block", "global data", scope="global", project=None)
            store.set_block(
                "other_block", "other project data", scope="global", project="other"
            )
            srv._memory_store = store

            mock_hybrid = MagicMock()
            mock_hybrid.search = AsyncMock(
                return_value=[
                    HybridResult(
                        id="proj_block",
                        score=0.9,
                        bm25_score=0.5,
                        fts5_score=0.3,
                        semantic_score=0.7,
                    ),
                    HybridResult(
                        id="global_block",
                        score=0.8,
                        bm25_score=0.4,
                        fts5_score=0.2,
                        semantic_score=0.6,
                    ),
                    HybridResult(
                        id="other_block",
                        score=0.7,
                        bm25_score=0.3,
                        fts5_score=0.1,
                        semantic_score=0.5,
                    ),
                ]
            )
            srv._state.memory_hybrid = mock_hybrid

            try:
                result = await srv.memory(
                    action="search",
                    query="data",
                    project="myproject",
                )
                assert "proj_block" in result
                assert "global_block" in result
                assert "other_block" not in result
            finally:
                srv._memory_store = old_store
                srv._state.memory_hybrid = old_hybrid
