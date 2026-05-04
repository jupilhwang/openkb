/// Unicode-aware tokenizer for Korean, CJK, and ASCII text.
///
/// Ported from Python `tokenizer.py`. Uses regex-based tokenization
/// for all text. Korean morphological analysis (kiwi) is deferred
/// to a future release — the regex fallback handles Korean syllable
/// blocks as contiguous tokens.
use once_cell::sync::Lazy;
use regex::Regex;

/// Regex pattern matching Korean syllable blocks, CJK ideographs,
/// ASCII identifiers, and decimal numbers.
static TOKEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"[\uAC00-\uD7AF]+|[\u4E00-\u9FFF]+|[a-zA-Z][a-zA-Z0-9_]*|\d+(?:\.\d+)?")
        .expect("token regex must compile")
});

/// Returns `true` if `text` contains at least one Korean syllable block character.
pub fn contains_korean(text: &str) -> bool {
    text.chars()
        .any(|ch| ('\u{AC00}'..='\u{D7AF}').contains(&ch))
}

/// Tokenize `text` into normalised (lowercased, deduplicated) tokens.
///
/// Korean text is split at syllable-block boundaries via regex.
/// All other text (CJK, ASCII, numbers) is matched with character-class
/// patterns. Punctuation and whitespace are discarded.
///
/// Tokens appear in encounter order; duplicates are suppressed.
pub fn tokenize(text: &str) -> Vec<String> {
    if text.trim().is_empty() {
        return Vec::new();
    }

    let mut tokens = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut add = |tok: &str| {
        let normalized = tok.to_lowercase();
        let normalized = normalized.trim();
        if !normalized.is_empty() && seen.insert(normalized.to_string()) {
            tokens.push(normalized.to_string());
        }
    };

    if contains_korean(text) {
        // Korean path: regex tokenization for all segments.
        // When kiwi-rs is available, Korean segments would use morpheme analysis.
        // For now, Korean syllable blocks are captured as contiguous tokens.
        for mat in TOKEN_RE.find_iter(text) {
            add(mat.as_str());
        }
    } else {
        // Non-Korean path: pure regex.
        for mat in TOKEN_RE.find_iter(text) {
            add(mat.as_str());
        }
    }

    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_string_returns_empty() {
        assert!(tokenize("").is_empty());
    }

    #[test]
    fn whitespace_only_returns_empty() {
        assert!(tokenize("   \n\t  ").is_empty());
    }

    #[test]
    fn ascii_words_are_lowercased() {
        let tokens = tokenize("Hello World");
        assert_eq!(tokens, vec!["hello", "world"]);
    }

    #[test]
    fn identifiers_with_underscores() {
        let tokens = tokenize("my_var some_func");
        assert_eq!(tokens, vec!["my_var", "some_func"]);
    }

    #[test]
    fn numbers_are_captured() {
        let tokens = tokenize("version 3.11 build 42");
        assert_eq!(tokens, vec!["version", "3.11", "build", "42"]);
    }

    #[test]
    fn punctuation_is_discarded() {
        let tokens = tokenize("hello, world! foo-bar");
        assert_eq!(tokens, vec!["hello", "world", "foo", "bar"]);
    }

    #[test]
    fn duplicates_are_suppressed() {
        let tokens = tokenize("hello hello HELLO world");
        assert_eq!(tokens, vec!["hello", "world"]);
    }

    #[test]
    fn encounter_order_preserved() {
        let tokens = tokenize("banana apple cherry apple");
        assert_eq!(tokens, vec!["banana", "apple", "cherry"]);
    }

    #[test]
    fn korean_detection_positive() {
        assert!(contains_korean("안녕하세요"));
        assert!(contains_korean("hello 세계"));
    }

    #[test]
    fn korean_detection_negative() {
        assert!(!contains_korean("hello world"));
        assert!(!contains_korean("12345"));
        assert!(!contains_korean(""));
    }

    #[test]
    fn korean_text_tokenized() {
        let tokens = tokenize("안녕하세요 세계");
        assert!(!tokens.is_empty());
        // Korean syllable blocks should be captured
        assert!(tokens.iter().any(|t| contains_korean(t)));
    }

    #[test]
    fn mixed_korean_and_ascii() {
        let tokens = tokenize("Hello 세계 world");
        assert!(tokens.contains(&"hello".to_string()));
        assert!(tokens.contains(&"world".to_string()));
        // Korean token should also be present
        assert!(tokens.iter().any(|t| contains_korean(t)));
    }

    #[test]
    fn cjk_ideographs_captured() {
        let tokens = tokenize("中文 test");
        assert_eq!(tokens.len(), 2);
        assert!(tokens.contains(&"test".to_string()));
    }

    #[test]
    fn case_folding_dedup() {
        let tokens = tokenize("Rust rust RUST");
        assert_eq!(tokens, vec!["rust"]);
    }
}
