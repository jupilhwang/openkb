# src/remem/fuzzy.py
"""Fuzzy query correction using vocabulary-based Levenshtein distance."""

import math
from collections import defaultdict
from difflib import SequenceMatcher

from .tokenizer import tokenize
from .types import Document


def _levenshtein(s1: str, s2: str) -> int:
    """Compute Levenshtein edit distance between two strings."""
    if len(s1) < len(s2):
        return _levenshtein(s2, s1)
    if len(s2) == 0:
        return len(s1)
    prev_row = list(range(len(s2) + 1))
    for i, c1 in enumerate(s1):
        curr_row = [i + 1]
        for j, c2 in enumerate(s2):
            cost = 0 if c1 == c2 else 1
            curr_row.append(
                min(prev_row[j + 1] + 1, curr_row[j] + 1, prev_row[j] + cost)
            )
        prev_row = curr_row
    return prev_row[-1]


class FuzzyCorrector:
    """Corrects misspelled query terms against a vocabulary with IDF scores."""

    def __init__(self, vocabulary: dict[str, float]):
        self._vocab = vocabulary

    @classmethod
    def from_documents(cls, docs: list[Document]) -> "FuzzyCorrector":
        """Build vocabulary from documents using IDF scoring."""
        if not docs:
            return cls({})
        n = len(docs)
        df: dict[str, int] = defaultdict(int)
        for doc in docs:
            seen: set[str] = set()
            for token in tokenize(doc.content):
                t = token.lower()
                if t not in seen:
                    df[t] += 1
                    seen.add(t)
        vocab = {
            term: math.log((n + 1) / (count + 1)) + 1 for term, count in df.items()
        }
        return cls(vocab)

    def max_edit_distance(self, word: str) -> int:
        """Return max allowed edit distance based on word length."""
        length = len(word)
        if length <= 4:
            return 1
        if length <= 12:
            return 2
        return 3

    def correct_term(self, term: str) -> str:
        """Find the closest vocabulary term within edit distance, preferring higher IDF."""
        term_lower = term.lower()
        if term_lower in self._vocab:
            return term_lower
        max_dist = self.max_edit_distance(term_lower)
        best_term = term
        best_idf = -1.0
        best_dist = max_dist + 1
        for candidate, idf in self._vocab.items():
            if abs(len(candidate) - len(term_lower)) > max_dist:
                continue
            dist = _levenshtein(term_lower, candidate)
            if dist > max_dist:
                continue
            if dist < best_dist or (dist == best_dist and idf > best_idf):
                best_term = candidate
                best_idf = idf
                best_dist = dist
        return best_term

    def correct_query(self, terms: list[str]) -> list[str]:
        """Correct each term in a query term list."""
        if not terms:
            return []
        return [self.correct_term(t) for t in terms]
