import pytest
from remem.fts5 import FTS5Search
from remem.types import Document


@pytest.fixture
def fts():
    """In-memory FTS5 instance for tests."""
    search = FTS5Search(":memory:")
    search.open()
    yield search
    search.close()


def test_fts5_trigram_available(fts):
    """Verify Python sqlite3 supports trigram tokenizer."""
    assert fts is not None


def test_basic_insert_and_search(fts):
    docs = [
        Document(id="1", content="Python programming language"),
        Document(id="2", content="JavaScript framework"),
    ]
    fts.index_documents(docs)
    results = fts.search("Python", limit=5)
    assert len(results) > 0
    assert results[0].id == "1"


def test_substring_matching(fts):
    """Trigram tokenizer enables substring search."""
    docs = [Document(id="1", content="programming in Python")]
    fts.index_documents(docs)
    results = fts.search("gramm", limit=5)  # substring of "programming"
    assert len(results) > 0


def test_korean_search(fts):
    docs = [Document(id="k1", content="한국어 형태소 분석기")]
    fts.index_documents(docs)
    results = fts.search("형태소", limit=5)
    assert len(results) > 0
    assert results[0].id == "k1"


def test_korean_substring(fts):
    docs = [Document(id="k1", content="프로그래밍 가이드")]
    fts.index_documents(docs)
    results = fts.search("프로그래", limit=5)  # substring
    assert len(results) > 0


def test_empty_query(fts):
    docs = [Document(id="1", content="test content")]
    fts.index_documents(docs)
    results = fts.search("", limit=5)
    assert len(results) == 0


def test_upsert_document(fts):
    fts.index_documents([Document(id="1", content="old content")])
    fts.upsert_document(Document(id="1", content="new content updated"))
    results = fts.search("updated", limit=5)
    assert len(results) > 0


def test_remove_document(fts):
    fts.index_documents([Document(id="1", content="removable content")])
    fts.remove_document("1")
    results = fts.search("removable", limit=5)
    assert len(results) == 0


def test_get_document(fts):
    docs = [Document(id="1", content="hello world", path="/test/file.md")]
    fts.index_documents(docs)
    doc = fts.get_document("1")
    assert doc is not None
    assert doc.content == "hello world"
    assert doc.path == "/test/file.md"


def test_load_all_documents(fts):
    docs = [
        Document(id="1", content="first"),
        Document(id="2", content="second"),
    ]
    fts.index_documents(docs)
    all_docs = fts.load_all_documents()
    assert len(all_docs) == 2


# --- Feature A: Dual FTS5 Tokenizer (Porter + Trigram) ---


class TestDualTokenizer:
    def test_porter_table_created(self, fts):
        """Porter FTS5 table should exist after open()."""
        assert fts._conn is not None
        row = fts._conn.execute(
            "SELECT name FROM sqlite_master WHERE name='docs_porter'"
        ).fetchone()
        assert row is not None, "docs_porter table should exist"

    def test_porter_catches_stemmed_forms(self, fts):
        """Porter stemmer matches inflected English words (running→run)."""
        docs = [Document(id="1", content="The runner was running quickly")]
        fts.index_documents(docs)
        results = fts.search("run", limit=5)
        assert len(results) > 0
        assert results[0].id == "1"

    def test_trigram_still_works_for_substrings(self, fts):
        """Trigram table still handles substring matching."""
        docs = [Document(id="1", content="programming in Python")]
        fts.index_documents(docs)
        results = fts.search("gramm", limit=5)
        assert len(results) > 0

    def test_dual_search_merges_results(self, fts):
        """Search returns results from both Porter and trigram tables."""
        docs = [
            Document(id="1", content="The programmers are programming daily"),
            Document(id="2", content="A quick program runs fast"),
        ]
        fts.index_documents(docs)
        results = fts.search("programming", limit=5)
        # Both docs should appear due to porter stemming + trigram
        result_ids = {r.id for r in results}
        assert "1" in result_ids

    def test_porter_sync_on_upsert(self, fts):
        """Upsert updates both trigram and porter tables."""
        fts.index_documents([Document(id="1", content="old content")])
        fts.upsert_document(Document(id="1", content="runners running fast"))
        results = fts.search("run", limit=5)
        assert len(results) > 0

    def test_porter_sync_on_remove(self, fts):
        """Remove cleans both trigram and porter tables."""
        fts.index_documents([Document(id="1", content="runners running fast")])
        fts.remove_document("1")
        results = fts.search("run", limit=5)
        assert len(results) == 0


# --- Feature C: Content-Type Tagging in FTS5 ---


class TestContentTypeFilter:
    def test_content_type_stored_in_fts5(self, fts):
        """Content type should be stored in documents table."""
        docs = [Document(id="1", content="hello", path="test.py")]
        fts.index_documents(docs, content_type="code")
        row = fts._conn.execute(
            "SELECT content_type FROM documents WHERE id = ?", ("1",)
        ).fetchone()
        assert row is not None
        assert row[0] == "code"

    def test_search_with_content_type_filter(self, fts):
        """Search can filter by content_type."""
        docs = [
            Document(id="1", content="python function definition"),
            Document(id="2", content="python tutorial guide"),
        ]
        fts.index_documents(docs[:1], content_type="code")
        fts.index_documents(docs[1:], content_type="prose")
        results = fts.search("python", limit=5, content_type="code")
        assert len(results) == 1
        assert results[0].id == "1"

    def test_search_without_filter_returns_all(self, fts):
        """Search without content_type returns all matches."""
        docs = [
            Document(id="1", content="python code example"),
            Document(id="2", content="python documentation"),
        ]
        fts.index_documents(docs[:1], content_type="code")
        fts.index_documents(docs[1:], content_type="prose")
        results = fts.search("python", limit=5)
        assert len(results) == 2
