"""Unicode-aware tokenizer for Korean, CJK, and ASCII text.

Uses kiwipiepy morphological analysis for Korean (Hangul syllable blocks),
and regex-based tokenization for CJK ideographs, ASCII words, and numbers.
Lazy-initialises Kiwi to avoid paying the C++ init cost on import.
"""

import re

# ---------------------------------------------------------------------------
# Module-level Kiwi singleton (expensive C++ initialisation – done once)
# ---------------------------------------------------------------------------

_kiwi = None


def _get_kiwi():
    """Return the shared Kiwi instance, creating it on first call."""
    global _kiwi
    if _kiwi is None:
        from kiwipiepy import Kiwi

        _kiwi = Kiwi()
    return _kiwi


# ---------------------------------------------------------------------------
# Regex: match Korean syllable blocks, CJK ideographs, ASCII words, numbers
# Non-matches (punctuation, whitespace) are simply skipped.
# ---------------------------------------------------------------------------

_TOKEN_RE = re.compile(
    r"[\uAC00-\uD7AF]+"  # Korean syllable blocks
    r"|[\u4E00-\u9FFF]+"  # CJK Unified Ideographs
    r"|[a-zA-Z][a-zA-Z0-9_]*"  # ASCII identifiers / words
    r"|\d+(?:\.\d+)?"  # Numbers (incl. decimals like 3.11)
)


def _contains_korean(text: str) -> bool:
    """Return True if *text* contains at least one Korean syllable block character."""
    return any("\uac00" <= ch <= "\ud7af" for ch in text)


def tokenize(text: str) -> list[str]:
    """Tokenize *text* into normalised (lowercased, deduplicated) tokens.

    Korean text is analysed with kiwipiepy to produce meaningful morphemes.
    All other text (CJK, ASCII, numbers) is matched with a character-class
    regex. Punctuation and whitespace are discarded.

    Tokens appear in encounter order; duplicates are suppressed.
    """
    if not text.strip():
        return []

    tokens: list[str] = []
    seen: set[str] = set()

    def _add(tok: str) -> None:
        tok = tok.lower().strip()
        if tok and tok not in seen:
            seen.add(tok)
            tokens.append(tok)

    if _contains_korean(text):
        # --- Korean path: kiwipiepy morpheme analysis ---
        kiwi = _get_kiwi()
        for token in kiwi.tokenize(text):
            _add(token.form)

        # Also pick up any non-Korean segments (ASCII words, numbers, CJK)
        for match in _TOKEN_RE.finditer(text):
            segment = match.group()
            if not _contains_korean(segment):
                _add(segment)
    else:
        # --- Non-Korean path: pure regex ---
        for match in _TOKEN_RE.finditer(text):
            _add(match.group())

    return tokens
