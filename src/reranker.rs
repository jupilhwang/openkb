//! Cross-encoder reranking stub.
//!
//! Provides the reranker interface for hybrid search. Currently implements
//! a pass-through strategy; ONNX model integration will come later.

/// Reranker for cross-encoder scoring of query-passage pairs.
///
/// When disabled (or no model loaded), acts as a pass-through that
/// preserves existing score ordering.
pub struct Reranker {
    enabled: bool,
}

impl Reranker {
    /// Create a new reranker. When `enabled` is false, `rerank` is a pass-through.
    pub fn new(enabled: bool) -> Self {
        Self { enabled }
    }

    /// Whether the reranker is active.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Rerank passages by relevance to the query.
    ///
    /// When disabled, returns the input sorted by existing scores (descending),
    /// truncated to `limit`. When enabled (future ONNX integration), will
    /// apply cross-encoder scoring.
    pub fn rerank(
        &self,
        _query: &str,
        passages: &[(String, f64)],
        limit: usize,
    ) -> Vec<(String, f64)> {
        let mut sorted: Vec<(String, f64)> = passages.to_vec();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        sorted.truncate(limit);
        sorted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_reranker_passes_through_sorted() {
        let reranker = Reranker::new(false);
        let passages = vec![
            ("doc1".to_string(), 0.5),
            ("doc2".to_string(), 0.9),
            ("doc3".to_string(), 0.7),
        ];
        let result = reranker.rerank("test query", &passages, 10);
        assert_eq!(result[0].0, "doc2");
        assert_eq!(result[1].0, "doc3");
        assert_eq!(result[2].0, "doc1");
    }

    #[test]
    fn rerank_respects_limit() {
        let reranker = Reranker::new(false);
        let passages = vec![
            ("doc1".to_string(), 0.5),
            ("doc2".to_string(), 0.9),
            ("doc3".to_string(), 0.7),
        ];
        let result = reranker.rerank("test", &passages, 2);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].0, "doc2");
        assert_eq!(result[1].0, "doc3");
    }

    #[test]
    fn rerank_empty_input_returns_empty() {
        let reranker = Reranker::new(true);
        let result = reranker.rerank("test", &[], 5);
        assert!(result.is_empty());
    }

    #[test]
    fn enabled_reranker_still_sorts_for_now() {
        let reranker = Reranker::new(true);
        assert!(reranker.is_enabled());
        let passages = vec![("a".to_string(), 0.3), ("b".to_string(), 0.8)];
        let result = reranker.rerank("q", &passages, 10);
        assert_eq!(result[0].0, "b");
    }

    #[test]
    fn disabled_reranker_reports_not_enabled() {
        let reranker = Reranker::new(false);
        assert!(!reranker.is_enabled());
    }
}
