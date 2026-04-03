from remem.bm25 import BM25Search
from remem.types import Document


def _make_docs():
    return [
        Document(id="1", content="Python programming language guide"),
        Document(id="2", content="JavaScript framework tutorial"),
        Document(id="3", content="Python data science with pandas"),
    ]


def test_basic_search():
    bm25 = BM25Search(_make_docs())
    results = bm25.search("Python", limit=5)
    ids = [r.id for r in results]
    assert "1" in ids
    assert "3" in ids


def test_relevance_ordering():
    bm25 = BM25Search(_make_docs())
    results = bm25.search("Python", limit=5)
    ids = [r.id for r in results]
    # JavaScript doc should not appear before Python docs
    if "2" in ids:
        assert ids.index("2") > min(
            ids.index("1") if "1" in ids else 999, ids.index("3") if "3" in ids else 999
        )


def test_korean_search():
    docs = [
        Document(id="k1", content="한국어 형태소 분석기 테스트"),
        Document(id="k2", content="영어 문서 English document"),
    ]
    bm25 = BM25Search(docs)
    results = bm25.search("형태소", limit=5)
    assert len(results) > 0
    assert results[0].id == "k1"


def test_no_results():
    bm25 = BM25Search(_make_docs())
    results = bm25.search("nonexistent_xyz_abc", limit=5)
    assert len(results) == 0


def test_empty_corpus():
    bm25 = BM25Search([])
    results = bm25.search("anything", limit=5)
    assert len(results) == 0


def test_limit_respected():
    bm25 = BM25Search(_make_docs())
    results = bm25.search("Python", limit=1)
    assert len(results) <= 1


def test_add_document():
    bm25 = BM25Search(_make_docs())
    bm25.add_document(Document(id="4", content="Rust systems programming language"))
    results = bm25.search("Rust", limit=5)
    assert any(r.id == "4" for r in results)


def test_remove_document():
    bm25 = BM25Search(_make_docs())
    bm25.remove_document("1")
    results = bm25.search("Python", limit=5)
    assert not any(r.id == "1" for r in results)
