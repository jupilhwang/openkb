# tests/test_fuzzy.py
"""Tests for fuzzy query correction (Feature F)."""

import pytest
from remem.fuzzy import FuzzyCorrector


@pytest.fixture
def corrector():
    """Build a corrector with a small vocabulary."""
    vocab = {
        "python": 5.0,
        "programming": 4.0,
        "language": 3.0,
        "javascript": 4.5,
        "function": 3.5,
        "database": 4.0,
        "framework": 3.0,
        "typescript": 4.2,
        "async": 2.0,
        "await": 2.0,
    }
    return FuzzyCorrector(vocab)


class TestMaxEditDistance:
    def test_short_word_max_1_edit(self, corrector):
        """Words ≤4 chars: max edit distance 1."""
        assert corrector.max_edit_distance("cat") == 1
        assert corrector.max_edit_distance("go") == 1
        assert corrector.max_edit_distance("abcd") == 1

    def test_medium_word_max_2_edits(self, corrector):
        """Words ≤12 chars: max edit distance 2."""
        assert corrector.max_edit_distance("hello") == 2
        assert corrector.max_edit_distance("programming") == 2  # 11 chars
        assert corrector.max_edit_distance("abcdefghijkl") == 2  # 12 chars

    def test_long_word_max_3_edits(self, corrector):
        """Words >12 chars: max edit distance 3."""
        assert corrector.max_edit_distance("abcdefghijklm") == 3  # 13 chars
        assert corrector.max_edit_distance("internationalization") == 3


class TestCorrectTerm:
    def test_exact_match_returns_same(self, corrector):
        """Exact vocabulary match returns the same term."""
        result = corrector.correct_term("python")
        assert result == "python"

    def test_one_char_typo(self, corrector):
        """Single character substitution is corrected."""
        result = corrector.correct_term("pyhton")  # transposition
        assert result == "python"

    def test_missing_char(self, corrector):
        """Missing character is corrected."""
        result = corrector.correct_term("pythn")  # missing 'o'
        assert result == "python"

    def test_extra_char(self, corrector):
        """Extra character is corrected."""
        result = corrector.correct_term("pythonn")  # extra 'n'
        assert result == "python"

    def test_no_close_match_returns_original(self, corrector):
        """Term with no close match returns original."""
        result = corrector.correct_term("zzzzzzz")
        assert result == "zzzzzzz"

    def test_prefers_higher_idf(self, corrector):
        """When multiple corrections possible, prefer higher IDF."""
        # "asyncc" is close to "async" (idf=2.0) but not much else
        result = corrector.correct_term("asyncc")
        assert result == "async"


class TestCorrectQuery:
    def test_corrects_multiple_terms(self, corrector):
        """Multiple misspelled terms in a query are corrected."""
        result = corrector.correct_query(["pyhton", "programing"])
        assert result == ["python", "programming"]

    def test_preserves_correct_terms(self, corrector):
        """Correct terms are not modified."""
        result = corrector.correct_query(["python", "language"])
        assert result == ["python", "language"]

    def test_empty_query(self, corrector):
        """Empty query returns empty list."""
        result = corrector.correct_query([])
        assert result == []


class TestBuildVocabulary:
    def test_build_from_documents(self):
        """Build vocabulary from document content."""
        from remem.types import Document

        docs = [
            Document(id="1", content="python programming language"),
            Document(id="2", content="python data science"),
            Document(id="3", content="javascript framework"),
        ]
        corrector = FuzzyCorrector.from_documents(docs)
        # "python" appears in 2/3 docs, should be in vocab
        result = corrector.correct_term("pyhton")
        assert result == "python"

    def test_empty_documents(self):
        """Empty document list produces empty vocabulary."""
        corrector = FuzzyCorrector.from_documents([])
        result = corrector.correct_term("anything")
        assert result == "anything"
