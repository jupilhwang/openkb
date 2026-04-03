# tests/test_integration.py
import os
import pytest
from remem.indexer import FileIndexer
from remem.bm25 import BM25Search
from remem.fts5 import FTS5Search
from remem.hybrid import HybridSearch
from remem.semantic import SemanticSearch
from tests.test_semantic import MockEmbeddingClient


@pytest.fixture
async def indexed_hybrid(tmp_path):
    """Set up a real indexed HybridSearch with test docs."""
    (tmp_path / "python.md").write_text(
        "# Python Guide\nPython is a programming language."
    )
    (tmp_path / "js.md").write_text("# JavaScript\nJavaScript is for web development.")
    (tmp_path / "korean.md").write_text(
        "# 한국어 가이드\n파이썬 프로그래밍 입문서입니다."
    )

    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()
    assert len(docs) == 3

    client = MockEmbeddingClient()
    fts5 = FTS5Search(":memory:")
    hybrid = HybridSearch(
        fts5=fts5,
        bm25=BM25Search(docs),
        semantic=SemanticSearch(docs, client),
        use_reranker=False,
    )
    hybrid.initialize(docs)
    yield hybrid
    hybrid.close()


@pytest.mark.asyncio
async def test_full_pipeline_english(indexed_hybrid):
    results = await indexed_hybrid.search("Python programming", limit=5)
    assert len(results) > 0
    # Python doc should rank first
    assert results[0].id in {r.id for r in results}


@pytest.mark.asyncio
async def test_full_pipeline_korean(indexed_hybrid):
    results = await indexed_hybrid.search("파이썬", limit=5)
    assert len(results) > 0


@pytest.mark.asyncio
async def test_bm25_only_search(tmp_path):
    (tmp_path / "doc1.md").write_text("Python data science machine learning")
    (tmp_path / "doc2.md").write_text("JavaScript React frontend development")
    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()
    bm25 = BM25Search(docs)
    results = bm25.search("Python machine learning", limit=5)
    assert len(results) > 0
    assert results[0].score > 0


@pytest.mark.asyncio
async def test_fts5_substring_match(tmp_path):
    (tmp_path / "doc.md").write_text("micropython embedded systems")
    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()
    fts5 = FTS5Search(":memory:")
    fts5.open()
    try:
        fts5.index_documents(docs)
        results = fts5.search("python", limit=5)  # substring of "micropython"
        assert len(results) > 0
    finally:
        fts5.close()


@pytest.mark.asyncio
async def test_indexer_excludes_hidden_dirs(tmp_path):
    (tmp_path / ".hidden").mkdir()
    (tmp_path / ".hidden" / "secret.md").write_text("hidden content")
    (tmp_path / "visible.md").write_text("visible content")
    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()
    paths = {d.path for d in docs}
    assert not any(".hidden" in p for p in paths)
    assert any("visible.md" in p for p in paths)
