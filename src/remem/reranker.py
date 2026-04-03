# src/remem/reranker.py
from pathlib import Path

from .types import Document, HybridResult, SearchResult

_CACHE_DIR = Path.home() / ".cache" / "flashrank"
_ranker_instance = None


def _get_ranker():
    global _ranker_instance
    if _ranker_instance is None:
        from flashrank import Ranker

        _ranker_instance = Ranker(
            model_name="ms-marco-MiniLM-L-12-v2", cache_dir=str(_CACHE_DIR)
        )
    return _ranker_instance


def rerank(
    query: str,
    candidates: list[SearchResult],
    documents: dict[str, Document],
    top_n: int = 10,
) -> list[HybridResult]:
    if not candidates:
        return []

    from flashrank import RerankRequest

    ranker = _get_ranker()
    passages = []
    for c in candidates:
        doc = documents.get(c.id)
        text = doc.content[:512] if doc else ""
        passages.append({"id": c.id, "text": text})

    request = RerankRequest(query=query, passages=passages)
    ranked = ranker.rerank(request)

    original = {c.id: c for c in candidates}
    results = []
    for item in ranked[:top_n]:
        doc_id = item["id"]
        orig = original.get(doc_id)
        results.append(
            HybridResult(
                id=doc_id,
                score=item["score"],
                rerank_score=item["score"],
                bm25_score=getattr(orig, "bm25_score", 0.0),
                fts5_score=getattr(orig, "fts5_score", 0.0),
                semantic_score=getattr(orig, "semantic_score", 0.0),
            )
        )
    return results


def rerank_simple(
    query: str,
    items: list[tuple[str, str]],
    top_n: int = 10,
) -> list[tuple[str, float]]:
    """Rerank arbitrary (id, text) pairs. Returns [(id, score)] sorted by score desc."""
    if not items:
        return []

    from flashrank import RerankRequest

    ranker = _get_ranker()
    passages = [{"id": item_id, "text": text[:512]} for item_id, text in items]
    request = RerankRequest(query=query, passages=passages)
    ranked = ranker.rerank(request)
    return [(item["id"], float(item["score"])) for item in ranked[:top_n]]
