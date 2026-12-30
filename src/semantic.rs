/// Ollama embedding client and semantic search.
///
/// Ported from Python `semantic.py`. Provides an async embedding client
/// that calls the Ollama API, and a semantic search engine that combines
/// embeddings with vector storage for cached similarity search.
use std::time::Duration;

use crate::error::{OpenkbError, Result};
use crate::types::{
    SearchResult, EMBEDDING_TIMEOUT_SECS, SEMANTIC_BATCH_SIZE, SEMANTIC_MAX_CONTENT_CHARS,
};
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
    api_key: Option<String>,
    client: reqwest::Client,
}

impl OllamaEmbeddingClient {
    /// Create a new client pointing at the given Ollama/OpenAI-compatible base URL.
    pub fn new(base_url: &str, model: &str) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(EMBEDDING_TIMEOUT_SECS))
            .build()
            .expect("reqwest client must build");

        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            api_key: None,
            client,
        }
    }

    /// Attach an optional bearer token.
    pub fn with_api_key(mut self, api_key: Option<String>) -> Self {
        self.api_key = api_key;
        self
    }
}

impl EmbeddingClient for OllamaEmbeddingClient {
    async fn embed(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        let url = format!("{}/embeddings", self.base_url);
        let body = serde_json::json!({
            "model": self.model,
            "input": texts,
        });

        let mut request = self.client.post(&url).json(&body);
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        let resp = request
            .send()
            .await
            .map_err(|e| OpenkbError::Embedding(format!("HTTP request failed: {e}")))?;

        if !resp.status().is_success() {
            return Err(OpenkbError::Embedding(format!(
                "Ollama returned status {}",
                resp.status()
            )));
        }

        let data: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| OpenkbError::Embedding(format!("Failed to parse response: {e}")))?;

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
    query_prefix: String,
}

impl<C: EmbeddingClient> SemanticSearch<C> {
    /// Create a new semantic search engine.
    pub fn new(client: C, store: VectorStore) -> Self {
        Self {
            client,
            store,
            indexed: false,
            query_prefix: String::new(),
        }
    }

    /// Prepend `prefix` to every query before embedding (documents are unchanged).
    pub fn with_query_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.query_prefix = prefix.into();
        self
    }

    /// Documents whose cached embedding is missing or stale.
    pub fn pending_documents(
        &self,
        conn: &rusqlite::Connection,
        documents: &[(String, String)],
    ) -> Result<Vec<(String, String)>> {
        pending_documents_with_store(&self.store, conn, documents)
    }

    /// Embed a batch of texts with the configured embedding client.
    pub async fn embed_batch(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
        self.client.embed(texts).await
    }

    /// Persist a batch of embeddings into the vector store.
    pub fn store_batch(
        &self,
        conn: &rusqlite::Connection,
        items: &[(String, String, Vec<f32>)],
    ) -> Result<()> {
        self.store.store_batch(conn, items)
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
        let uncached = self.pending_documents(conn, documents)?;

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

    /// Embed a single query string; returns None on failure.
    pub async fn embed_query(&self, query: &str) -> Option<Vec<f32>> {
        match self
            .client
            .embed(vec![format!("{}{query}", self.query_prefix)])
            .await
        {
            Ok(embs) if !embs.is_empty() && !embs[0].is_empty() => Some(embs[0].clone()),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("Query embedding failed: {e}");
                None
            }
        }
    }

    /// Search the vector store with a precomputed query embedding.
    pub fn search_with_embedding(
        &self,
        conn: &rusqlite::Connection,
        query_emb: &[f32],
        limit: usize,
    ) -> Result<Vec<SearchResult>> {
        self.search_with_embedding_filtered(conn, query_emb, limit, None)
    }

    pub fn search_with_embedding_filtered(
        &self,
        conn: &rusqlite::Connection,
        query_emb: &[f32],
        limit: usize,
        allowed: Option<&std::collections::HashSet<String>>,
    ) -> Result<Vec<SearchResult>> {
        let results = self
            .store
            .search_filtered(conn, query_emb, limit, allowed)?;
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
        let Some(query_emb) = self.embed_query(query).await else {
            return Ok(Vec::new());
        };
        self.search_with_embedding(conn, &query_emb, limit)
    }
}

/// Truncate content to the maximum bytes for embedding on a UTF-8 boundary.
fn truncate_content(content: &str) -> String {
    if content.len() <= SEMANTIC_MAX_CONTENT_CHARS {
        content.to_string()
    } else {
        let end = content.floor_char_boundary(SEMANTIC_MAX_CONTENT_CHARS);
        content[..end].to_string()
    }
}

pub fn pending_documents_with_store(
    store: &VectorStore,
    conn: &rusqlite::Connection,
    documents: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    let mut uncached = Vec::new();
    for (doc_id, content) in documents {
        let truncated = truncate_content(content);
        if store.is_cache_valid(conn, doc_id, &truncated)? {
            continue;
        }
        uncached.push((doc_id.clone(), truncated));
    }
    Ok(uncached)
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

    struct RecordingClient(std::sync::Mutex<Vec<String>>);

    impl EmbeddingClient for RecordingClient {
        async fn embed(&self, texts: Vec<String>) -> Result<Vec<Vec<f32>>> {
            self.0.lock().unwrap().extend(texts.clone());
            Ok(texts.iter().map(|_| vec![1.0]).collect())
        }
    }

    #[tokio::test]
    async fn embed_query_prepends_prefix_but_embed_batch_does_not() {
        let search =
            SemanticSearch::new(RecordingClient(Default::default()), VectorStore::new("m"))
                .with_query_prefix("task: search result | query: ");
        search.embed_query("삼성증권").await.unwrap();
        search.embed_batch(vec!["문서".to_string()]).await.unwrap();
        let seen = search.client.0.lock().unwrap().clone();
        assert_eq!(seen, vec!["task: search result | query: 삼성증권", "문서"]);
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
    async fn embedding_client_sends_bearer_auth_and_parses() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"data":[{"embedding":[0.1,0.2]}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.flush().await.unwrap();
            req
        });
        let client = OllamaEmbeddingClient::new(&format!("http://{addr}/v1"), "m")
            .with_api_key(Some("secret".into()));
        let out = client.embed(vec!["hello".into()]).await.unwrap();
        assert_eq!(out.len(), 1);
        assert!((out[0][0] - 0.1).abs() < 1e-6);
        let req = handle.await.unwrap();
        assert!(
            req.to_lowercase().contains("authorization: bearer secret"),
            "req: {req}"
        );
    }

    #[tokio::test]
    async fn embedding_client_errors_on_401() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        });
        let client = OllamaEmbeddingClient::new(&format!("http://{addr}/v1"), "m");
        assert!(client.embed(vec!["hello".into()]).await.is_err());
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

    #[test]
    fn truncate_content_respects_utf8_boundaries() {
        let korean = "가".repeat(2000);
        let truncated = truncate_content(&korean);
        assert!(truncated.len() <= SEMANTIC_MAX_CONTENT_CHARS);
        assert!(truncated.is_char_boundary(truncated.len()));
        assert!(!truncated.is_empty());
        let mixed = format!("{}지{}", "a".repeat(3998), "b".repeat(10));
        let truncated = truncate_content(&mixed);
        assert!(truncated.len() <= SEMANTIC_MAX_CONTENT_CHARS);
        let emoji = "😀".repeat(1500);
        let truncated = truncate_content(&emoji);
        assert!(truncated.len() <= SEMANTIC_MAX_CONTENT_CHARS);
    }
}
