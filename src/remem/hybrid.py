# src/remem/hybrid.py
import asyncio
import logging
import re
from collections import defaultdict

from .bm25 import BM25Search
from .fts5 import FTS5Search
from .fuzzy import FuzzyCorrector
from .reranker import rerank
from .semantic import SemanticSearch
from .tokenizer import tokenize
from .types import Document, HybridResult, SearchResult

logger = logging.getLogger(__name__)


async def _noop_search() -> list[SearchResult]:
    """Return empty results for disabled search engines."""
    return []


def _proximity_boost_score(score: float, min_span: int) -> float:
    """Calculate proximity-boosted score: score * (1 + 1/(1+min_span))."""
    return score * (1.0 + 1.0 / (1.0 + min_span))


def _extract_snippet(content: str, query: str, max_len: int = 300) -> str:
    """Extract a context window around the first query term match."""
    terms = query.split()
    for term in terms:
        idx = content.lower().find(term.lower())
        if idx >= 0:
            start = max(0, idx - max_len // 3)
            end = min(len(content), start + max_len)
            return content[start:end]
    return content[:max_len]


def _closest_position(positions: list[int], target: int) -> int | None:
    """Find position in list closest to target."""
    if not positions:
        return None
    return min(positions, key=lambda p: abs(p - target))


def _find_min_span(content_lower: str, terms: list[str]) -> int | None:
    """Find smallest window in content containing all query terms.

    Returns the span in characters, or None if not all terms found.
    """
    positions: dict[str, list[int]] = {}
    for term in terms:
        term_lower = term.lower()
        pos_list: list[int] = []
        start = 0
        while True:
            idx = content_lower.find(term_lower, start)
            if idx == -1:
                break
            pos_list.append(idx)
            start = idx + 1
        if not pos_list:
            return None
        positions[term] = pos_list

    if len(positions) < len(terms):
        return None

    # Find minimum window containing all terms
    term_list = list(positions.keys())
    min_span = float("inf")

    # Use pointer-based approach for each starting term
    for start_term in term_list:
        for start_pos in positions[start_term]:
            max_end = start_pos
            valid = True
            for t in term_list:
                best = _closest_position(positions[t], start_pos)
                if best is None:
                    valid = False
                    break
                max_end = max(max_end, best + len(t))
            if valid:
                span = max_end - start_pos
                min_span = min(min_span, span)

    return int(min_span) if min_span < float("inf") else None


class HybridSearch:
    RRF_K = 60
    RERANK_TOP_N = 20

    def __init__(
        self,
        fts5: FTS5Search,
        bm25: BM25Search | None = None,
        semantic: SemanticSearch | None = None,
        use_reranker: bool = True,
        fuzzy: FuzzyCorrector | None = None,
    ):
        self._fts5 = fts5
        self._bm25 = bm25
        self._semantic = semantic
        self._use_reranker = use_reranker
        self._documents: dict[str, Document] = {}
        self._fuzzy = fuzzy

    # ---- Lifecycle ---------------------------------------------------------

    def open_only(self) -> None:
        """Open FTS5 DB without indexing. Cached data is immediately searchable."""
        self._fts5.open()

    def index_incremental(self, docs: list[Document]) -> tuple[int, int, int]:
        """Run incremental FTS5 indexing. Returns (new, updated, deleted) counts."""
        return self._fts5.index_documents_incremental(docs)

    def initialize(self, docs: list[Document]) -> None:
        """Full re-index: open FTS5 DB and index all documents (fallback)."""
        self._fts5.open()
        self._fts5.index_documents(docs)
        self._documents = {doc.id: doc for doc in docs}

    def set_bm25(self, bm25: BM25Search) -> None:
        """Update the BM25 engine (called after background build)."""
        self._bm25 = bm25

    def set_documents(self, docs: list[Document]) -> None:
        """Update the document map used for reranking."""
        self._documents = {doc.id: doc for doc in docs}

    def set_fuzzy(self, fuzzy: FuzzyCorrector) -> None:
        """Update the fuzzy corrector (called after vocabulary build)."""
        self._fuzzy = fuzzy

    # ---- Search ------------------------------------------------------------

    async def search(self, query: str, limit: int = 5) -> list[HybridResult]:
        """Search with optional fuzzy correction fallback on empty results."""
        results = await self._execute_search(query, limit)
        if not results and self._fuzzy:
            corrected = self._fuzzy.correct_query(query.lower().split())
            corrected_query = " ".join(corrected)
            if corrected_query != query.lower():
                logger.info("Fuzzy correction: '%s' → '%s'", query, corrected_query)
                results = await self._execute_search(corrected_query, limit)
        return results

    async def _execute_search(self, query: str, limit: int) -> list[HybridResult]:
        """Core search: BM25+FTS5+semantic → RRF → proximity → rerank → snippets."""
        n = min(max(limit * 10, 50), 200)
        bm25_results, fts5_results, semantic_results = await asyncio.gather(
            asyncio.to_thread(self._bm25.search, query, n)
            if self._bm25
            else _noop_search(),
            asyncio.to_thread(self._fts5.search, query, n),
            self._semantic.search(query, n) if self._semantic else _noop_search(),
        )
        fused = self._apply_rrf(bm25_results, fts5_results, semantic_results)

        query_terms = query.split()
        if len(query_terms) >= 2 and fused:
            fused = self._apply_proximity_boost(fused, query_terms)

        if self._use_reranker and fused:
            results = rerank(
                query, fused[: self.RERANK_TOP_N], self._documents, top_n=limit
            )
        else:
            results = fused[:limit]

        for r in results:
            doc = self._documents.get(r.id)
            if doc:
                r.snippet = _extract_snippet(doc.content, query)

        return results

    # ---- Document management -----------------------------------------------

    def add_document(self, doc: Document) -> None:
        self._documents[doc.id] = doc
        if self._bm25:
            self._bm25.add_document(doc)
        self._fts5.upsert_document(doc)

    async def add_document_async(self, doc: Document) -> None:
        self.add_document(doc)
        if self._semantic:
            await self._semantic.add_document(doc)

    def remove_document(self, doc_id: str) -> None:
        self._documents.pop(doc_id, None)
        if self._bm25:
            self._bm25.remove_document(doc_id)
        self._fts5.remove_document(doc_id)
        if self._semantic:
            self._semantic.remove_document(doc_id)

    def close(self) -> None:
        self._fts5.close()

    def _apply_rrf(
        self,
        bm25: list[SearchResult],
        fts5: list[SearchResult],
        semantic: list[SearchResult],
    ) -> list[HybridResult]:
        rrf: dict[str, float] = defaultdict(float)
        bm25_s: dict[str, float] = {}
        fts5_s: dict[str, float] = {}
        sem_s: dict[str, float] = {}

        for rank, r in enumerate(bm25):
            rrf[r.id] += 1.0 / (self.RRF_K + rank + 1)
            bm25_s[r.id] = r.score
        for rank, r in enumerate(fts5):
            rrf[r.id] += 1.0 / (self.RRF_K + rank + 1)
            fts5_s[r.id] = r.score
        for rank, r in enumerate(semantic):
            rrf[r.id] += 1.0 / (self.RRF_K + rank + 1)
            sem_s[r.id] = r.score

        ranked = sorted(rrf.items(), key=lambda x: x[1], reverse=True)
        return [
            HybridResult(
                id=doc_id,
                score=score,
                bm25_score=bm25_s.get(doc_id, 0.0),
                fts5_score=fts5_s.get(doc_id, 0.0),
                semantic_score=sem_s.get(doc_id, 0.0),
            )
            for doc_id, score in ranked
        ]

    def _apply_proximity_boost(
        self, results: list[HybridResult], query_terms: list[str]
    ) -> list[HybridResult]:
        """Boost scores for results where query terms are close together.

        Only processes top RERANK_TOP_N results to avoid scanning entire corpus.
        """
        top = results[: self.RERANK_TOP_N]
        rest = results[self.RERANK_TOP_N :]
        boosted: list[HybridResult] = []
        for r in top:
            doc = self._documents.get(r.id)
            if doc:
                content_lower = doc.content.lower()
                span = _find_min_span(content_lower, query_terms)
                if span is not None:
                    r.score = _proximity_boost_score(r.score, span)
            boosted.append(r)
        boosted.sort(key=lambda x: x.score, reverse=True)
        return boosted + rest
