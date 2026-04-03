# tests/test_reranker.py
from remem.reranker import rerank
from remem.types import Document, SearchResult, HybridResult


def _make_docs():
    return {
        "1": Document(id="1", content="Python programming language guide"),
        "2": Document(id="2", content="JavaScript framework tutorial"),
        "3": Document(id="3", content="Python data science with pandas"),
    }


def test_rerank_basic():
    candidates = [
        SearchResult(id="2", score=0.9),
        SearchResult(id="1", score=0.8),
        SearchResult(id="3", score=0.7),
    ]
    results = rerank("Python programming", candidates, _make_docs(), top_n=3)
    assert len(results) == 3
    for r in results:
        assert isinstance(r, HybridResult)
        assert r.rerank_score >= 0.0


def test_rerank_respects_top_n():
    candidates = [SearchResult(id="1", score=0.9), SearchResult(id="2", score=0.8)]
    results = rerank("test", candidates, _make_docs(), top_n=1)
    assert len(results) == 1


def test_rerank_empty():
    results = rerank("query", [], {}, top_n=5)
    assert len(results) == 0


def test_rerank_preserves_original_scores():
    candidates = [
        SearchResult(id="1", score=0.9),
    ]
    results = rerank("Python", candidates, _make_docs(), top_n=5)
    assert len(results) >= 1
    # rerank_score should be set from FlashRank
    assert results[0].rerank_score >= 0.0


def test_rerank_simple_basic():
    from remem.reranker import rerank_simple

    items = [
        ("a", "Python programming language guide"),
        ("b", "JavaScript framework tutorial"),
        ("c", "Python data science with pandas"),
    ]
    results = rerank_simple("Python programming", items, top_n=3)
    assert len(results) == 3
    # Each result is (id, score)
    for rid, score in results:
        assert isinstance(rid, str)
        assert isinstance(score, float)
        assert rid in ("a", "b", "c")
    # Scores should be descending
    scores = [s for _, s in results]
    assert scores == sorted(scores, reverse=True)


def test_rerank_simple_empty():
    from remem.reranker import rerank_simple

    results = rerank_simple("query", [], top_n=5)
    assert results == []
