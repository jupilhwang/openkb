/// Levenshtein-based fuzzy query correction.
///
/// Ported from Python `fuzzy.py`. Builds a vocabulary with IDF scores
/// from a document corpus and corrects misspelled query terms by finding
/// the closest vocabulary match within an edit-distance threshold.
use std::collections::HashMap;

use strsim::levenshtein;

use crate::types::{FUZZY_MAX_EDIT_LONG, FUZZY_MAX_EDIT_MEDIUM, FUZZY_MAX_EDIT_SHORT};

/// Vocabulary entry: a term and its IDF score.
#[derive(Debug, Clone)]
struct VocabEntry {
    idf: f64,
}

/// Fuzzy query corrector backed by a vocabulary with IDF scores.
///
/// Corrects each query term by finding the closest vocabulary match
/// within an edit-distance threshold that depends on word length.
pub struct FuzzyCorrector {
    vocab: HashMap<String, VocabEntry>,
}

impl FuzzyCorrector {
    /// Create a corrector with an empty vocabulary.
    pub fn new() -> Self {
        Self {
            vocab: HashMap::new(),
        }
    }

    /// Build vocabulary from tokenized documents.
    ///
    /// Each entry in `doc_tokens` is a list of lowercased tokens for one document.
    /// IDF is computed as `log((n+1)/(df+1)) + 1` where `n` is the number of
    /// documents and `df` is the number of documents containing the term.
    pub fn build_vocabulary(&mut self, doc_tokens: &[Vec<String>]) {
        if doc_tokens.is_empty() {
            return;
        }

        let n = doc_tokens.len() as f64;
        let mut df: HashMap<String, u32> = HashMap::new();

        for tokens in doc_tokens {
            let mut seen = std::collections::HashSet::new();
            for token in tokens {
                let t = token.to_lowercase();
                if seen.insert(t.clone()) {
                    *df.entry(t).or_insert(0) += 1;
                }
            }
        }

        self.vocab = df
            .into_iter()
            .map(|(term, count)| {
                let idf = ((n + 1.0) / (count as f64 + 1.0)).ln() + 1.0;
                (term, VocabEntry { idf })
            })
            .collect();
    }

    /// Return the maximum allowed edit distance for a word of the given length.
    pub fn max_edit_distance(word_len: usize) -> usize {
        if word_len <= 4 {
            FUZZY_MAX_EDIT_SHORT
        } else if word_len <= 12 {
            FUZZY_MAX_EDIT_MEDIUM
        } else {
            FUZZY_MAX_EDIT_LONG
        }
    }

    /// Correct a single term against the vocabulary.
    ///
    /// Returns the original term if it exists in the vocabulary or no
    /// close match is found. Otherwise returns the closest match,
    /// breaking ties by lower edit distance first, then higher IDF.
    pub fn correct_term(&self, term: &str) -> String {
        let term_lower = term.to_lowercase();

        // Exact match — no correction needed
        if self.vocab.contains_key(&term_lower) {
            return term_lower;
        }

        let max_dist = Self::max_edit_distance(term_lower.len());
        let mut best_term = term.to_string();
        let mut best_idf = -1.0_f64;
        let mut best_dist = max_dist + 1;

        for (candidate, entry) in &self.vocab {
            // Quick length filter
            let len_diff = if candidate.len() > term_lower.len() {
                candidate.len() - term_lower.len()
            } else {
                term_lower.len() - candidate.len()
            };
            if len_diff > max_dist {
                continue;
            }

            let dist = levenshtein(&term_lower, candidate);
            if dist > max_dist {
                continue;
            }

            if dist < best_dist || (dist == best_dist && entry.idf > best_idf) {
                best_term = candidate.clone();
                best_idf = entry.idf;
                best_dist = dist;
            }
        }

        best_term
    }

    /// Correct each term in a query term list.
    pub fn correct_query(&self, terms: &[String]) -> Vec<String> {
        if terms.is_empty() {
            return Vec::new();
        }
        terms.iter().map(|t| self.correct_term(t)).collect()
    }
}

impl Default for FuzzyCorrector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_vocabulary_returns_original() {
        let corrector = FuzzyCorrector::new();
        assert_eq!(corrector.correct_term("hello"), "hello");
    }

    #[test]
    fn empty_query_returns_empty() {
        let corrector = FuzzyCorrector::new();
        let result = corrector.correct_query(&[]);
        assert!(result.is_empty());
    }

    #[test]
    fn correct_word_unchanged() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[vec![String::from("hello"), String::from("world")]]);
        assert_eq!(corrector.correct_term("hello"), "hello");
    }

    #[test]
    fn misspelled_word_corrected() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[vec![
            String::from("hello"),
            String::from("world"),
            String::from("programming"),
        ]]);
        // "helo" is 1 edit from "hello"
        assert_eq!(corrector.correct_term("helo"), "hello");
    }

    #[test]
    fn max_edit_distance_by_word_length() {
        assert_eq!(FuzzyCorrector::max_edit_distance(1), 1);
        assert_eq!(FuzzyCorrector::max_edit_distance(4), 1);
        assert_eq!(FuzzyCorrector::max_edit_distance(5), 2);
        assert_eq!(FuzzyCorrector::max_edit_distance(12), 2);
        assert_eq!(FuzzyCorrector::max_edit_distance(13), 3);
        assert_eq!(FuzzyCorrector::max_edit_distance(20), 3);
    }

    #[test]
    fn tie_breaking_by_idf() {
        // Two candidates at same edit distance — prefer higher IDF
        let mut corrector = FuzzyCorrector::new();
        // "cat" appears in 1 doc (high IDF), "car" appears in 3 docs (low IDF)
        corrector.build_vocabulary(&[
            vec![String::from("cat"), String::from("car")],
            vec![String::from("car")],
            vec![String::from("car")],
        ]);
        // "cas" is 1 edit from both "cat" and "car"
        let result = corrector.correct_term("cas");
        // "cat" has higher IDF (appears in fewer docs)
        assert_eq!(result, "cat");
    }

    #[test]
    fn no_correction_beyond_max_distance() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[vec![String::from("abcde")]]);
        // "xy" is very different from "abcde" — beyond max edit distance
        let result = corrector.correct_term("xy");
        assert_eq!(result, "xy"); // unchanged
    }

    #[test]
    fn build_vocabulary_empty_docs() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[]);
        assert_eq!(corrector.correct_term("test"), "test");
    }

    #[test]
    fn correct_query_multiple_terms() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[vec![String::from("hello"), String::from("world")]]);
        let result = corrector.correct_query(&[String::from("helo"), String::from("world")]);
        assert_eq!(result, vec!["hello", "world"]);
    }

    #[test]
    fn case_insensitive_matching() {
        let mut corrector = FuzzyCorrector::new();
        corrector.build_vocabulary(&[vec![String::from("Hello")]]);
        assert_eq!(corrector.correct_term("HELLO"), "hello");
    }

    #[test]
    fn idf_formula_correctness() {
        let mut corrector = FuzzyCorrector::new();
        // 3 docs, "common" in all 3, "rare" in 1
        corrector.build_vocabulary(&[
            vec![String::from("common"), String::from("rare")],
            vec![String::from("common")],
            vec![String::from("common")],
        ]);
        let common_idf = corrector.vocab.get("common").map(|e| e.idf).unwrap();
        let rare_idf = corrector.vocab.get("rare").map(|e| e.idf).unwrap();
        // IDF = log((n+1)/(df+1)) + 1
        let expected_common: f64 = ((3.0_f64 + 1.0) / (3.0 + 1.0)).ln() + 1.0; // log(1) + 1 = 1.0
        let expected_rare: f64 = ((3.0_f64 + 1.0) / (1.0 + 1.0)).ln() + 1.0; // log(2) + 1
        assert!((common_idf - expected_common).abs() < 1e-10);
        assert!((rare_idf - expected_rare).abs() < 1e-10);
        assert!(rare_idf > common_idf);
    }
}
