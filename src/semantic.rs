/// Ollama embedding client and semantic search.
///
/// Ported from Python `semantic.py`. Provides an async embedding client
/// that calls the Ollama API, and a semantic search engine that combines
/// embeddings with vector storage for cached similarity search.
use std::time::Duration;

use crate::error::{OpenkbError, Result};
use crate::types::{SearchResult, EMBEDDING_TIMEOUT_SECS, SEMANTIC_BATCH_SIZE, SEMANTIC_MAX_CONTENT_CHARS};
use crate::vector_store::VectorStore;

/// Trait for embedding clients, enabling test mocking.
pub trait EmbeddingClient: Send + Sync {
    /// Embed a batch of texts, returning one embedding vector per input.
    ///
    /// Returns empty vectors for texts that fail to embed.
    fn embed(
        &self,
        texts: Vec<String>,
    ) -> impl std::future::Future<Output = Result<Vec<Vec<f32>>>> + Send;
}

/// Ollama-compatible embedding client using the OpenAI-style `/embeddings` endpoint.
pub struct OllamaEmbeddingClient {
    base_url: String,
    model: String,
    client: reqwest::Client,
}

impl OllamaEmbeddingClient {
    /// Create a new client pointing at the given Ollama base URL.
    pub fn new(base_url: &str, model: &str) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(EMBEDDING_TIMEOUT_SECS))
            .build()
            .expect("reqwest client must build");

        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            client,
        }
    }
}

impl EmbeddingClient for OllamaEmbeddingClient {
    async fn embed(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        let url = format!("{}/embeddings", self.base_url);
        let body = serde_json::json!({
            "model": self.model,
            "input": texts,
        });

        let resp = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| OpenkbError::Embedding(format!("HTTP request failed: {e}")))?;

        if !resp.status().is_success() {
            return Err(OpenkbError::Embedding(format!(
                "Ollama returned status {}",
                resp.status()
            )));
        }

        let data: serde_json::Value = resp.json().await.map_err(|e| {
            OpenkbError::Embedding(format!("Failed to parse response: {e}"))
        })?;

        let embeddings = data["data"]
            .as_array()
            .ok_or_else(|| OpenkbError::Embedding("Missing 'data' array in response".into()))?
            .iter()
            .map(|item| {
                item["embedding"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_f64().map(|f| f as f32))
                            .collect::<Vec<f32>>()
                    })
                    .unwrap_or_default()
            })
            .collect();

        Ok(embeddings)
    }
}

/// Semantic search engine combining an embedding client with vector storage.
pub struct SemanticSearch<C: EmbeddingClient> {
    client: C,
    store: VectorStore,
    indexed: bool,
}

impl<C: EmbeddingClient> SemanticSearch<C> {
    /// Create a new semantic search engine.
    pub fn new(client: C, store: VectorStore) -> Self {
        Self {
            client,
            store,
            indexed: false,
        }
    }

    /// Index a batch of documents, skipping those with valid cache entries.
    ///
    /// Documents are embedded in batches of `SEMANTIC_BATCH_SIZE` and stored
    /// in the vector store. Content is truncated to `SEMANTIC_MAX_CONTENT_CHARS`.
    pub async fn index(
        &mut self,
        conn: &rusqlite::Connection,
        documents: &[(String, String)], // (doc_id, content)
    ) -> Result<()> {
        // Filter out cached documents
        let mut uncached: Vec<(String, String)> = Vec::new();
        for (doc_id, content) in documents {
            let truncated = truncate_content(content);
            if self.store.is_cache_valid(conn, doc_id, &truncated)? {
                continue;
            }
            uncached.push((doc_id.clone(), truncated));
        }

        // Batch embed uncached documents
        for chunk in uncached.chunks(SEMANTIC_BATCH_SIZE) {
            let texts: Vec<String> = chunk.iter().map(|(_, content)| content.clone()).collect();
            let embeddings = match self.client.embed(texts).await {
                Ok(embs) => embs,
                Err(e) => {
                    tracing::warn!("Batch embedding failed: {e}");
                    continue;
                }
            };

            let batch_items: Vec<(String, String, Vec<f32>)> = chunk
                .iter()
                .zip(embeddings.into_iter())
                .filter(|(_, emb)| !emb.is_empty())
                .map(|((doc_id, content), emb)| (doc_id.clone(), content.clone(), emb))
                .collect();

            self.store.store_batch(conn, &batch_items)?;
        }

        self.indexed = true;
        Ok(())
    }

    /// Search for documents similar to the query.
    ///
    /// Embeds the query, then searches the vector store. Score is
    /// computed as cosine similarity (1.0 = identical).
    pub async fn search(
        &self,
        conn: &rusqlite::Connection,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchResult>> {
        let query_emb = match self.client.embed(vec![query.to_string()]).await {
            Ok(embs) if !embs.is_empty() && !embs[0].is_empty() => embs[0].clone(),
            Ok(_) => return Ok(Vec::new()),
            Err(e) => {
                tracing::warn!("Query embedding failed: {e}");
                return Ok(Vec::new());
            }
        };

        let results = self.store.search(conn, &query_emb, limit)?;
        Ok(results
            .into_iter()
            .map(|(doc_id, similarity)| SearchResult {
                id: doc_id,
                score: similarity,
                content: String::new(),
                path: String::new(),
            })
            .collect())
    }
}

/// Truncate content to the maximum chars for embedding.
fn truncate_content(content: &str) -> String {
    if content.len() <= SEMANTIC_MAX_CONTENT_CHARS {
        content.to_string()
    } else {
        content[..SEMANTIC_MAX_CONTENT_CHARS].to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::sync::Mutex;

    /// Mock embedding client for testing.
    struct MockEmbeddingClient {
        responses: Mutex<Vec<Vec<Vec<f32>>>>,
    }

    impl MockEmbeddingClient {
        fn new(responses: Vec<Vec<Vec<f32>>>) -> Self {
            Self {
                responses: Mutex::new(responses),
            }
        }

        fn fixed(embedding: Vec<f32>) -> Self {
            Self {
                responses: Mutex::new(vec![vec![embedding]]),
            }
        }
    }

    impl EmbeddingClient for MockEmbeddingClient {
        async fn embed(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
            let mut responses = self.responses.lock().unwrap();
            if responses.is_empty() {
                return Ok(texts.iter().map(|_| Vec::new()).collect());
            }
            let response = responses.remove(0);
            let mut result = response;
            while result.len() < texts.len() {
                result.push(Vec::new());
            }
            Ok(result)
        }
    }

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        let store = VectorStore::new("test-model");
        store.init_tables(&conn).expect("init_tables");
        conn
    }

    #[test]
    fn ollama_client_creation() {
        let client = OllamaEmbeddingClient::new("http://localhost:11434/v1", "bge-m3:latest");
        assert_eq!(client.base_url, "http://localhost:11434/v1");
        assert_eq!(client.model, "bge-m3:latest");
    }

    #[test]
    fn ollama_client_strips_trailing_slash() {
        let client = OllamaEmbeddingClient::new("http://localhost:11434/v1/", "bge-m3:latest");
        assert_eq!(client.base_url, "http://localhost:11434/v1");
    }

    #[test]
    fn truncate_content_short() {
        let content = "short";
        assert_eq!(truncate_content(content), "short");
    }

    #[test]
    fn truncate_content_long() {
        let content = "a".repeat(5000);
        let truncated = truncate_content(&content);
        assert_eq!(truncated.len(), SEMANTIC_MAX_CONTENT_CHARS);
    }

    #[tokio::test]
    async fn search_empty_index_returns_empty() {
        let conn = setup_db();
        let mock = MockEmbeddingClient::fixed(vec![0.1, 0.2, 0.3]);
        let store = VectorStore::new("test-model");
        let search = SemanticSearch::new(mock, store);

        let results = search.search(&conn, "test query", 5).await.expect("search");
        assert!(results.is_empty());
    }

    #[tokio::test]
    async fn index_and_search() {
        let conn = setup_db();
        let mock = MockEmbeddingClient::new(vec![
            // First call: index embeddings
            vec![vec![1.0, 0.0, 0.0], vec![0.0, 1.0, 0.0]],
            // Second call: query embedding
            vec![vec![0.9, 0.1, 0.0]],
        ]);
        let store = VectorStore::new("test-model");
        store.init_tables(&conn).expect("init");
        let mut search = SemanticSearch::new(mock, store);

        let docs = vec![
            ("doc1".to_string(), "hello world".to_string()),
            ("doc2".to_string(), "goodbye world".to_string()),
        ];
        search.index(&conn, &docs).await.expect("index");

        let results = search.search(&conn, "hello", 5).await.expect("search");
        assert!(!results.is_empty());
        // doc1 embedding [1,0,0] is closer to query [0.9,0.1,0]
        assert_eq!(results[0].id, "doc1");
    }

    #[tokio::test]
    async fn content_hash_skipping() {
        let conn = setup_db();
        let store = VectorStore::new("test-model");
        store.init_tables(&conn).expect("init");

        // Pre-store an embedding
        store
            .store(&conn, "doc1", "hello world", &[1.0, 0.0, 0.0])
            .expect("pre-store");

        // Mock that should NOT be called for doc1 (cached)
        let mock = MockEmbeddingClient::new(vec![
            // Only doc2 should be embedded
            vec![vec![0.0, 1.0, 0.0]],
            // Query embedding
            vec![vec![1.0, 0.0, 0.0]],
        ]);
        let mut search = SemanticSearch::new(mock, store);

        let docs = vec![
            ("doc1".to_string(), "hello world".to_string()),
            ("doc2".to_string(), "goodbye world".to_string()),
        ];
        search.index(&conn, &docs).await.expect("index");

        let results = search.search(&conn, "hello", 5).await.expect("search");
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn search_handles_embedding_failure_gracefully() {
        let conn = setup_db();
        let mock = MockEmbeddingClient::new(vec![]);
        let store = VectorStore::new("test-model");
        let search = SemanticSearch::new(mock, store);

        let results = search.search(&conn, "test", 5).await.expect("search");
        assert!(results.is_empty());
    }
}
