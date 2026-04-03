# src/remem/semantic.py
from __future__ import annotations

import logging
import math
from abc import ABC, abstractmethod
from typing import TYPE_CHECKING

from .types import Document, SearchResult

if TYPE_CHECKING:
    from .vector_store import VectorStore

logger = logging.getLogger(__name__)


class EmbeddingClient(ABC):
    @abstractmethod
    async def embed(self, texts: list[str]) -> list[list[float]]: ...


class OllamaEmbeddingClient(EmbeddingClient):
    def __init__(
        self,
        base_url: str = "http://localhost:11434/v1",
        api_key: str = "dummy",
        model: str = "bge-m3:latest",
    ):
        self._base_url = base_url.rstrip("/")
        self._api_key = api_key
        self._model = model
        self._client: "httpx.AsyncClient | None" = None

    def _get_client(self) -> "httpx.AsyncClient":
        if self._client is None or self._client.is_closed:
            import httpx

            self._client = httpx.AsyncClient(
                timeout=120.0,
                limits=httpx.Limits(max_connections=10, max_keepalive_connections=5),
            )
        return self._client

    async def embed(self, texts: list[str]) -> list[list[float]]:
        client = self._get_client()
        try:
            resp = await client.post(
                f"{self._base_url}/embeddings",
                json={"model": self._model, "input": texts},
                headers={"Authorization": f"Bearer {self._api_key}"},
            )
            resp.raise_for_status()
            data = resp.json()
            return [d["embedding"] for d in data["data"]]
        except Exception as e:
            logger.warning("Embedding request failed: %s", e)
            return [[] for _ in texts]

    async def aclose(self) -> None:
        if self._client and not self._client.is_closed:
            await self._client.aclose()
            self._client = None


class SemanticSearch:
    BATCH_SIZE = 32
    MAX_CONTENT_CHARS = 4000

    def __init__(
        self,
        documents: list[Document],
        client: EmbeddingClient,
        store: VectorStore | None = None,
    ):
        self._documents = {doc.id: doc for doc in documents}
        self._client = client
        self._embeddings: dict[str, list[float]] = {}
        self._indexed = False
        self._store = store

    async def search(self, query: str, limit: int = 5) -> list[SearchResult]:
        await self._ensure_indexed()
        try:
            query_emb = (await self._client.embed([query]))[0]
        except Exception as e:
            logger.warning("Query embedding failed: %s", e)
            return []
        if not query_emb:
            return []
        if self._store is not None:
            rows = self._store.search(query_emb, limit)
            return [
                SearchResult(id=doc_id, score=1.0 - distance)
                for doc_id, distance in rows
            ]
        if not self._embeddings:
            return []
        scored = [
            (doc_id, _cosine_similarity(query_emb, emb))
            for doc_id, emb in self._embeddings.items()
        ]
        scored.sort(key=lambda x: x[1], reverse=True)
        return [
            SearchResult(id=doc_id, score=score) for doc_id, score in scored[:limit]
        ]

    async def add_document(self, doc: Document) -> None:
        content = doc.content[: self.MAX_CONTENT_CHARS]
        if self._store is not None:
            cached = self._store.get(doc.id, content)
            if cached is not None:
                self._documents[doc.id] = doc
                return
            try:
                embs = await self._client.embed([content])
            except Exception as e:
                logger.warning("Embedding failed for doc %s: %s", doc.id, e)
                self._documents[doc.id] = doc
                return
            if embs[0]:
                self._store.put(doc.id, content, embs[0])
            self._documents[doc.id] = doc
            return
        try:
            embs = await self._client.embed([content])
        except Exception as e:
            logger.warning("Embedding failed for doc %s: %s", doc.id, e)
            self._documents[doc.id] = doc
            return
        if embs[0]:
            self._embeddings[doc.id] = embs[0]
        self._documents[doc.id] = doc

    def remove_document(self, doc_id: str) -> None:
        self._embeddings.pop(doc_id, None)
        self._documents.pop(doc_id, None)
        if self._store is not None:
            self._store.remove(doc_id)

    async def _ensure_indexed(self) -> None:
        if self._indexed:
            return
        docs = list(self._documents.values())

        # Load cached embeddings first
        uncached: list[Document] = []
        for doc in docs:
            content = doc.content[: self.MAX_CONTENT_CHARS]
            if self._store is not None:
                cached = self._store.get(doc.id, content)
                if cached is not None:
                    continue
            uncached.append(doc)

        # Only embed uncached documents
        for i in range(0, len(uncached), self.BATCH_SIZE):
            batch = uncached[i : i + self.BATCH_SIZE]
            contents = [d.content[: self.MAX_CONTENT_CHARS] for d in batch]
            try:
                embs = await self._client.embed(contents)
            except Exception as e:
                logger.warning("Batch embedding failed: %s", e)
                continue
            if self._store is not None:
                batch_items = [
                    (doc.id, doc.content[: self.MAX_CONTENT_CHARS], emb)
                    for doc, emb in zip(batch, embs)
                    if emb
                ]
                self._store.put_batch(batch_items)
            else:
                for doc, emb in zip(batch, embs):
                    if emb:
                        self._embeddings[doc.id] = emb

        self._indexed = True


def _cosine_similarity(a: list[float], b: list[float]) -> float:
    if not a or not b:
        return 0.0
    dot = sum(x * y for x, y in zip(a, b))
    norm_a = math.sqrt(sum(x * x for x in a))
    norm_b = math.sqrt(sum(x * x for x in b))
    denom = norm_a * norm_b
    return dot / denom if denom > 0 else 0.0
