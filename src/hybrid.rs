/// RRF fusion orchestrator combining BM25 + FTS5 + Semantic + Reranker.
///
/// Ported from Python `hybrid.py`. Provides multi-engine search with
/// Reciprocal Rank Fusion, proximity boosting, and snippet extraction.
use std::collections::HashMap;

use crate::bm25::BM25Search;
use crate::error::Result;
use crate::fts5::FTS5Search;
use crate::fuzzy::FuzzyCorrector;
use crate::reranker::{blend_rerank_score, RerankPassage, Reranker};
use crate::semantic::{OllamaEmbeddingClient, SemanticSearch};
use crate::types::{Document, HybridResult, SearchResult, RERANK_TOP_N, RRF_K, SNIPPET_MAX_LEN};

/// Hybrid search engine combining multiple search backends.
pub struct HybridSearch {
    fts5: FTS5Search,
    semantic: Option<SemanticSearch<OllamaEmbeddingClient>>,
    bm25: Option<BM25Search>,
    reranker: Option<Reranker>,
    fuzzy: Option<FuzzyCorrector>,
}

impl HybridSearch {
    /// Create a new hybrid search engine.
    pub fn new(
        fts5: FTS5Search,
        semantic: Option<SemanticSearch<OllamaEmbeddingClient>>,
        bm25: Option<BM25Search>,
        reranker: Option<Reranker>,
        fuzzy: Option<FuzzyCorrector>,
    ) -> Self {
        Self {
            fts5,
            semantic,
            bm25,
            reranker,
            fuzzy,
        }
    }

    /// Search with optional fuzzy correction fallback.
    pub async fn search(
        &self,
        conn: &std::sync::Arc<tokio::sync::Mutex<rusqlite::Connection>>,
        query: &str,
        limit: usize,
        documents: &HashMap<String, Document>,
    ) -> Result<Vec<HybridResult>> {
        let results = self.execute_search(conn, query, limit, documents).await?;
        if results.is_empty() {
            if let Some(ref fuzzy) = self.fuzzy {
                let terms: Vec<String> = query
                    .to_lowercase()
                    .split_whitespace()
                    .map(String::from)
                    .collect();
                let corrected = fuzzy.correct_query(&terms);
                let corrected_query = corrected.join(" ");
                if corrected_query != query.to_lowercase() {
                    return self
                        .execute_search(conn, &corrected_query, limit, documents)
                        .await;
                }
            }
        }
        Ok(results)
    }

    /// Core search: BM25+FTS5+semantic → RRF → proximity → rerank → snippets.
    async fn execute_search(
        &self,
        conn: &std::sync::Arc<tokio::sync::Mutex<rusqlite::Connection>>,
        query: &str,
        limit: usize,
        documents: &HashMap<String, Document>,
    ) -> Result<Vec<HybridResult>> {
        let n = (limit * 10).clamp(50, 200);
        let allowed: std::collections::HashSet<String> = documents.keys().cloned().collect();

        // FTS5 search (synchronous, connection locked briefly)
        let fts5_results = {
            let db = conn.lock().await;
            self.fts5.search_filtered(&db, query, n, Some(&allowed))?
        };

        // BM25 search (synchronous)
        let bm25_results = match &self.bm25 {
            Some(bm25) => {
                let tokens = crate::tokenizer::tokenize(query);
                bm25.search_filtered(&tokens, n, Some(&allowed))
            }
            None => Vec::new(),
        };

        // Semantic search: embed first, then use the connection synchronously
        let semantic_results = match &self.semantic {
            Some(semantic) => match semantic.embed_query(query).await {
                Some(emb) => {
                    let db = conn.lock().await;
                    semantic.search_with_embedding_filtered(&db, &emb, n, Some(&allowed))?
                }
                None => Vec::new(),
            },
            None => Vec::new(),
        };

        // RRF fusion
        let mut fused = rrf_fusion(&bm25_results, &fts5_results, &semantic_results);
        fused.retain(|r| documents.contains_key(&r.id));

        // Proximity boost
        let query_terms: Vec<&str> = query.split_whitespace().collect();
        if query_terms.len() >= 2 && !fused.is_empty() {
            apply_proximity_boost(&mut fused, &query_terms, documents);
        }

        self.apply_rerank(&mut fused, query, limit, documents).await;

        fused.truncate(limit);

        for r in &mut fused {
            if let Some(doc) = documents.get(&r.id) {
                r.snippet = Some(extract_snippet(&doc.content, query, SNIPPET_MAX_LEN));
            }
        }

        Ok(fused)
    }

    async fn apply_rerank(
        &self,
        fused: &mut Vec<HybridResult>,
        query: &str,
        limit: usize,
        documents: &HashMap<String, Document>,
    ) {
        let Some(ref reranker) = self.reranker else {
            return;
        };
        if !reranker.is_enabled() {
            return;
        }
        let passages: Vec<RerankPassage> = fused
            .iter()
            .take(RERANK_TOP_N)
            .map(|r| RerankPassage {
                id: r.id.clone(),
                text: documents
                    .get(&r.id)
                    .map(|d| d.content.clone())
                    .unwrap_or_default(),
                score: r.score,
            })
            .collect();
        let reranked = reranker.rerank(query, &passages, limit).await;
        let score_map: HashMap<String, f64> = reranked.into_iter().collect();
        let max_original = fused
            .iter()
            .map(|r| r.score)
            .fold(0.0_f64, f64::max)
            .max(1e-9);
        let mut ranked: Vec<HybridResult> = fused
            .drain(..)
            .filter(|r| score_map.contains_key(&r.id))
            .map(|mut r| {
                let rank = passages
                    .iter()
                    .position(|p| p.id == r.id)
                    .unwrap_or(usize::MAX - 1);
                if let Some(&new_score) = score_map.get(&r.id) {
                    r.rerank_score = new_score;
                    let normalized_original = r.score / max_original;
                    r.score = blend_rerank_score(normalized_original, new_score, rank);
                }
                r
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        *fused = ranked;
    }

    /// Expanded search: original (2x) + variants across BM25 and vector lists,
    /// fused with weighted RRF, then reranked.
    pub async fn search_expanded(
        &self,
        conn: &std::sync::Arc<tokio::sync::Mutex<rusqlite::Connection>>,
        query: &str,
        expansion: &crate::query_expansion::QueryExpansion,
        limit: usize,
        documents: &HashMap<String, Document>,
        original_weight: f64,
    ) -> Result<Vec<HybridResult>> {
        let n = (limit * 10).clamp(50, 200);
        let lex_variants: Vec<String> = if expansion.lex.is_empty() {
            expansion.vec.clone()
        } else {
            expansion.lex.clone()
        };
        let vec_variants: Vec<String> = if expansion.vec.is_empty() {
            expansion.lex.clone()
        } else {
            expansion.vec.clone()
        };

        let allowed: std::collections::HashSet<String> = documents.keys().cloned().collect();
        let mut bm25_lists: Vec<(String, Vec<SearchResult>, f64)> = Vec::new();
        if let Some(bm25) = &self.bm25 {
            let tokens = crate::tokenizer::tokenize(query);
            bm25_lists.push((
                "original".to_string(),
                bm25.search_filtered(&tokens, n, Some(&allowed)),
                original_weight,
            ));
            for variant in &lex_variants {
                let tokens = crate::tokenizer::tokenize(variant);
                bm25_lists.push((
                    format!("lex: {variant}"),
                    bm25.search_filtered(&tokens, n, Some(&allowed)),
                    1.0,
                ));
            }
        }

        let mut semantic_lists: Vec<(String, Vec<SearchResult>, f64)> = Vec::new();
        if let Some(semantic) = &self.semantic {
            if let Some(emb) = semantic.embed_query(query).await {
                let db = conn.lock().await;
                if let Ok(r) = semantic.search_with_embedding_filtered(&db, &emb, n, Some(&allowed))
                {
                    semantic_lists.push(("original".to_string(), r, original_weight));
                }
            }
            for variant in &vec_variants {
                if let Some(emb) = semantic.embed_query(variant).await {
                    let db = conn.lock().await;
                    if let Ok(r) =
                        semantic.search_with_embedding_filtered(&db, &emb, n, Some(&allowed))
                    {
                        semantic_lists.push((format!("vec: {variant}"), r, 1.0));
                    }
                }
            }
            for h in &expansion.hyde {
                if let Some(emb) = semantic.embed_query(h).await {
                    let db = conn.lock().await;
                    if let Ok(r) =
                        semantic.search_with_embedding_filtered(&db, &emb, n, Some(&allowed))
                    {
                        semantic_lists.push((format!("hyde: {}", truncate_label(h)), r, 1.0));
                    }
                }
            }
        }

        let bm25_weighted: Vec<(&str, &[SearchResult], f64)> = bm25_lists
            .iter()
            .map(|(l, r, w)| (l.as_str(), r.as_slice(), *w))
            .collect();
        let semantic_weighted: Vec<(&str, &[SearchResult], f64)> = semantic_lists
            .iter()
            .map(|(l, r, w)| (l.as_str(), r.as_slice(), *w))
            .collect();

        let mut fused = rrf_fusion_expanded_labeled(&bm25_weighted, &semantic_weighted);
        fused.retain(|r| documents.contains_key(&r.id));

        let query_terms: Vec<&str> = query.split_whitespace().collect();
        if query_terms.len() >= 2 && !fused.is_empty() {
            apply_proximity_boost(&mut fused, &query_terms, documents);
        }

        self.apply_rerank(&mut fused, query, limit, documents).await;

        fused.truncate(limit);
        for r in &mut fused {
            if let Some(doc) = documents.get(&r.id) {
                r.snippet = Some(extract_snippet(&doc.content, query, SNIPPET_MAX_LEN));
            }
        }
        Ok(fused)
    }
}

/// Apply Reciprocal Rank Fusion across multiple result lists.
pub fn rrf_fusion(
    bm25: &[SearchResult],
    fts5: &[SearchResult],
    semantic: &[SearchResult],
) -> Vec<HybridResult> {
    let mut rrf_scores: HashMap<String, f64> = HashMap::new();
    let mut bm25_scores: HashMap<String, f64> = HashMap::new();
    let mut fts5_scores: HashMap<String, f64> = HashMap::new();
    let mut semantic_scores: HashMap<String, f64> = HashMap::new();

    for (rank, r) in bm25.iter().enumerate() {
        *rrf_scores.entry(r.id.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank as f64 + 1.0);
        bm25_scores.insert(r.id.clone(), r.score);
    }
    for (rank, r) in fts5.iter().enumerate() {
        *rrf_scores.entry(r.id.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank as f64 + 1.0);
        fts5_scores.insert(r.id.clone(), r.score);
    }
    for (rank, r) in semantic.iter().enumerate() {
        *rrf_scores.entry(r.id.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank as f64 + 1.0);
        semantic_scores.insert(r.id.clone(), r.score);
    }

    let mut ranked: Vec<(String, f64)> = rrf_scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    ranked
        .into_iter()
        .map(|(id, score)| HybridResult {
            bm25_score: *bm25_scores.get(&id).unwrap_or(&0.0),
            fts5_score: *fts5_scores.get(&id).unwrap_or(&0.0),
            semantic_score: *semantic_scores.get(&id).unwrap_or(&0.0),
            rerank_score: 0.0,
            snippet: None,
            matched_queries: Vec::new(),
            id,
            score,
            content: String::new(),
            path: String::new(),
        })
        .collect()
}

/// Weighted RRF fusion across lexical (BM25) and semantic result lists.
pub fn rrf_fusion_expanded(
    bm25_lists: &[(&[SearchResult], f64)],
    semantic_lists: &[(&[SearchResult], f64)],
) -> Vec<HybridResult> {
    let bm25_labeled: Vec<(&str, &[SearchResult], f64)> =
        bm25_lists.iter().map(|(r, w)| ("", *r, *w)).collect();
    let semantic_labeled: Vec<(&str, &[SearchResult], f64)> =
        semantic_lists.iter().map(|(r, w)| ("", *r, *w)).collect();
    rrf_fusion_expanded_labeled(&bm25_labeled, &semantic_labeled)
}

/// Weighted RRF fusion that records which query variants contributed to each hit.
pub fn rrf_fusion_expanded_labeled(
    bm25_lists: &[(&str, &[SearchResult], f64)],
    semantic_lists: &[(&str, &[SearchResult], f64)],
) -> Vec<HybridResult> {
    let mut rrf_scores: HashMap<String, f64> = HashMap::new();
    let mut bm25_scores: HashMap<String, f64> = HashMap::new();
    let mut semantic_scores: HashMap<String, f64> = HashMap::new();
    let mut matched: HashMap<String, Vec<String>> = HashMap::new();

    for (label, list, weight) in bm25_lists {
        for (rank, r) in list.iter().enumerate() {
            *rrf_scores.entry(r.id.clone()).or_insert(0.0) += weight / (RRF_K + rank as f64 + 1.0);
            let entry = bm25_scores.entry(r.id.clone()).or_insert(r.score);
            if r.score > *entry {
                *entry = r.score;
            }
            if !label.is_empty() {
                let list_labels = matched.entry(r.id.clone()).or_default();
                if !list_labels.iter().any(|l| l == label) {
                    list_labels.push((*label).to_string());
                }
            }
        }
    }
    for (label, list, weight) in semantic_lists {
        for (rank, r) in list.iter().enumerate() {
            *rrf_scores.entry(r.id.clone()).or_insert(0.0) += weight / (RRF_K + rank as f64 + 1.0);
            let entry = semantic_scores.entry(r.id.clone()).or_insert(r.score);
            if r.score > *entry {
                *entry = r.score;
            }
            if !label.is_empty() {
                let list_labels = matched.entry(r.id.clone()).or_default();
                if !list_labels.iter().any(|l| l == label) {
                    list_labels.push((*label).to_string());
                }
            }
        }
    }

    let mut ranked: Vec<(String, f64)> = rrf_scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    ranked
        .into_iter()
        .map(|(id, score)| HybridResult {
            bm25_score: *bm25_scores.get(&id).unwrap_or(&0.0),
            fts5_score: 0.0,
            semantic_score: *semantic_scores.get(&id).unwrap_or(&0.0),
            rerank_score: 0.0,
            snippet: None,
            matched_queries: matched.remove(&id).unwrap_or_default(),
            id,
            score,
            content: String::new(),
            path: String::new(),
        })
        .collect()
}

fn truncate_label(text: &str) -> String {
    let mut out: String = text.chars().take(60).collect();
    if text.chars().count() > 60 {
        out.push_str("...");
    }
    out
}

/// Calculate proximity-boosted score: `score * (1 + 1/(1+min_span))`.
pub fn proximity_boost(score: f64, min_span: usize) -> f64 {
    score * (1.0 + 1.0 / (1.0 + min_span as f64))
}

/// Apply proximity boost to top results.
fn apply_proximity_boost(
    results: &mut [HybridResult],
    query_terms: &[&str],
    documents: &HashMap<String, Document>,
) {
    let top_n = results.len().min(RERANK_TOP_N);
    for r in results.iter_mut().take(top_n) {
        if let Some(doc) = documents.get(&r.id) {
            let content_lower = doc.content.to_lowercase();
            if let Some(span) = find_min_span(&content_lower, query_terms) {
                r.score = proximity_boost(r.score, span);
            }
        }
    }
    results.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

/// Find the smallest window in content containing all query terms.
///
/// Returns the span in characters, or None if not all terms found.
fn find_min_span(content_lower: &str, terms: &[&str]) -> Option<usize> {
    let mut positions: HashMap<&str, Vec<usize>> = HashMap::new();

    for &term in terms {
        let term_lower = term.to_lowercase();
        if term_lower.is_empty() {
            continue;
        }
        let advance = term_lower.chars().next().map(char::len_utf8).unwrap_or(1);
        let mut pos_list = Vec::new();
        let mut start = 0usize;
        while start < content_lower.len() {
            let Some(idx) = content_lower[start..].find(&term_lower) else {
                break;
            };
            let absolute = start + idx;
            pos_list.push(absolute);
            start = absolute + advance;
        }
        if pos_list.is_empty() {
            return None;
        }
        positions.insert(term, pos_list);
    }

    let term_list: Vec<&&str> = positions.keys().collect();
    let mut min_span = usize::MAX;

    for &start_term in &term_list {
        for &start_pos in &positions[start_term] {
            let mut max_end = start_pos;
            let mut valid = true;
            for &t in &term_list {
                let best = positions[t]
                    .iter()
                    .min_by_key(|&&p| (p as isize - start_pos as isize).unsigned_abs());
                match best {
                    Some(&p) => {
                        max_end = max_end.max(p + t.len());
                    }
                    None => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                let span = max_end.saturating_sub(start_pos);
                min_span = min_span.min(span);
            }
        }
    }

    if min_span == usize::MAX {
        None
    } else {
        Some(min_span)
    }
}

/// Extract a context window around the first query term match.
pub fn extract_snippet(content: &str, query: &str, max_len: usize) -> String {
    let terms: Vec<&str> = query.split_whitespace().collect();
    let content_lower = content.to_lowercase();

    for term in &terms {
        let term_lower = term.to_lowercase();
        if let Some(idx) = content_lower.find(&term_lower) {
            let start = content.floor_char_boundary(idx.saturating_sub(max_len / 3));
            let end = content.floor_char_boundary((start + max_len).min(content.len()));
            if start <= end {
                return content[start..end].to_string();
            }
        }
    }

    let end = content.floor_char_boundary(content.len().min(max_len));
    content[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_fusion_combines_results() {
        let bm25 = vec![
            SearchResult {
                id: "d1".into(),
                score: 10.0,
                content: String::new(),
                path: String::new(),
            },
            SearchResult {
                id: "d2".into(),
                score: 5.0,
                content: String::new(),
                path: String::new(),
            },
        ];
        let fts5 = vec![
            SearchResult {
                id: "d2".into(),
                score: 8.0,
                content: String::new(),
                path: String::new(),
            },
            SearchResult {
                id: "d3".into(),
                score: 3.0,
                content: String::new(),
                path: String::new(),
            },
        ];
        let semantic = vec![];

        let fused = rrf_fusion(&bm25, &fts5, &semantic);

        // d2 appears in both lists → highest RRF score
        assert_eq!(fused[0].id, "d2");
        // d2 RRF = 1/(60+1+1) + 1/(60+0+1) = 1/62 + 1/61
        let expected_d2 = 1.0 / (RRF_K + 2.0) + 1.0 / (RRF_K + 1.0);
        assert!((fused[0].score - expected_d2).abs() < 1e-10);
    }

    #[test]
    fn rrf_fusion_preserves_per_engine_scores() {
        let bm25 = vec![SearchResult {
            id: "d1".into(),
            score: 5.5,
            content: String::new(),
            path: String::new(),
        }];
        let fts5 = vec![SearchResult {
            id: "d1".into(),
            score: 3.3,
            content: String::new(),
            path: String::new(),
        }];
        let semantic = vec![SearchResult {
            id: "d1".into(),
            score: 0.9,
            content: String::new(),
            path: String::new(),
        }];

        let fused = rrf_fusion(&bm25, &fts5, &semantic);
        assert_eq!(fused.len(), 1);
        assert!((fused[0].bm25_score - 5.5).abs() < f64::EPSILON);
        assert!((fused[0].fts5_score - 3.3).abs() < f64::EPSILON);
        assert!((fused[0].semantic_score - 0.9).abs() < f64::EPSILON);
    }

    #[test]
    fn rrf_fusion_empty_inputs() {
        let fused = rrf_fusion(&[], &[], &[]);
        assert!(fused.is_empty());
    }

    #[test]
    fn proximity_boost_calculation() {
        let score = 1.0;
        let boosted = proximity_boost(score, 5);
        // 1.0 * (1 + 1/(1+5)) = 1.0 * (1 + 1/6) ≈ 1.1667
        let expected = 1.0 * (1.0 + 1.0 / 6.0);
        assert!((boosted - expected).abs() < 1e-10);
    }

    #[test]
    fn proximity_boost_zero_span() {
        let boosted = proximity_boost(1.0, 0);
        // 1.0 * (1 + 1/(1+0)) = 1.0 * 2.0 = 2.0
        assert!((boosted - 2.0).abs() < 1e-10);
    }

    #[test]
    fn snippet_extraction_finds_term() {
        let content = "The quick brown fox jumps over the lazy dog";
        let snippet = extract_snippet(content, "fox", 20);
        assert!(snippet.contains("fox"));
    }

    #[test]
    fn snippet_extraction_fallback_to_start() {
        let content = "Hello world, this is a test document";
        let snippet = extract_snippet(content, "nonexistent", 10);
        assert_eq!(snippet, "Hello worl");
    }

    #[test]
    fn snippet_extraction_respects_max_len() {
        let content = "a".repeat(1000);
        let snippet = extract_snippet(&content, "a", 50);
        assert!(snippet.len() <= 50);
    }

    #[test]
    fn find_min_span_all_terms_present() {
        let content = "the quick brown fox jumps";
        let span = find_min_span(content, &["quick", "fox"]);
        assert!(span.is_some());
    }

    #[test]
    fn find_min_span_multibyte_terms() {
        let content = "수출입은행 미팅 자료, 수출입은행 회의";
        assert!(find_min_span(content, &["수출입은행", "미팅"]).is_some());
        assert!(find_min_span(content, &["은", "행"]).is_some());
    }

    #[test]
    fn find_min_span_missing_term() {
        let content = "the quick brown fox";
        let span = find_min_span(content, &["quick", "elephant"]);
        assert!(span.is_none());
    }

    #[test]
    fn weighted_rrf_boosts_original_query() {
        let original = vec![SearchResult {
            id: "d1".into(),
            score: 1.0,
            content: String::new(),
            path: String::new(),
        }];
        let variant = vec![SearchResult {
            id: "d2".into(),
            score: 1.0,
            content: String::new(),
            path: String::new(),
        }];
        let bm25 = vec![(original.as_slice(), 2.0), (variant.as_slice(), 1.0)];
        let fused = rrf_fusion_expanded(&bm25, &[]);
        assert_eq!(fused[0].id, "d1");
        assert!((fused[0].score - 2.0 / (RRF_K + 1.0)).abs() < 1e-10);
        assert!((fused[1].score - 1.0 / (RRF_K + 1.0)).abs() < 1e-10);
    }

    #[test]
    fn weighted_rrf_combines_lexical_and_semantic() {
        let bm25 = vec![SearchResult {
            id: "d1".into(),
            score: 5.0,
            content: String::new(),
            path: String::new(),
        }];
        let sem = vec![SearchResult {
            id: "d1".into(),
            score: 0.8,
            content: String::new(),
            path: String::new(),
        }];
        let fused = rrf_fusion_expanded(&[(bm25.as_slice(), 2.0)], &[(sem.as_slice(), 2.0)]);
        assert_eq!(fused.len(), 1);
        assert_eq!(fused[0].bm25_score, 5.0);
        assert_eq!(fused[0].semantic_score, 0.8);
        assert!((fused[0].score - 4.0 / (RRF_K + 1.0)).abs() < 1e-10);
    }

    #[test]
    fn find_min_span_adjacent_terms() {
        let content = "hello world";
        let span = find_min_span(content, &["hello", "world"]);
        assert!(span.is_some());
        // "hello world" → span should be 11 (from 'h' to end of 'world')
        assert!(span.unwrap() <= 11);
    }

    #[test]
    fn find_min_span_handles_korean_multibyte_terms() {
        let content = "메모리 시스템 오류 패턴 메모리 시스템 오류";
        let span = find_min_span(content, &["메모리", "시스템", "오류"]);
        assert!(span.is_some());
        let repeated = "메모리 오류 메모리 오류";
        assert!(find_min_span(repeated, &["메모리", "오류"]).is_some());
        let tail = "문서 끝 메모리";
        assert!(find_min_span(tail, &["메모리"]).is_some());
    }

    #[test]
    fn proximity_boost_handles_korean_documents_without_panic() {
        let mut results = vec![HybridResult {
            id: "ko".into(),
            score: 1.0,
            content: String::new(),
            path: "/docs/ko.md".into(),
            bm25_score: 1.0,
            fts5_score: 0.0,
            semantic_score: 0.0,
            rerank_score: 0.0,
            snippet: None,
            matched_queries: Vec::new(),
        }];
        let mut documents = HashMap::new();
        documents.insert(
            "ko".to_string(),
            Document {
                id: "ko".to_string(),
                content: "메모리 시스템 오류 패턴에 대한 한국어 문서입니다. 메모리 시스템"
                    .to_string(),
                path: "/docs/ko.md".to_string(),
                modified_at: 0,
                indexed_at: 0,
                freshness_bucket: String::new(),
                retention_signal: String::new(),
                parent_id: None,
                content_type: "prose".to_string(),
            },
        );
        apply_proximity_boost(&mut results, &["메모리", "시스템", "오류"], &documents);
        assert!(results[0].score > 1.0);
    }

    #[test]
    fn extract_snippet_handles_korean_boundaries() {
        let content = format!(
            "{}메모리 시스템 오류 패턴{}",
            "가".repeat(200),
            "나".repeat(200)
        );
        let snippet = extract_snippet(&content, "메모리", 30);
        assert!(snippet.is_char_boundary(0));
        assert!(snippet.len() <= 30);
        let fallback = extract_snippet(&"메".repeat(200), "없는용어", 10);
        assert!(!fallback.is_empty());
        assert!(fallback.chars().count() <= 4);
    }
}
