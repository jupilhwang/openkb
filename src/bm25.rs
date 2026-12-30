/// In-memory BM25 search engine.
///
/// Ported from Python `bm25.py`. Uses an inverted index with BM25 scoring
/// (k1=1.5, b=0.75) for fast full-text search over tokenized documents.
use std::collections::HashMap;

use crate::types::{SearchResult, BM25_B, BM25_K1};

/// In-memory BM25 search index.
///
/// Documents are added as `(id, tokens)` pairs. The index maintains
/// an inverted index, per-document term frequencies, document lengths,
/// and global document frequencies for BM25 scoring.
#[derive(Clone)]
pub struct BM25Search {
    k1: f64,
    b: f64,
    /// term → { doc_id → term_frequency }
    inverted_index: HashMap<String, HashMap<String, u32>>,
    /// doc_id → token count
    doc_lengths: HashMap<String, u32>,
    /// term → number of documents containing the term
    doc_freq: HashMap<String, u32>,
    /// Total number of indexed documents.
    doc_count: u32,
    /// Sum of all document lengths (for average calculation).
    total_length: u64,
}

impl BM25Search {
    /// Create an empty BM25 index with default parameters from `types.rs`.
    pub fn new() -> Self {
        Self {
            k1: BM25_K1,
            b: BM25_B,
            inverted_index: HashMap::new(),
            doc_lengths: HashMap::new(),
            doc_freq: HashMap::new(),
            doc_count: 0,
            total_length: 0,
        }
    }

    /// Add a document to the index.
    ///
    /// `tokens` should be the pre-tokenized content (may contain duplicates
    /// for proper term-frequency counting).
    pub fn add_document(&mut self, id: &str, tokens: &[String]) {
        // Remove existing entry if re-indexing
        if self.doc_lengths.contains_key(id) {
            self.remove_document(id);
        }

        let mut tf: HashMap<String, u32> = HashMap::new();
        for token in tokens {
            *tf.entry(token.clone()).or_insert(0) += 1;
        }

        let doc_len = tokens.len() as u32;
        self.doc_lengths.insert(id.to_string(), doc_len);
        self.doc_count += 1;
        self.total_length += doc_len as u64;

        for (term, count) in &tf {
            self.inverted_index
                .entry(term.clone())
                .or_default()
                .insert(id.to_string(), *count);
            *self.doc_freq.entry(term.clone()).or_insert(0) += 1;
        }
    }

    /// Remove a document from the index. No-op if absent.
    pub fn remove_document(&mut self, id: &str) {
        let Some(doc_len) = self.doc_lengths.remove(id) else {
            return;
        };
        self.doc_count -= 1;
        self.total_length -= doc_len as u64;

        // Collect terms to clean up
        let mut empty_terms = Vec::new();
        for (term, postings) in &mut self.inverted_index {
            if postings.remove(id).is_some() {
                if let Some(df) = self.doc_freq.get_mut(term) {
                    *df -= 1;
                    if *df == 0 {
                        empty_terms.push(term.clone());
                    }
                }
            }
        }
        for term in &empty_terms {
            self.doc_freq.remove(term);
            self.inverted_index.remove(term);
        }
    }

    /// Search the index and return up to `limit` results ranked by BM25 score.
    pub fn search(&self, query_tokens: &[String], limit: usize) -> Vec<SearchResult> {
        self.search_filtered(query_tokens, limit, None)
    }

    /// Search only documents in `allowed` before applying the result limit.
    pub fn search_filtered(
        &self,
        query_tokens: &[String],
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<SearchResult> {
        let n = self.doc_count as f64;
        if n == 0.0 || query_tokens.is_empty() {
            return Vec::new();
        }

        let avg_dl = self.total_length as f64 / n;
        let mut scores: HashMap<String, f64> = HashMap::new();

        for term in query_tokens {
            self.accumulate_term_scores(term, avg_dl, &mut scores);
        }

        let mut ranked: Vec<(String, f64)> = scores
            .into_iter()
            .filter(|(id, score)| *score > 0.0 && allowed.map_or(true, |a| a.contains(id)))
            .collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(limit);

        ranked
            .into_iter()
            .map(|(id, score)| SearchResult {
                id,
                score,
                content: String::new(),
                path: String::new(),
            })
            .collect()
    }

    /// Compute IDF for a term: log((N - df + 0.5) / (df + 0.5) + 1)
    fn idf(&self, df: u32) -> f64 {
        let n = self.doc_count as f64;
        let df = df as f64;
        ((n - df + 0.5) / (df + 0.5) + 1.0).ln()
    }

    /// Accumulate BM25 scores for a single query term across all matching documents.
    fn accumulate_term_scores(&self, term: &str, avg_dl: f64, scores: &mut HashMap<String, f64>) {
        let df = match self.doc_freq.get(term) {
            Some(&df) if df > 0 => df,
            _ => return,
        };

        let idf = self.idf(df);

        let postings = match self.inverted_index.get(term) {
            Some(p) => p,
            None => return,
        };

        for (doc_id, &tf) in postings {
            let dl = *self.doc_lengths.get(doc_id).unwrap_or(&0) as f64;
            let tf = tf as f64;
            let tf_norm =
                (tf * (self.k1 + 1.0)) / (tf + self.k1 * (1.0 - self.b + self.b * dl / avg_dl));
            *scores.entry(doc_id.clone()).or_insert(0.0) += idf * tf_norm;
        }
    }
}

impl Default for BM25Search {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_index_search_returns_empty() {
        let bm25 = BM25Search::new();
        let results = bm25.search(&[String::from("hello")], 5);
        assert!(results.is_empty());
    }

    #[test]
    fn empty_query_returns_empty() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("doc1", &[String::from("hello"), String::from("world")]);
        let results = bm25.search(&[], 5);
        assert!(results.is_empty());
    }

    #[test]
    fn single_document_search() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("doc1", &[String::from("hello"), String::from("world")]);
        let results = bm25.search(&[String::from("hello")], 5);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "doc1");
        assert!(results[0].score > 0.0);
    }

    #[test]
    fn multi_document_ranking() {
        let mut bm25 = BM25Search::new();
        // doc1 has "rust" twice — higher TF
        bm25.add_document(
            "doc1",
            &[
                String::from("rust"),
                String::from("rust"),
                String::from("programming"),
            ],
        );
        // doc2 has "rust" once
        bm25.add_document("doc2", &[String::from("rust"), String::from("language")]);
        // doc3 has no "rust"
        bm25.add_document("doc3", &[String::from("python"), String::from("language")]);

        let results = bm25.search(&[String::from("rust")], 5);
        assert_eq!(results.len(), 2);
        // doc1 should rank higher (higher TF for "rust")
        assert_eq!(results[0].id, "doc1");
        assert_eq!(results[1].id, "doc2");
        assert!(results[0].score > results[1].score);
    }

    #[test]
    fn idf_calculation_correctness() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("d1", &[String::from("common"), String::from("rare")]);
        bm25.add_document("d2", &[String::from("common")]);
        bm25.add_document("d3", &[String::from("common")]);

        // "common" appears in 3/3 docs → low IDF
        // "rare" appears in 1/3 docs → high IDF
        let idf_common = bm25.idf(3);
        let idf_rare = bm25.idf(1);
        assert!(idf_rare > idf_common, "rare term should have higher IDF");
        // IDF formula: log((N - df + 0.5) / (df + 0.5) + 1)
        // For N=3, df=1: log((3-1+0.5)/(1+0.5)+1) = log(2.5/1.5+1) = log(2.6667)
        let expected_rare = ((3.0 - 1.0 + 0.5) / (1.0 + 0.5) + 1.0_f64).ln();
        assert!((idf_rare - expected_rare).abs() < 1e-10);
    }

    #[test]
    fn duplicate_tokens_increase_tf() {
        let mut bm25 = BM25Search::new();
        bm25.add_document(
            "doc1",
            &[
                String::from("rust"),
                String::from("rust"),
                String::from("rust"),
            ],
        );
        bm25.add_document("doc2", &[String::from("rust")]);

        let results = bm25.search(&[String::from("rust")], 5);
        assert_eq!(results.len(), 2);
        // doc1 has higher TF → should score higher
        assert_eq!(results[0].id, "doc1");
    }

    #[test]
    fn remove_document_works() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("doc1", &[String::from("hello")]);
        bm25.add_document("doc2", &[String::from("hello")]);
        bm25.remove_document("doc1");

        let results = bm25.search(&[String::from("hello")], 5);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "doc2");
    }

    #[test]
    fn remove_nonexistent_is_noop() {
        let mut bm25 = BM25Search::new();
        bm25.remove_document("nonexistent"); // should not panic
    }

    #[test]
    fn readd_document_replaces() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("doc1", &[String::from("old"), String::from("content")]);
        bm25.add_document("doc1", &[String::from("new"), String::from("stuff")]);

        let results = bm25.search(&[String::from("old")], 5);
        assert!(results.is_empty(), "old content should be gone");

        let results = bm25.search(&[String::from("new")], 5);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "doc1");
    }

    #[test]
    fn search_respects_limit() {
        let mut bm25 = BM25Search::new();
        for i in 0..10 {
            bm25.add_document(&format!("doc{i}"), &[String::from("common")]);
        }
        let results = bm25.search(&[String::from("common")], 3);
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn no_match_returns_empty() {
        let mut bm25 = BM25Search::new();
        bm25.add_document("doc1", &[String::from("hello")]);
        let results = bm25.search(&[String::from("goodbye")], 5);
        assert!(results.is_empty());
    }

    #[test]
    fn uses_constants_from_types() {
        let bm25 = BM25Search::new();
        assert!((bm25.k1 - 1.5).abs() < f64::EPSILON);
        assert!((bm25.b - 0.75).abs() < f64::EPSILON);
    }

    #[test]
    fn filtered_search_excludes_before_limit() {
        let mut bm25 = BM25Search::new();
        for i in 0..10 {
            bm25.add_document(&format!("doc{i}"), &[String::from("common")]);
        }
        let allowed: std::collections::HashSet<String> = ["doc9".to_string()].into_iter().collect();
        let results = bm25.search_filtered(&[String::from("common")], 1, Some(&allowed));
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "doc9");
    }
}
