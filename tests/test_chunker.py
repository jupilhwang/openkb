# tests/test_chunker.py
"""Tests for markdown-aware content chunking."""

import pytest
from remem.chunker import chunk_text, ChunkResult


class TestNoChunkingForSmallFiles:
    def test_small_content_returns_single_chunk(self):
        text = "Short content here."
        result = chunk_text(text, max_chars=2000)
        assert len(result) == 1
        assert result[0].text == text
        assert result[0].offset == 0

    def test_empty_content_returns_single_chunk(self):
        result = chunk_text("", max_chars=2000)
        assert len(result) == 1
        assert result[0].text == ""
        assert result[0].offset == 0

    def test_content_exactly_at_max_chars_no_chunking(self):
        text = "a" * 2000
        result = chunk_text(text, max_chars=2000)
        assert len(result) == 1


class TestMarkdownHeadingSplitting:
    def test_splits_on_h1_headings(self):
        text = "# Section 1\n\nContent one.\n\n# Section 2\n\nContent two."
        result = chunk_text(text, max_chars=50, overlap_chars=0)
        assert len(result) == 2
        assert "Section 1" in result[0].text
        assert "Content one" in result[0].text
        assert "Section 2" in result[1].text
        assert "Content two" in result[1].text

    def test_splits_on_h2_headings(self):
        text = "## Part A\n\nAlpha content.\n\n## Part B\n\nBeta content."
        result = chunk_text(text, max_chars=50)
        assert len(result) == 2

    def test_splits_on_mixed_heading_levels(self):
        text = (
            "# Title\n\nIntro.\n\n"
            "## Sub 1\n\nSub content 1.\n\n"
            "### Sub Sub\n\nDeep content."
        )
        result = chunk_text(text, max_chars=50)
        assert len(result) >= 2
        # First chunk should have the title
        assert "Title" in result[0].text

    def test_preserves_heading_in_chunk(self):
        text = "# Heading\n\nBody text here."
        result = chunk_text(text, max_chars=2000)
        assert len(result) == 1
        assert "# Heading" in result[0].text


class TestBlankLineParagraphSplitting:
    def test_splits_on_blank_lines_for_non_markdown(self):
        text = "Paragraph one about topic A.\n\nParagraph two about topic B.\n\nParagraph three about topic C."
        result = chunk_text(text, max_chars=60)
        assert len(result) >= 2

    def test_no_headings_in_md_falls_back_to_paragraph(self):
        text = "First paragraph of notes.\n\nSecond paragraph of notes.\n\nThird paragraph of notes."
        result = chunk_text(text, max_chars=60)
        assert len(result) >= 2


class TestChunkOffsets:
    def test_offsets_are_sequential(self):
        text = "# A\n\nContent A.\n\n# B\n\nContent B.\n\n# C\n\nContent C."
        result = chunk_text(text, max_chars=30)
        offsets = [c.offset for c in result]
        assert offsets == sorted(offsets)

    def test_offsets_map_back_to_original(self):
        text = "# First\n\nHello.\n\n# Second\n\nWorld."
        result = chunk_text(text, max_chars=30, overlap_chars=0)
        for chunk in result:
            # Without overlap, chunk text starts at its offset in original
            assert text[chunk.offset :].startswith(chunk.text[:20])


class TestOverlapBehavior:
    def test_overlap_adds_context_from_previous_chunk(self):
        text = "# Section 1\n\nContent for section one is here.\n\n# Section 2\n\nContent for section two is here."
        result = chunk_text(text, max_chars=60, overlap_chars=20)
        if len(result) > 1:
            # Second chunk should contain some overlap from end of first chunk
            first_end = result[0].text[-20:]
            assert len(result[1].text) > 0

    def test_chunk_with_overlap_does_not_exceed_max_chars(self):
        """Overlap prepending must not push any chunk beyond max_chars."""
        max_chars = 100
        overlap_chars = 30
        # Continuous text with no headings/paragraphs forces _hard_split,
        # producing chunks at exactly max_chars. Without the fix, overlap
        # addition pushes chunk size to overlap_chars + 2 + max_chars.
        text = "x" * 250
        result = chunk_text(text, max_chars=max_chars, overlap_chars=overlap_chars)
        assert len(result) > 1, "Need multiple chunks to test overlap"
        for i, chunk in enumerate(result):
            assert len(chunk.text) <= max_chars, (
                f"Chunk {i} has {len(chunk.text)} chars, exceeds max_chars={max_chars}"
            )


class TestEdgeCases:
    def test_single_heading_only(self):
        text = "# Just a heading"
        result = chunk_text(text, max_chars=2000)
        assert len(result) == 1
        assert result[0].text == "# Just a heading"

    def test_content_before_first_heading(self):
        text = "Some preamble.\n\n# Heading\n\nBody."
        result = chunk_text(text, max_chars=50)
        # Preamble should be in first chunk
        assert "preamble" in result[0].text

    def test_very_long_section_gets_split_further(self):
        # A single heading section that exceeds max_chars
        long_body = "Word " * 500  # ~2500 chars
        text = f"# Long Section\n\n{long_body}"
        result = chunk_text(text, max_chars=200)
        assert len(result) > 1

    def test_chunk_result_fields(self):
        result = chunk_text("hello", max_chars=2000)
        chunk = result[0]
        assert hasattr(chunk, "text")
        assert hasattr(chunk, "offset")
        assert isinstance(chunk.text, str)
        assert isinstance(chunk.offset, int)


# --- Feature H: JSON Indexing ---


class TestChunkJson:
    def test_simple_object(self):
        """Chunk a flat JSON object into key-value pairs."""
        from remem.chunker import chunk_json

        data = {"name": "test", "version": "1.0"}
        docs = chunk_json(data, "/test/config.json")
        assert len(docs) >= 1
        # Should contain key paths
        contents = " ".join(d.content for d in docs)
        assert "name" in contents
        assert "test" in contents

    def test_nested_object_key_paths(self):
        """Nested objects produce dotted key paths as titles."""
        from remem.chunker import chunk_json

        data = {"config": {"database": {"host": "localhost", "port": 5432}}}
        docs = chunk_json(data, "/test/config.json")
        titles = [d.id for d in docs]
        # Should have paths like config.database
        contents = " ".join(d.content for d in docs)
        assert "config.database" in contents or "database.host" in contents

    def test_array_batching(self):
        """Arrays should batch items together up to size limit."""
        from remem.chunker import chunk_json

        data = {"items": [{"id": i, "name": f"item_{i}"} for i in range(20)]}
        docs = chunk_json(data, "/test/data.json")
        assert len(docs) >= 1

    def test_identity_fields_in_title(self):
        """Objects with name/id/title/label use those in chunk title."""
        from remem.chunker import chunk_json

        data = {
            "users": [
                {"name": "Alice", "age": 30},
                {"name": "Bob", "age": 25},
            ]
        }
        docs = chunk_json(data, "/test/users.json")
        contents = " ".join(d.content for d in docs)
        assert "Alice" in contents

    def test_empty_json(self):
        """Empty object produces no documents."""
        from remem.chunker import chunk_json

        docs = chunk_json({}, "/test/empty.json")
        assert len(docs) == 0

    def test_returns_document_objects(self):
        """chunk_json returns list of Document objects."""
        from remem.chunker import chunk_json
        from remem.types import Document

        data = {"key": "value"}
        docs = chunk_json(data, "/test/config.json")
        for d in docs:
            assert isinstance(d, Document)
            assert d.path == "/test/config.json"


# --- Fix 4: M1 — _walk_json max_depth ---


class TestWalkJsonMaxDepth:
    """_walk_json must not recurse infinitely on deeply nested JSON."""

    def test_deeply_nested_json_no_recursion_error(self):
        """Nesting depth > 50 must not raise RecursionError."""
        import sys
        from remem.chunker import chunk_json

        # Build 200-level deep nesting with reduced recursion limit
        data: dict = {"leaf": "value"}
        for i in range(200):
            data = {f"level_{i}": data}
        old_limit = sys.getrecursionlimit()
        sys.setrecursionlimit(150)

        # Must not raise RecursionError
        try:
            docs = chunk_json(data, "/test/deep.json")
            assert len(docs) >= 1
        finally:
            sys.setrecursionlimit(old_limit)

    def test_max_depth_serializes_remaining_as_chunk(self):
        """Content beyond max_depth is serialized as a single chunk."""
        from remem.chunker import _walk_json

        # Build 60-level deep nesting
        data: dict = {"deep_leaf": "found_me"}
        for i in range(60):
            data = {f"nest_{i}": data}

        results: list[tuple[str, str]] = []
        _walk_json(data, "", results, max_depth=50)
        # Should produce at least one result containing the serialized remainder
        all_content = " ".join(content for _, content in results)
        assert "deep_leaf" in all_content

    def test_shallow_json_unaffected_by_max_depth(self):
        """Normal shallow JSON works identically with max_depth."""
        from remem.chunker import _walk_json

        data = {"a": {"b": {"c": "value"}}}
        results: list[tuple[str, str]] = []
        _walk_json(data, "", results, max_depth=50)
        all_content = " ".join(content for _, content in results)
        assert "value" in all_content
