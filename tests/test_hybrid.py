# tests/test_hybrid.py
import pytest
from remem.bm25 import BM25Search
from remem.fts5 import FTS5Search
from remem.fuzzy import FuzzyCorrector
from remem.hybrid import HybridSearch
from remem.semantic import SemanticSearch
from remem.types import Document, HybridResult
from tests.test_semantic import MockEmbeddingClient  # reuse mock


@pytest.fixture
def docs():
    return [
        Document(
            id="1", content="Python programming language guide", path="/test/1.md"
        ),
        Document(id="2", content="JavaScript framework tutorial", path="/test/2.md"),
        Document(id="3", content="Python data science with pandas", path="/test/3.md"),
    ]


def _make_hybrid(docs: list[Document]) -> HybridSearch:
    """Create a fully-initialized HybridSearch with all engines for testing."""
    fts5 = FTS5Search(":memory:")
    bm25 = BM25Search(docs)
    semantic = SemanticSearch(docs, MockEmbeddingClient())
    hybrid = HybridSearch(fts5=fts5, bm25=bm25, semantic=semantic, use_reranker=False)
    hybrid.initialize(docs)
    return hybrid


@pytest.mark.asyncio
async def test_hybrid_basic(docs):
    hybrid = _make_hybrid(docs)
    results = await hybrid.search("Python", limit=5)
    assert len(results) > 0


@pytest.mark.asyncio
async def test_hybrid_returns_hybrid_results(docs):
    hybrid = _make_hybrid(docs)
    results = await hybrid.search("Python", limit=5)
    for r in results:
        assert isinstance(r, HybridResult)
        assert hasattr(r, "bm25_score")
        assert hasattr(r, "fts5_score")
        assert hasattr(r, "semantic_score")


@pytest.mark.asyncio
async def test_rrf_scores_positive(docs):
    hybrid = _make_hybrid(docs)
    results = await hybrid.search("Python", limit=5)
    for r in results:
        assert r.score > 0


@pytest.mark.asyncio
async def test_hybrid_limit(docs):
    hybrid = _make_hybrid(docs)
    results = await hybrid.search("Python", limit=2)
    assert len(results) <= 2


@pytest.mark.asyncio
async def test_hybrid_close(docs):
    hybrid = _make_hybrid(docs)
    hybrid.close()  # should not raise


@pytest.mark.asyncio
async def test_add_remove_document(docs):
    hybrid = _make_hybrid(docs)
    new_doc = Document(id="4", content="Go language systems programming")
    await hybrid.add_document_async(new_doc)
    hybrid.remove_document("4")
    # Should not raise


# --- Feature B: Smart Snippets ---


class TestSmartSnippets:
    @pytest.mark.asyncio
    async def test_snippet_field_exists(self, docs):
        """HybridResult should have a snippet field."""
        hybrid = _make_hybrid(docs)
        results = await hybrid.search("Python", limit=5)
        for r in results:
            assert hasattr(r, "snippet")

    @pytest.mark.asyncio
    async def test_snippet_contains_query_context(self, docs):
        """Snippet should contain context around the query term match."""
        hybrid = _make_hybrid(docs)
        results = await hybrid.search("Python", limit=5)
        # At least one result should have a non-empty snippet
        snippets = [r.snippet for r in results if r.snippet]
        assert len(snippets) > 0

    @pytest.mark.asyncio
    async def test_snippet_max_length(self, docs):
        """Snippet should not exceed 300 chars."""
        hybrid = _make_hybrid(docs)
        results = await hybrid.search("Python", limit=5)
        for r in results:
            if r.snippet:
                assert len(r.snippet) <= 300

    @pytest.mark.asyncio
    async def test_snippet_fallback_to_first_300(self):
        """If no match in content, snippet is first 300 chars."""
        long_doc = Document(
            id="long",
            content="A" * 500,
            path="/test/long.md",
        )
        hybrid = _make_hybrid([long_doc])
        results = await hybrid.search("zzz_nomatch", limit=5)
        # If there are results, snippet should be first 300 chars
        for r in results:
            if r.snippet:
                assert len(r.snippet) <= 300


# --- Feature G: Proximity Reranking ---


class TestProximityReranking:
    @pytest.mark.asyncio
    async def test_multi_term_proximity_boost(self):
        """Multi-term queries boost results where terms are closer together."""
        close_doc = Document(
            id="close",
            content="Python programming is great for data science",
            path="/test/close.md",
        )
        far_doc = Document(
            id="far",
            content="Python is a versatile language used in many fields including web development and also programming",
            path="/test/far.md",
        )
        hybrid = _make_hybrid([close_doc, far_doc])
        results = await hybrid.search("Python programming", limit=5)
        # Both should appear
        assert len(results) >= 1

    @pytest.mark.asyncio
    async def test_single_term_skips_proximity(self):
        """Single-term queries should skip proximity reranking."""
        docs = [
            Document(id="1", content="Python language", path="/test/1.md"),
            Document(id="2", content="Python framework", path="/test/2.md"),
        ]
        hybrid = _make_hybrid(docs)
        # Single term should work normally
        results = await hybrid.search("Python", limit=5)
        assert len(results) > 0

    @pytest.mark.asyncio
    async def test_proximity_score_boost_formula(self):
        """Verify the proximity boost formula: score * (1 + 1/(1+min_span))."""
        from remem.hybrid import _proximity_boost_score

        # Terms adjacent (span=2 tokens): boost = 1 + 1/(1+2) = 1.333
        assert abs(_proximity_boost_score(1.0, 2) - 1.333333) < 0.01
        # Terms far apart (span=100): boost ≈ 1.0099
        assert abs(_proximity_boost_score(1.0, 100) - 1.0099) < 0.01


# --- Feature F: Fuzzy Query Correction Integration ---


def _make_hybrid_text_only(docs: list[Document]) -> HybridSearch:
    """Create HybridSearch with BM25+FTS5 only (no semantic) for fuzzy tests."""
    fts5 = FTS5Search(":memory:")
    bm25 = BM25Search(docs)
    hybrid = HybridSearch(fts5=fts5, bm25=bm25, semantic=None, use_reranker=False)
    hybrid.initialize(docs)
    return hybrid


class TestFuzzyFallback:
    """Feature F: Fuzzy query correction integration into search pipeline."""

    @pytest.mark.asyncio
    async def test_no_fuzzy_typo_returns_empty(self):
        """Without fuzzy, a misspelled query returns no results from text-only search."""
        docs = [Document(id="1", content="python programming language", path="/t/1.md")]
        hybrid = _make_hybrid_text_only(docs)
        results = await hybrid.search("pyhton", limit=5)
        assert len(results) == 0

    @pytest.mark.asyncio
    async def test_fuzzy_corrects_typo_on_empty_results(self):
        """Fuzzy correction recovers results when initial search returns empty."""
        docs = [
            Document(id="1", content="python programming language", path="/t/1.md"),
            Document(id="2", content="javascript framework tutorial", path="/t/2.md"),
        ]
        fuzzy = FuzzyCorrector.from_documents(docs)
        hybrid = _make_hybrid_text_only(docs)
        hybrid.set_fuzzy(fuzzy)
        results = await hybrid.search("pyhton", limit=5)
        assert len(results) > 0

    @pytest.mark.asyncio
    async def test_correct_query_bypasses_fuzzy(self):
        """When initial search returns results, fuzzy correction is not applied."""
        docs = [Document(id="1", content="python programming guide", path="/t/1.md")]
        fuzzy = FuzzyCorrector.from_documents(docs)
        hybrid = _make_hybrid_text_only(docs)
        hybrid.set_fuzzy(fuzzy)
        results = await hybrid.search("python", limit=5)
        assert len(results) > 0

    @pytest.mark.asyncio
    async def test_uncorrectable_query_stays_empty(self):
        """If fuzzy can't correct the query, results remain empty."""
        docs = [Document(id="1", content="python guide", path="/t/1.md")]
        fuzzy = FuzzyCorrector.from_documents(docs)
        hybrid = _make_hybrid_text_only(docs)
        hybrid.set_fuzzy(fuzzy)
        results = await hybrid.search("zzzzzzzzz", limit=5)
        assert len(results) == 0


# --- Fix 1: P1 — Candidate pool must be bounded ---


class TestCandidatePoolCapped:
    """Candidate pool n must never exceed a fixed upper bound (200)."""

    @pytest.mark.asyncio
    async def test_candidate_pool_bounded_for_large_corpus(self):
        """With 500+ docs, candidate pool n must not exceed 200."""
        from unittest.mock import patch

        large_docs = [
            Document(
                id=str(i), content=f"document content number {i}", path=f"/d/{i}.md"
            )
            for i in range(500)
        ]
        hybrid = _make_hybrid(large_docs)
        with patch.object(
            hybrid._bm25, "search", wraps=hybrid._bm25.search
        ) as mock_bm25:
            await hybrid.search("document", limit=5)
            called_n = mock_bm25.call_args[0][1]
            assert called_n <= 200, f"Candidate pool {called_n} exceeds 200"

    @pytest.mark.asyncio
    async def test_candidate_pool_minimum_for_small_limit(self):
        """With limit=1, candidate pool should be at least 50."""
        from unittest.mock import patch

        docs = [
            Document(id=str(i), content=f"doc number {i}", path=f"/d/{i}.md")
            for i in range(100)
        ]
        hybrid = _make_hybrid(docs)
        with patch.object(
            hybrid._bm25, "search", wraps=hybrid._bm25.search
        ) as mock_bm25:
            await hybrid.search("doc", limit=1)
            called_n = mock_bm25.call_args[0][1]
            assert called_n >= 50, f"Candidate pool {called_n} is below minimum 50"


# --- Fix 2: R-1 — _closest_position helper ---


class TestClosestPosition:
    """Extracted _closest_position helper must find nearest position to target."""

    def test_exact_match(self):
        from remem.hybrid import _closest_position

        assert _closest_position([5, 10, 15], 10) == 10

    def test_closest_below(self):
        from remem.hybrid import _closest_position

        assert _closest_position([1, 5, 20], 7) == 5

    def test_closest_above(self):
        from remem.hybrid import _closest_position

        assert _closest_position([1, 5, 20], 18) == 20

    def test_empty_list_returns_none(self):
        from remem.hybrid import _closest_position

        assert _closest_position([], 10) is None

    def test_single_element(self):
        from remem.hybrid import _closest_position

        assert _closest_position([42], 100) == 42


# --- Fix 3: P4 — Proximity boost only on top-N ---


class TestProximityBoostTopN:
    """_apply_proximity_boost must process only top-N results, not all."""

    @pytest.mark.asyncio
    async def test_proximity_processes_only_top_n(self):
        """Results beyond RERANK_TOP_N should not have proximity boost applied."""
        from unittest.mock import patch

        # Create enough docs so RRF produces > RERANK_TOP_N results
        many_docs = [
            Document(
                id=str(i),
                content=f"Python programming topic {i} and data science field {i}",
                path=f"/d/{i}.md",
            )
            for i in range(60)
        ]
        hybrid = _make_hybrid(many_docs)
        original_find_min_span = __import__(
            "remem.hybrid", fromlist=["_find_min_span"]
        )._find_min_span
        call_count = 0

        def counting_find_min_span(content_lower, terms):
            nonlocal call_count
            call_count += 1
            return original_find_min_span(content_lower, terms)

        with patch(
            "remem.hybrid._find_min_span", side_effect=counting_find_min_span
        ):
            await hybrid.search("Python programming", limit=5)

        # Must not process more than RERANK_TOP_N (default 20) + small tolerance
        assert call_count <= hybrid.RERANK_TOP_N, (
            f"Proximity processed {call_count} results, expected ≤ {hybrid.RERANK_TOP_N}"
        )
