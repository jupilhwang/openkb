"""In-memory BM25 search engine with Unicode-aware (Korean + ASCII) tokenization.

BM25 parameters: k1=1.5, b=0.75 (matching the original TypeScript implementation).
"""

import math
from collections import defaultdict

from .tokenizer import tokenize
from .types import Document, SearchResult


class BM25Search:
    """In-memory BM25 with Unicode-aware tokenization (k1=1.5, b=0.75)."""

    def __init__(self, documents: list[Document], k1: float = 1.5, b: float = 0.75):
        self._k1 = k1
        self._b = b
        self._documents: dict[str, Document] = {}
        self._tf: dict[str, dict[str, int]] = {}  # doc_id -> term -> count
        self._df: dict[str, int] = defaultdict(int)  # term -> doc_count
        self._doc_len: dict[str, int] = {}  # doc_id -> token_count
        for doc in documents:
            self._index_single_doc(doc)

    # ---- Public API --------------------------------------------------------

    def search(self, query: str, limit: int = 5) -> list[SearchResult]:
        """Return up to *limit* results ranked by BM25 score."""
        query_terms = tokenize(query)
        n = len(self._documents)
        if n == 0 or not query_terms:
            return []

        avg_dl = sum(self._doc_len.values()) / n
        scores: dict[str, float] = defaultdict(float)
        for term in query_terms:
            self._accumulate_term_scores(term, n, avg_dl, scores)

        ranked = sorted(scores.items(), key=lambda x: x[1], reverse=True)
        return [
            SearchResult(id=doc_id, score=score)
            for doc_id, score in ranked[:limit]
            if score > 0
        ]

    def add_document(self, doc: Document) -> None:
        """Add *doc* to the index, replacing any existing entry with the same id."""
        if doc.id in self._documents:
            self.remove_document(doc.id)
        self._index_single_doc(doc)

    def remove_document(self, doc_id: str) -> None:
        """Remove the document with *doc_id* from the index (no-op if absent)."""
        if doc_id not in self._tf:
            return
        for term in self._tf.pop(doc_id):
            self._df[term] -= 1
            if self._df[term] <= 0:
                del self._df[term]
        self._doc_len.pop(doc_id, None)
        self._documents.pop(doc_id, None)

    # ---- Private -----------------------------------------------------------

    def _index_single_doc(self, doc: Document) -> None:
        """Add one document's token frequencies to the index structures."""
        terms = tokenize(doc.content)
        tf: dict[str, int] = defaultdict(int)
        for t in terms:
            tf[t] += 1
        self._documents[doc.id] = doc
        self._tf[doc.id] = dict(tf)
        self._doc_len[doc.id] = len(terms)
        for t in tf:
            self._df[t] += 1

    def _accumulate_term_scores(
        self,
        term: str,
        n: int,
        avg_dl: float,
        scores: dict[str, float],
    ) -> None:
        """Add BM25 scores for *term* across all matching documents into *scores*."""
        df = self._df.get(term, 0)
        if df == 0:
            return
        idf = math.log((n - df + 0.5) / (df + 0.5) + 1)
        for doc_id, tf_map in self._tf.items():
            tf = tf_map.get(term, 0)
            if tf == 0:
                continue
            dl = self._doc_len[doc_id]
            tf_norm = (tf * (self._k1 + 1)) / (
                tf + self._k1 * (1 - self._b + self._b * dl / avg_dl)
            )
            scores[doc_id] += idf * tf_norm
