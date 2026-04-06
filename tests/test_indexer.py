# tests/test_indexer.py
import os
import time
import pytest
from pathlib import Path
from remem.indexer import FileIndexer


@pytest.fixture
def tmp_tree(tmp_path):
    (tmp_path / "readme.md").write_text("# Hello World")
    (tmp_path / "app.ts").write_text("const x = 1;")
    (tmp_path / "style.xyz").write_text("body { color: red; }")  # not indexed
    sub = tmp_path / "sub"
    sub.mkdir()
    (sub / "utils.js").write_text("export function foo() {}")
    nm = tmp_path / "node_modules"
    nm.mkdir()
    (nm / "lib.js").write_text("should be excluded")
    return tmp_path


@pytest.mark.asyncio
async def test_indexes_supported_extensions(tmp_tree):
    indexer = FileIndexer(str(tmp_tree))
    docs = await indexer.index()
    paths = {d.path for d in docs}
    assert any(p.endswith("readme.md") for p in paths)
    assert any(p.endswith("app.ts") for p in paths)
    assert any(p.endswith("utils.js") for p in paths)
    assert not any(p.endswith("style.xyz") for p in paths)


@pytest.mark.asyncio
async def test_excludes_node_modules(tmp_tree):
    indexer = FileIndexer(str(tmp_tree))
    docs = await indexer.index()
    paths = {d.path for d in docs}
    # Check path *components* to avoid false positives from test function name in tmp_path
    assert not any("node_modules" in Path(p).parts for p in paths)


@pytest.mark.asyncio
async def test_stable_ids(tmp_tree):
    ids1 = sorted(d.id for d in await FileIndexer(str(tmp_tree)).index())
    ids2 = sorted(d.id for d in await FileIndexer(str(tmp_tree)).index())
    assert ids1 == ids2


@pytest.mark.asyncio
async def test_update_file(tmp_tree):
    indexer = FileIndexer(str(tmp_tree))
    await indexer.index()
    new_file = tmp_tree / "new.md"
    new_file.write_text("new content")
    await indexer.update_file(str(new_file))
    assert any(d.path == str(new_file) for d in indexer.get_documents())


@pytest.mark.asyncio
async def test_remove_file(tmp_tree):
    indexer = FileIndexer(str(tmp_tree))
    docs = await indexer.index()
    md_doc = next(d for d in docs if d.path.endswith("readme.md"))
    await indexer.remove_file(md_doc.path)
    assert md_doc.id not in {d.id for d in indexer.get_documents()}


@pytest.mark.asyncio
async def test_index_additional(tmp_tree, tmp_path):
    extra_dir = tmp_path / "extra"
    extra_dir.mkdir()
    (extra_dir / "extra.md").write_text("extra content")
    indexer = FileIndexer(str(tmp_tree))
    await indexer.index()
    await indexer.index_additional(str(extra_dir))
    assert any(d.path.endswith("extra.md") for d in indexer.get_documents())


# --- summarize_md_files tests ---


@pytest.fixture
def md_tree(tmp_path):
    """Create a directory tree with various .md files for summarize tests."""
    (tmp_path / "README.md").write_text(
        "# Project Overview\n\nThis is the main project readme with details.\n\nMore content."
    )
    (tmp_path / "CHANGELOG.md").write_text(
        "# Changelog\n\n## v1.0.0\n\nInitial release of the project."
    )
    sub = tmp_path / "docs"
    sub.mkdir()
    (sub / "guide.md").write_text(
        "# User Guide\n\nLearn how to use this tool effectively.\n\nStep 1: Install."
    )
    (sub / "not_markdown.txt").write_text("This is not a markdown file.")
    # File with no heading — should fallback to filename as title
    (tmp_path / "notes.md").write_text(
        "Just some notes without a heading.\n\nParagraph two."
    )
    # Empty .md file
    (tmp_path / "empty.md").write_text("")
    # Nested excluded dir
    nm = tmp_path / "node_modules"
    nm.mkdir()
    (nm / "dep.md").write_text("# Dep\n\nShould be excluded.")
    return tmp_path


def test_summarize_md_files_returns_correct_entries(md_tree):
    indexer = FileIndexer(str(md_tree))
    results = indexer.summarize_md_files(str(md_tree))
    rel_paths = [r[0] for r in results]
    # Should include .md files, not .txt
    assert "README.md" in rel_paths
    assert "CHANGELOG.md" in rel_paths
    assert os.path.join("docs", "guide.md") in rel_paths
    assert "notes.md" in rel_paths
    assert "empty.md" in rel_paths
    # Should NOT include .txt or node_modules
    assert "not_markdown.txt" not in rel_paths
    assert not any("node_modules" in p for p in rel_paths)


def test_summarize_md_files_extracts_title_and_paragraph(md_tree):
    indexer = FileIndexer(str(md_tree))
    results = indexer.summarize_md_files(str(md_tree))
    result_map = {r[0]: (r[1], r[2]) for r in results}
    # README.md: title from heading, first para extracted
    title, para = result_map["README.md"]
    assert title == "Project Overview"
    assert "main project readme" in para
    # guide.md
    title, para = result_map[os.path.join("docs", "guide.md")]
    assert title == "User Guide"
    assert "Learn how" in para


def test_summarize_md_files_fallback_title(md_tree):
    indexer = FileIndexer(str(md_tree))
    results = indexer.summarize_md_files(str(md_tree))
    result_map = {r[0]: (r[1], r[2]) for r in results}
    # notes.md has no heading — should use filename stem
    title, _ = result_map["notes.md"]
    assert title == "notes"


def test_summarize_md_files_nonexistent_dir(md_tree):
    indexer = FileIndexer(str(md_tree))
    results = indexer.summarize_md_files("/nonexistent/path/that/does/not/exist")
    assert results == []


def test_summarize_md_files_sorted_within_dirs(md_tree):
    indexer = FileIndexer(str(md_tree))
    results = indexer.summarize_md_files(str(md_tree))
    # Files within the same directory level should be sorted
    top_level = [r[0] for r in results if os.sep not in r[0]]
    assert top_level == sorted(top_level)


# --- Expanded INDEXED_EXTENSIONS tests ---


def test_new_extensions_included():
    """Verify expanded file extensions are indexed."""
    from remem.types import INDEXED_EXTENSIONS

    new_exts = {
        ".go",
        ".rs",
        ".java",
        ".yaml",
        ".yml",
        ".toml",
        ".html",
        ".css",
        ".sql",
        ".sh",
        ".c",
        ".cpp",
        ".tf",
        ".swift",
        ".kt",
        ".proto",
    }
    for ext in new_exts:
        assert ext in INDEXED_EXTENSIONS, f"{ext} should be in INDEXED_EXTENSIONS"


def test_env_excluded_from_indexed_extensions():
    """Security: .env files must NOT be indexed to prevent secrets exposure."""
    from remem.types import INDEXED_EXTENSIONS

    assert ".env" not in INDEXED_EXTENSIONS, (
        ".env must not be in INDEXED_EXTENSIONS (secrets exposure risk)"
    )


@pytest.mark.asyncio
async def test_indexer_picks_up_new_extensions(tmp_path):
    """FileIndexer should index files with newly added extensions."""
    (tmp_path / "main.go").write_text("package main")
    (tmp_path / "config.yaml").write_text("key: value")
    (tmp_path / "schema.sql").write_text("CREATE TABLE test (id INT);")
    (tmp_path / "ignored.xyz").write_text("should not be indexed")

    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()

    paths = {d.path for d in docs}
    assert any("main.go" in p for p in paths)
    assert any("config.yaml" in p for p in paths)
    assert any("schema.sql" in p for p in paths)
    assert not any(".xyz" in p for p in paths)


# --- Chunking integration tests ---

LARGE_MD_CONTENT = (
    "# Section 1\n\nContent for section one is here with details.\n\n"
    "# Section 2\n\nContent for section two is here with details.\n\n"
    "# Section 3\n\nContent for section three is here with details.\n\n"
    "# Section 4\n\nContent for section four is here with details.\n\n"
    "# Section 5\n\nContent for section five is here with details."
)


@pytest.fixture
def chunking_tree(tmp_path):
    """Tree with a large file (>100 chars) and a small file."""
    (tmp_path / "large.md").write_text(LARGE_MD_CONTENT)
    (tmp_path / "small.md").write_text("# Small\n\nTiny.")
    return tmp_path


@pytest.mark.asyncio
async def test_large_file_gets_chunked(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    docs = await indexer.index()
    chunk_docs = [d for d in docs if d.parent_id]
    assert len(chunk_docs) >= 2, "Large file should produce multiple chunks"


@pytest.mark.asyncio
async def test_small_file_not_chunked(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    docs = await indexer.index()
    small_docs = [d for d in docs if d.path.endswith("small.md")]
    # Small file: one parent doc, no chunks
    assert len(small_docs) == 1
    assert small_docs[0].parent_id == ""


@pytest.mark.asyncio
async def test_chunk_id_format(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    docs = await indexer.index()
    chunk_docs = [d for d in docs if d.parent_id]
    for doc in chunk_docs:
        assert "__chunk_" in doc.id, f"Chunk ID should contain '__chunk_': {doc.id}"


@pytest.mark.asyncio
async def test_parent_id_set_correctly(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    docs = await indexer.index()
    chunk_docs = [d for d in docs if d.parent_id]
    parent_ids = {d.parent_id for d in chunk_docs}
    # All chunks from same file should share the same parent_id
    assert len(parent_ids) == 1
    # Parent doc should also be in the cache
    parent_doc = next((d for d in docs if d.id == list(parent_ids)[0]), None)
    assert parent_doc is not None
    assert parent_doc.parent_id == ""


@pytest.mark.asyncio
async def test_parent_doc_has_full_content(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    docs = await indexer.index()
    parent = next(d for d in docs if d.path.endswith("large.md") and not d.parent_id)
    assert parent.content == LARGE_MD_CONTENT


@pytest.mark.asyncio
async def test_update_file_rechunks(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    await indexer.index()
    # Update large.md with different content
    large_file = chunking_tree / "large.md"
    new_content = (
        "# New A\n\nNew section A content.\n\n# New B\n\nNew section B content."
    )
    large_file.write_text(new_content)
    await indexer.update_file(str(large_file))
    docs = indexer.get_documents()
    # Old chunks should be gone, new parent with full content
    parent = next(d for d in docs if d.path.endswith("large.md") and not d.parent_id)
    assert parent.content == new_content


@pytest.mark.asyncio
async def test_remove_file_removes_chunks(chunking_tree):
    indexer = FileIndexer(str(chunking_tree), max_chunk_chars=100)
    await indexer.index()
    large_path = str(chunking_tree / "large.md")
    await indexer.remove_file(large_path)
    docs = indexer.get_documents()
    # No docs should reference the large file
    assert not any(d.path.endswith("large.md") for d in docs)
    # No orphaned chunks
    assert not any("large" in d.id for d in docs if d.parent_id)


# --- Feature C: Content-Type Tagging ---


class TestContentTypeTagging:
    def test_code_extensions(self):
        """Code file extensions should be tagged as 'code'."""
        from remem.indexer import _get_content_type

        assert _get_content_type(".py") == "code"
        assert _get_content_type(".ts") == "code"
        assert _get_content_type(".js") == "code"
        assert _get_content_type(".go") == "code"
        assert _get_content_type(".rs") == "code"
        assert _get_content_type(".java") == "code"
        assert _get_content_type(".sql") == "code"
        assert _get_content_type(".yaml") == "code"

    def test_prose_extensions(self):
        """Prose file extensions should be tagged as 'prose'."""
        from remem.indexer import _get_content_type

        assert _get_content_type(".md") == "prose"
        assert _get_content_type(".txt") == "prose"
        assert _get_content_type(".rst") == "prose"
        assert _get_content_type(".html") == "prose"
        assert _get_content_type(".css") == "prose"

    def test_unknown_extension(self):
        """Unknown extensions return empty string."""
        from remem.indexer import _get_content_type

        assert _get_content_type(".xyz") == ""


# --- Feature H: JSON Indexing ---


class TestJsonIndexing:
    @pytest.mark.asyncio
    async def test_json_files_indexed(self, tmp_path):
        """JSON files should be indexed using chunk_json."""
        import json

        data = {"config": {"key": "value"}, "name": "test-project"}
        (tmp_path / "config.json").write_text(json.dumps(data))
        indexer = FileIndexer(str(tmp_path))
        docs = await indexer.index()
        # Should have at least one document from the JSON file
        json_docs = [d for d in docs if d.path.endswith("config.json")]
        assert len(json_docs) >= 1

    @pytest.mark.asyncio
    async def test_json_content_searchable(self, tmp_path):
        """JSON content should be in document content for searching."""
        import json

        data = {"database": {"host": "localhost", "port": 5432}}
        (tmp_path / "db.json").write_text(json.dumps(data))
        indexer = FileIndexer(str(tmp_path))
        docs = await indexer.index()
        all_content = " ".join(d.content for d in docs)
        assert "localhost" in all_content

    @pytest.mark.asyncio
    async def test_invalid_json_handled_gracefully(self, tmp_path):
        """Invalid JSON files should be handled without crashing."""
        (tmp_path / "bad.json").write_text("{ not valid json }")
        indexer = FileIndexer(str(tmp_path))
        docs = await indexer.index()
        # Should still index something (fallback to text) or skip gracefully
        # No crash is the key requirement


@pytest.mark.asyncio
async def test_json_update_preserves_json_derived_lifecycle(tmp_path):
    """Updating JSON should keep derived __json docs and drop stale ones."""
    import json

    json_path = tmp_path / "config.json"
    json_path.write_text(json.dumps({"service": {"name": "alpha", "port": 8080}}))

    indexer = FileIndexer(str(tmp_path))
    await indexer.index()
    before = [d for d in indexer.get_documents() if d.path == str(json_path)]
    before_ids = {d.id for d in before}
    assert before_ids
    assert all("__json_" in did for did in before_ids)

    json_path.write_text(json.dumps({"service": {"name": "beta"}}))
    await indexer.update_file(str(json_path))

    after = [d for d in indexer.get_documents() if d.path == str(json_path)]
    after_ids = {d.id for d in after}

    assert after_ids
    assert all("__json_" in did for did in after_ids)
    # Ensure stale payload from previous expansion is gone.
    assert all("alpha" not in d.content for d in after)


@pytest.mark.asyncio
async def test_remove_file_removes_json_derived_documents(tmp_path):
    """Removing a JSON file should remove all derived __json documents."""
    import json

    json_path = tmp_path / "data.json"
    json_path.write_text(json.dumps({"items": [{"id": 1, "name": "a"}]}))

    indexer = FileIndexer(str(tmp_path))
    await indexer.index()
    assert any(d.path == str(json_path) for d in indexer.get_documents())

    await indexer.remove_file(str(json_path))

    remaining = [d for d in indexer.get_documents() if d.path == str(json_path)]
    assert remaining == []


@pytest.mark.asyncio
async def test_indexed_document_exposes_freshness_metadata_fields(tmp_path):
    """Indexed docs should carry indexed_at + freshness metadata signals."""
    md_path = tmp_path / "fresh.md"
    md_path.write_text("# Fresh\n\nhello")

    indexer = FileIndexer(str(tmp_path))
    docs = await indexer.index()
    doc = next(d for d in docs if d.path == str(md_path))

    assert doc.indexed_at > 0
    assert doc.modified_at > 0
    assert doc.freshness_bucket in {"fresh", "recent", "aging", "stale"}
    assert doc.retention_signal in {"active", "review", "archive-candidate"}


def test_freshness_signal_derivation_handles_recent_and_stale_documents():
    """Freshness derivation should classify both recent and stale timestamps."""
    from remem.indexer import derive_freshness_signals

    now = int(time.time())

    recent_bucket, recent_signal = derive_freshness_signals(
        modified_at=now - 60,
        indexed_at=now,
    )
    assert recent_bucket in {"fresh", "recent"}
    assert recent_signal == "active"

    stale_bucket, stale_signal = derive_freshness_signals(
        modified_at=now - (120 * 24 * 60 * 60),
        indexed_at=now,
    )
    assert stale_bucket == "stale"
    assert stale_signal == "archive-candidate"
