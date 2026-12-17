//! Cross-encoder reranking via Cohere/Jina-compatible `/rerank` HTTP API.

use std::time::Duration;

use crate::types::RERANKER_TEXT_TRUNCATION;

const RERANK_TIMEOUT_SECS: u64 = 10;

/// A passage to rerank: id, text, and pre-rerank score.
#[derive(Debug, Clone)]
pub struct RerankPassage {
    pub id: String,
    pub text: String,
    pub score: f64,
}

struct RerankHttp {
    base_url: String,
    model: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

/// Reranker for cross-encoder scoring of query-passage pairs.
///
/// When disabled (or when no HTTP backend is configured), acts as a pass-through
/// that preserves existing score ordering. When the HTTP backend fails, falls
/// back to the pass-through ordering.
pub struct Reranker {
    enabled: bool,
    http: Option<RerankHttp>,
}

impl Reranker {
    /// Create a reranker. When `enabled` is false, `rerank` is a pass-through.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            http: None,
        }
    }

    /// Create an HTTP reranker backed by a Cohere/Jina-compatible `/rerank` API.
    pub fn http(base_url: &str, model: &str, api_key: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(RERANK_TIMEOUT_SECS))
            .build()
            .expect("reqwest client must build");
        Self {
            enabled: true,
            http: Some(RerankHttp {
                base_url: base_url.trim_end_matches('/').to_string(),
                model: model.to_string(),
                api_key,
                client,
            }),
        }
    }

    /// Whether the reranker is active.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Rerank passages by relevance to the query.
    pub async fn rerank(
        &self,
        query: &str,
        passages: &[RerankPassage],
        limit: usize,
    ) -> Vec<(String, f64)> {
        if !self.enabled || passages.is_empty() {
            return pass_through(passages, limit);
        }
        let Some(http) = &self.http else {
            return pass_through(passages, limit);
        };
        match http_rerank(http, query, passages, limit).await {
            Some(results) if !results.is_empty() => results,
            _ => pass_through(passages, limit),
        }
    }
}

fn pass_through(passages: &[RerankPassage], limit: usize) -> Vec<(String, f64)> {
    let mut sorted: Vec<(String, f64)> = passages
        .iter()
        .map(|p| (p.id.clone(), p.score))
        .collect();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    sorted.truncate(limit);
    sorted
}

async fn http_rerank(
    http: &RerankHttp,
    query: &str,
    passages: &[RerankPassage],
    limit: usize,
) -> Option<Vec<(String, f64)>> {
    let url = format!("{}/rerank", http.base_url);
    let documents: Vec<&str> = passages
        .iter()
        .map(|p| truncate_chars(&p.text, RERANKER_TEXT_TRUNCATION))
        .collect();
    let body = serde_json::json!({
        "model": http.model,
        "query": query,
        "documents": documents,
        "top_n": limit,
        "return_documents": false,
    });
    let mut req = http.client.post(&url).json(&body);
    if let Some(key) = &http.api_key {
        req = req.bearer_auth(key);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data: serde_json::Value = resp.json().await.ok()?;
    let results = data.get("results")?.as_array()?;
    let out: Vec<(String, f64)> = results
        .iter()
        .filter_map(|item| {
            let idx = item.get("index")?.as_u64()? as usize;
            let score = item.get("relevance_score")?.as_f64()?;
            let id = passages.get(idx)?.id.clone();
            Some((id, score))
        })
        .collect();
    Some(out)
}

fn truncate_chars(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Rank-aware blending: top 1-3 keep 75% original + 25% rerank score;
/// lower ranks progressively rely more on rerank, up to 60%.
pub fn blend_rerank_score(original: f64, rerank: f64, rank: usize) -> f64 {
    let rerank_weight = if rank < 3 {
        0.25
    } else {
        (0.25 + 0.05 * (rank - 2) as f64).min(0.60)
    };
    original * (1.0 - rerank_weight) + rerank * rerank_weight
}

#[cfg(test)]
mod tests {
    use super::*;

    fn passages() -> Vec<RerankPassage> {
        vec![
            RerankPassage {
                id: "doc1".into(),
                text: "alpha".into(),
                score: 0.5,
            },
            RerankPassage {
                id: "doc2".into(),
                text: "beta".into(),
                score: 0.9,
            },
            RerankPassage {
                id: "doc3".into(),
                text: "gamma".into(),
                score: 0.7,
            },
        ]
    }

    #[tokio::test]
    async fn disabled_reranker_passes_through_sorted() {
        let reranker = Reranker::new(false);
        let result = reranker.rerank("test query", &passages(), 10).await;
        assert_eq!(result[0].0, "doc2");
        assert_eq!(result[1].0, "doc3");
        assert_eq!(result[2].0, "doc1");
    }

    #[tokio::test]
    async fn rerank_respects_limit() {
        let reranker = Reranker::new(false);
        let result = reranker.rerank("test", &passages(), 2).await;
        assert_eq!(result.len(), 2);
    }

    #[tokio::test]
    async fn rerank_empty_input_returns_empty() {
        let reranker = Reranker::new(true);
        let result = reranker.rerank("test", &[], 5).await;
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn http_reranker_uses_server_order_and_scores() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"results":[{"index":0,"relevance_score":0.99},{"index":2,"relevance_score":0.5}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
            req
        });
        let reranker = Reranker::http(&format!("http://{addr}/v1"), "r", Some("key".into()));
        let result = reranker.rerank("q", &passages(), 5).await;
        assert_eq!(result[0], ("doc1".to_string(), 0.99));
        assert_eq!(result[1], ("doc3".to_string(), 0.5));
        let req = handle.await.unwrap();
        assert!(req.contains("POST /v1/rerank"), "req: {req}");
        assert!(req.to_lowercase().contains("bearer key"));
        assert!(req.contains("\"model\":\"r\""));
    }

    #[tokio::test]
    async fn http_reranker_falls_back_on_failure() {
        let reranker = Reranker::http("http://127.0.0.1:1/v1", "r", None);
        let result = reranker.rerank("q", &passages(), 10).await;
        assert_eq!(result[0].0, "doc2");
        assert_eq!(result.len(), 3);
    }

    #[test]
    fn blend_top_ranks_use_25_percent_rerank() {
        let s = blend_rerank_score(1.0, 0.0, 0);
        assert!((s - 0.75).abs() < 1e-9);
        let s = blend_rerank_score(0.8, 1.0, 2);
        assert!((s - (0.8 * 0.75 + 0.25)).abs() < 1e-9);
    }

    #[test]
    fn blend_lower_ranks_increase_rerank_weight_up_to_60_percent() {
        let s3 = blend_rerank_score(1.0, 0.0, 3);
        assert!((s3 - 0.70).abs() < 1e-9);
        let s10 = blend_rerank_score(1.0, 0.0, 10);
        assert!((s10 - 0.40).abs() < 1e-9);
        let s50 = blend_rerank_score(1.0, 0.0, 50);
        assert!((s50 - 0.40).abs() < 1e-9);
    }
}
