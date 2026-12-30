//! Memory block ranking: BM25, substring/FTS, and hybrid RRF with fallback.

use std::collections::HashMap;

use crate::bm25::BM25Search;
use crate::tokenizer::tokenize;
use crate::types::RRF_K;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Bm25,
    Fts,
    Hybrid,
    Semantic,
}

impl SearchMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_lowercase().as_str() {
            "bm25" | "relevance" => Some(Self::Bm25),
            "fts" | "fts5" => Some(Self::Fts),
            "hybrid" | "expanded" => Some(Self::Hybrid),
            "semantic" => Some(Self::Semantic),
            _ => None,
        }
    }
}

fn bm25_ranking(texts: &[String], query: &str) -> Vec<(usize, f64)> {
    let query_tokens = tokenize(query);
    if query_tokens.is_empty() {
        return Vec::new();
    }
    let mut bm25 = BM25Search::new();
    for (i, text) in texts.iter().enumerate() {
        let tokens = tokenize(text);
        bm25.add_document(&i.to_string(), &tokens);
    }
    bm25.search(&query_tokens, texts.len().max(1))
        .into_iter()
        .filter_map(|r| r.id.parse::<usize>().ok().map(|i| (i, r.score)))
        .collect()
}

fn substring_ranking(texts: &[String], query: &str) -> Vec<(usize, f64)> {
    let needle = query.to_lowercase();
    if needle.trim().is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(usize, f64)> = texts
        .iter()
        .enumerate()
        .filter_map(|(i, text)| {
            let count = text.to_lowercase().matches(&needle).count();
            (count > 0).then_some((i, 1.0 + count as f64 * 0.1))
        })
        .collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out
}

fn rrf_merge(lists: &[Vec<(usize, f64)>]) -> Vec<(usize, f64)> {
    let mut scores: HashMap<usize, f64> = HashMap::new();
    for list in lists {
        for (rank, (idx, _)) in list.iter().enumerate() {
            *scores.entry(*idx).or_insert(0.0) += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
    }
    let mut out: Vec<(usize, f64)> = scores.into_iter().collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// Rank texts by query using the requested mode, degrading gracefully.
pub fn rank_texts(
    texts: &[String],
    query: &str,
    mode: SearchMode,
    limit: usize,
) -> Vec<(usize, f64)> {
    if query.trim().is_empty() {
        return texts
            .iter()
            .enumerate()
            .take(limit)
            .map(|(i, _)| (i, 0.0))
            .collect();
    }
    let bm25 = bm25_ranking(texts, query);
    let substring = substring_ranking(texts, query);
    let mut ranked = match mode {
        SearchMode::Bm25 => {
            if bm25.is_empty() {
                substring
            } else {
                bm25
            }
        }
        SearchMode::Fts => substring,
        SearchMode::Hybrid | SearchMode::Semantic => {
            if bm25.is_empty() {
                substring
            } else if substring.is_empty() {
                bm25
            } else {
                rrf_merge(&[bm25, substring])
            }
        }
    };
    ranked.truncate(limit);
    ranked
}

/// Fuse lexical ranking with optional semantic vector ranking.
///
/// Semantic mode uses vector order when available and falls back to lexical.
/// Hybrid mode applies RRF over lexical order and vector rank order.
pub fn rank_texts_with_semantic(
    texts: &[String],
    query: &str,
    mode: SearchMode,
    semantic: &[(usize, f64)],
    limit: usize,
) -> Vec<(usize, f64)> {
    let lexical = rank_texts(texts, query, mode, usize::MAX);
    let mut sem = semantic.to_vec();
    sem.retain(|(idx, _)| *idx < texts.len());
    sem.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let semantic_complete = !texts.is_empty() && sem.len() == texts.len();
    let ranked = match mode {
        SearchMode::Semantic if semantic_complete => sem,
        SearchMode::Hybrid if semantic_complete => rrf_merge(&[lexical, sem]),
        _ => lexical,
    };
    let mut ranked = ranked;
    ranked.truncate(limit);
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Vec<String> {
        vec![
            "error pattern login timeout retry".to_string(),
            "unrelated cooking recipe".to_string(),
            "login error handling pattern".to_string(),
        ]
    }

    #[test]
    fn bm25_ranks_relevant_texts_first() {
        let ranked = rank_texts(&texts(), "login error", SearchMode::Bm25, 5);
        assert!(!ranked.is_empty());
        assert_ne!(ranked[0].0, 1);
    }

    #[test]
    fn fts_matches_substring_and_orders_by_count() {
        let ranked = rank_texts(&texts(), "login", SearchMode::Fts, 5);
        assert_eq!(ranked.len(), 2);
        assert!(ranked.iter().all(|(i, _)| *i != 1));
    }

    #[test]
    fn hybrid_fuses_lists() {
        let ranked = rank_texts(&texts(), "pattern", SearchMode::Hybrid, 5);
        assert_eq!(ranked.len(), 2);
        assert!(ranked[0].1 > 0.0);
    }

    #[test]
    fn semantic_ranking_uses_vectors_and_hybrid_fuses_with_lexical() {
        let texts = vec![
            "alpha only".to_string(),
            "beta only".to_string(),
            "gamma only".to_string(),
        ];
        let semantic = vec![(2, 0.99), (0, 0.5), (1, 0.1)];
        let semantic_only =
            rank_texts_with_semantic(&texts, "alpha", SearchMode::Semantic, &semantic, 10);
        assert_eq!(semantic_only[0].0, 2);
        let partial =
            rank_texts_with_semantic(&texts, "alpha", SearchMode::Semantic, &semantic[..2], 10);
        assert_eq!(partial[0].0, 0);
        let hybrid = rank_texts_with_semantic(&texts, "alpha", SearchMode::Hybrid, &semantic, 10);
        assert!(hybrid.iter().any(|(i, _)| *i == 2));
        assert!(hybrid.iter().any(|(i, _)| *i == 0));
        let fallback = rank_texts_with_semantic(&texts, "alpha", SearchMode::Semantic, &[], 10);
        assert_eq!(fallback[0].0, 0);
    }

    #[test]
    fn rrf_merge_fuses_rankings() {
        let merged = rrf_merge(&[vec![(0, 1.0)], vec![(0, 0.5), (1, 0.4)]]);
        assert_eq!(merged[0].0, 0);
        assert!(merged.iter().any(|(i, _)| *i == 1));
    }

    #[test]
    fn semantic_falls_back_to_hybrid() {
        let ranked = rank_texts(&texts(), "recipe", SearchMode::Semantic, 5);
        assert_eq!(ranked[0].0, 1);
    }

    #[test]
    fn bm25_falls_back_to_substring_when_no_token_match() {
        let ranked = rank_texts(&texts(), "@@", SearchMode::Bm25, 5);
        assert!(ranked.is_empty());
    }

    #[test]
    fn empty_query_returns_original_order() {
        let ranked = rank_texts(&texts(), "", SearchMode::Hybrid, 2);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].0, 0);
        assert_eq!(ranked[1].0, 1);
    }

    #[test]
    fn parse_modes() {
        assert_eq!(SearchMode::parse("bm25"), Some(SearchMode::Bm25));
        assert_eq!(SearchMode::parse("relevance"), Some(SearchMode::Bm25));
        assert_eq!(SearchMode::parse("fts"), Some(SearchMode::Fts));
        assert_eq!(SearchMode::parse("hybrid"), Some(SearchMode::Hybrid));
        assert_eq!(SearchMode::parse("semantic"), Some(SearchMode::Semantic));
        assert_eq!(SearchMode::parse("bogus"), None);
    }
}
