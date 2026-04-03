# tests/test_semantic.py
import pytest
from remem.semantic import SemanticSearch, EmbeddingClient
from remem.types import Document


class MockEmbeddingClient(EmbeddingClient):
    """Deterministic hash-based fake embeddings (128-dim, normalized)."""

    async def embed(self, texts: list[str]) -> list[list[float]]:
        import math

        results = []
        for text in texts:
            vec = [0.0] * 128
            for i, ch in enumerate(text[:128]):
                vec[i % 128] += ord(ch) / 1000.0
            norm = math.sqrt(sum(v * v for v in vec))
            if norm > 0:
                vec = [v / norm for v in vec]
            results.append(vec)
        return results


@pytest.fixture
def docs():
    return [
        Document(id="1", content="Python programming language"),
        Document(id="2", content="JavaScript framework tutorial"),
        Document(id="3", content="Python data science"),
    ]


@pytest.mark.asyncio
async def test_basic_semantic_search(docs):
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client)
    results = await search.search("Python", limit=5)
    assert len(results) > 0


@pytest.mark.asyncio
async def test_returns_scores(docs):
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client)
    results = await search.search("Python", limit=5)
    for r in results:
        assert -1.0 <= r.score <= 1.0


@pytest.mark.asyncio
async def test_limit_respected(docs):
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client)
    results = await search.search("Python", limit=1)
    assert len(results) <= 1


@pytest.mark.asyncio
async def test_empty_corpus():
    client = MockEmbeddingClient()
    search = SemanticSearch([], client)
    results = await search.search("anything", limit=5)
    assert len(results) == 0


@pytest.mark.asyncio
async def test_add_document(docs):
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client)
    await search._ensure_indexed()
    new_doc = Document(id="4", content="Rust systems programming")
    await search.add_document(new_doc)
    results = await search.search("Rust", limit=5)
    assert any(r.id == "4" for r in results)


@pytest.mark.asyncio
async def test_remove_document(docs):
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client)
    await search._ensure_indexed()
    search.remove_document("1")
    results = await search.search("Python", limit=5)
    assert not any(r.id == "1" for r in results)


@pytest.mark.asyncio
async def test_index_populates_store(tmp_path):
    """SemanticSearch.index should write embeddings to store."""
    from remem.vector_store import VectorStore

    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    client = MockEmbeddingClient()
    docs = [Document(id="d1", content="hello world", path="/a")]
    search = SemanticSearch(docs, client, store=store)

    await search._ensure_indexed()

    assert store.get("d1", "hello world") is not None
    store.close()


@pytest.mark.asyncio
async def test_index_uses_stored_embeddings(tmp_path):
    """Second SemanticSearch instance should load from store, not call client."""
    from remem.vector_store import VectorStore

    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    client = MockEmbeddingClient()
    docs = [Document(id="d1", content="hello world", path="/a")]

    search1 = SemanticSearch(docs, client, store=store)
    await search1._ensure_indexed()

    # Track embed calls on a new client
    call_count = 0
    original_embed = client.embed

    async def counting_embed(texts):
        nonlocal call_count
        call_count += len(texts)
        return await original_embed(texts)

    client.embed = counting_embed

    search2 = SemanticSearch(docs, client, store=store)
    await search2._ensure_indexed()

    # Cache hit: embed should NOT have been called for docs
    assert call_count == 0

    results = await search2.search("hello", limit=1)
    assert len(results) == 1
    store.close()


@pytest.mark.asyncio
async def test_add_document_uses_store(tmp_path):
    """add_document should populate store and use it on next call."""
    from remem.vector_store import VectorStore

    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    client = MockEmbeddingClient()
    search = SemanticSearch([], client, store=store)
    await search._ensure_indexed()

    doc = Document(id="new1", content="fresh document")
    await search.add_document(doc)

    assert store.get("new1", "fresh document") is not None
    store.close()


@pytest.mark.asyncio
async def test_remove_document_clears_store(tmp_path):
    """remove_document should also remove from store."""
    from remem.vector_store import VectorStore

    store = VectorStore(db_path=str(tmp_path / "test.sqlite"))
    client = MockEmbeddingClient()
    docs = [Document(id="d1", content="test content")]
    search = SemanticSearch(docs, client, store=store)
    await search._ensure_indexed()

    search.remove_document("d1")
    assert store.get("d1", "test content") is None
    store.close()


@pytest.mark.asyncio
async def test_no_store_still_works(docs):
    """SemanticSearch works normally when store=None (backward compat)."""
    client = MockEmbeddingClient()
    search = SemanticSearch(docs, client, store=None)
    results = await search.search("Python", limit=5)
    assert len(results) > 0


# --- FIX-2: Unhandled Ollama HTTP error tests ---


class FailingEmbeddingClient(EmbeddingClient):
    """Client that always raises on embed(), simulating Ollama being down."""

    async def embed(self, texts: list[str]) -> list[list[float]]:
        raise ConnectionError("Ollama is unreachable")


@pytest.mark.asyncio
async def test_ollama_embed_returns_empty_on_http_error():
    """OllamaEmbeddingClient.embed() should return empty lists when HTTP fails."""
    from remem.semantic import OllamaEmbeddingClient

    client = OllamaEmbeddingClient(base_url="http://localhost:99999/v1")
    result = await client.embed(["test text"])
    # Should return list of empty lists, not raise
    assert result == [[]]


@pytest.mark.asyncio
async def test_ollama_embed_returns_empty_for_multiple_texts():
    """OllamaEmbeddingClient.embed() returns correct count of empty lists on failure."""
    from remem.semantic import OllamaEmbeddingClient

    client = OllamaEmbeddingClient(base_url="http://localhost:99999/v1")
    result = await client.embed(["text1", "text2", "text3"])
    assert result == [[], [], []]


@pytest.mark.asyncio
async def test_search_returns_empty_when_embed_fails(docs):
    """SemanticSearch.search() returns empty results when embedding client fails."""
    client = FailingEmbeddingClient()
    search = SemanticSearch(docs, client)
    results = await search.search("Python", limit=5)
    assert results == []


@pytest.mark.asyncio
async def test_add_document_tolerates_embed_failure():
    """SemanticSearch.add_document() doesn't crash when embedding fails."""
    client = FailingEmbeddingClient()
    search = SemanticSearch([], client)
    doc = Document(id="fail_doc", content="will fail to embed")
    # Should not raise
    await search.add_document(doc)


@pytest.mark.asyncio
async def test_ensure_indexed_tolerates_embed_failure():
    """SemanticSearch._ensure_indexed() doesn't crash when embedding fails."""
    client = FailingEmbeddingClient()
    docs = [Document(id="d1", content="test content")]
    search = SemanticSearch(docs, client)
    # Should not raise, should just mark as indexed
    await search._ensure_indexed()
    assert search._indexed is True
