//! Search tool handlers: documents (BM25/FTS5/semantic/hybrid) and memory blocks.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use serde::Serialize;

use crate::bm25::BM25Search;
use crate::config::resolve_api_key;
use crate::fts5::FTS5Search;
use crate::hybrid::HybridSearch;
use crate::memory_blocks::{ListFilters, MemoryBlock};
use crate::memory_search::{rank_texts_with_semantic, SearchMode};
use crate::reranker::Reranker;
use crate::semantic::{EmbeddingClient, OllamaEmbeddingClient, SemanticSearch};
use crate::tokenizer::tokenize;
use crate::types::{Document, HybridResult, SEARCH_EXCLUDED_PATH_PATTERNS, SNIPPET_MAX_LEN};
use crate::vector_store::VectorStore;

use super::super::format::{format_matched_blocks, preview, status};
use super::super::params::SearchParams;
use super::super::McpServer;

/// Structured search hit shared by MCP tools, REST endpoints, and CLI.
#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub id: String,
    pub uri: Option<String>,
    pub path: Option<String>,
    pub title: Option<String>,
    pub snippet: String,
    pub score: f64,
    pub metadata: serde_json::Value,
}

/// Bundled filter parameters for memory search.
#[derive(Clone)]
pub(crate) struct MemorySearchParams<'a> {
    pub tags: Option<&'a [String]>,
    pub min_importance: Option<f64>,
    pub max_age_days: Option<i64>,
    pub decay_aware: bool,
    pub project: Option<&'a str>,
}

impl McpServer {
    /// Handle the search tool.
    pub async fn handle_search(&self, params: SearchParams) -> String {
        if let Some(ref doc_id) = params.doc_id {
            return self.search_by_doc_id(doc_id).await;
        }

        let mode = match params.mode.as_deref() {
            None => SearchMode::Hybrid,
            Some(raw) => match SearchMode::parse(raw) {
                Some(m) => m,
                None => {
                    return status(
                        "❌",
                        "Unsupported mode",
                        &format!(
                            "invalid mode '{raw}'. Use bm25, relevance, fts, semantic, hybrid, or expanded"
                        ),
                    )
                }
            },
        };

        let query = params.query.as_deref().unwrap_or("");
        let collection = params.collection.as_deref().unwrap_or("documents");
        let limit = params.limit.unwrap_or(5).clamp(1, 100) as usize;
        let path_excludes = params.path_excludes.as_deref();
        let expand = params.expand.unwrap_or(false)
            || params
                .mode
                .as_deref()
                .map(|m| m.eq_ignore_ascii_case("expanded"))
                .unwrap_or(false);
        let mem_params = MemorySearchParams {
            tags: params.tags.as_deref(),
            min_importance: params.min_importance,
            max_age_days: params.max_age_days,
            decay_aware: params.decay_aware.unwrap_or(false),
            project: params.project.as_deref(),
        };

        match collection {
            "documents" => {
                self.search_documents(query, limit, path_excludes, mode, expand)
                    .await
            }
            "memory" => self.search_memory(query, limit, mode, mem_params).await,
            "all" => {
                let doc_result = self
                    .search_documents(query, limit, path_excludes, mode, expand)
                    .await;
                let memory_result = self.search_memory(query, limit, mode, mem_params).await;
                format!("## Documents\n\n{doc_result}\n\n## Memory\n\n{memory_result}")
            }
            other => status(
                "❌",
                "Error",
                &format!("invalid collection: '{other}'. Use 'documents', 'memory', or 'all'"),
            ),
        }
    }

    /// Search for a document by ID.
    pub(crate) async fn search_by_doc_id(&self, doc_id: &str) -> String {
        let docs = self.state.documents.lock().await;
        match docs.get(doc_id) {
            Some(doc) => {
                let path_info = if doc.path.is_empty() {
                    String::new()
                } else {
                    format!("\n**Path**: {}", doc.path)
                };
                let parent_info = match &doc.parent_id {
                    Some(pid) if !pid.is_empty() => format!("\n**Parent**: {pid}"),
                    _ => String::new(),
                };
                format!("### {}{path_info}{parent_info}\n\n{}", doc.id, doc.content)
            }
            None => status("❌", "Error", &format!("document not found: {doc_id}")),
        }
    }

    /// Search indexed documents using the requested mode, degrading to BM25.
    pub(crate) async fn search_documents(
        &self,
        query: &str,
        limit: usize,
        path_excludes: Option<&[String]>,
        mode: SearchMode,
        expand: bool,
    ) -> String {
        match self
            .collect_document_hits(query, limit, path_excludes, mode, expand, 2.0)
            .await
        {
            Err(reason) => status("ℹ️", "Info", &reason),
            Ok(hits) if hits.is_empty() => status(
                "ℹ️",
                "No results",
                &format!("no documents matching '{query}'"),
            ),
            Ok(hits) => format_document_results(&hits),
        }
    }

    pub(crate) async fn collect_document_hits(
        &self,
        query: &str,
        limit: usize,
        path_excludes: Option<&[String]>,
        mode: SearchMode,
        expand: bool,
        original_weight: f64,
    ) -> Result<Vec<SearchHit>, String> {
        if !self.state.indexing_complete.load(Ordering::Relaxed) {
            return Err("document index is still building, try again shortly".to_string());
        }
        if query.trim().is_empty() {
            return Err("provide a query to search documents".to_string());
        }
        let docs = self.state.documents.lock().await.clone();
        if docs.is_empty() {
            return Ok(Vec::new());
        }
        let filtered: HashMap<String, Document> = docs
            .iter()
            .filter(|(_, d)| !is_path_excluded(&d.path, path_excludes))
            .map(|(id, d)| (id.clone(), d.clone()))
            .collect();

        let mut hits = match mode {
            SearchMode::Bm25 => self.bm25_search_docs(query, limit, &filtered).await,
            SearchMode::Fts => match self.fts_search_docs(query, limit, &filtered).await {
                Some(r) => r,
                None => self.bm25_search_docs(query, limit, &filtered).await,
            },
            SearchMode::Semantic => {
                match self.semantic_search_docs(query, limit, &filtered).await {
                    Some(r) => r,
                    None => self.bm25_search_docs(query, limit, &filtered).await,
                }
            }
            SearchMode::Hybrid => {
                let expand_active = expand || self.state.config.query_expansion_enabled;
                match self
                    .hybrid_search_docs(query, limit, &filtered, expand_active, original_weight)
                    .await
                {
                    Some(r) => r,
                    None => self.bm25_search_docs(query, limit, &filtered).await,
                }
            }
        };
        self.annotate_context(&mut hits);
        Ok(hits)
    }

    fn annotate_context(&self, hits: &mut [SearchHit]) {
        let tree = crate::context_tree::ContextTree::new(
            self.state
                .config
                .vfs_root
                .join(".meta")
                .join("context.json"),
        );
        for hit in hits.iter_mut() {
            if let Some(path) = &hit.path {
                if !path.is_empty() {
                    if let Some(ctx) = tree.describe(path) {
                        if let Some(obj) = hit.metadata.as_object_mut() {
                            obj.insert("context".to_string(), serde_json::json!(ctx));
                        }
                    }
                }
            }
        }
    }

    async fn bm25_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
    ) -> Vec<SearchHit> {
        let query_tokens = tokenize(query);
        let allowed: std::collections::HashSet<String> = docs.keys().cloned().collect();
        let results = if self.state.bm25_ready.load(Ordering::Relaxed) {
            self.state
                .bm25_index
                .lock()
                .await
                .search_filtered(&query_tokens, limit, Some(&allowed))
        } else {
            build_bm25_from_docs(docs, None).search_filtered(&query_tokens, limit, Some(&allowed))
        };

        results
            .into_iter()
            .filter_map(|sr| {
                let doc = docs.get(&sr.id)?;
                Some(SearchHit {
                    id: sr.id,
                    uri: None,
                    path: Some(doc.path.clone()),
                    title: Some(doc_title(doc)),
                    snippet: extract_query_snippet(&doc.content, query),
                    score: sr.score,
                    metadata: serde_json::json!({
                        "source": "document",
                        "mode": "bm25",
                    }),
                })
            })
            .take(limit)
            .collect()
    }

    async fn fts_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
    ) -> Option<Vec<SearchHit>> {
        let db = self.state.doc_db.clone()?;
        let fts = FTS5Search::new("").ok()?;
        let allowed: std::collections::HashSet<String> = docs.keys().cloned().collect();
        let conn = db.lock().await;
        let results = fts
            .search_filtered(&conn, query, limit, Some(&allowed))
            .ok()?;
        drop(conn);
        let out: Vec<SearchHit> = results
            .into_iter()
            .filter_map(|r| {
                let doc = docs.get(&r.id)?;
                Some(SearchHit {
                    id: r.id,
                    uri: None,
                    path: Some(doc.path.clone()),
                    title: Some(doc_title(doc)),
                    snippet: extract_query_snippet(&doc.content, query),
                    score: r.score,
                    metadata: serde_json::json!({
                        "source": "document",
                        "mode": "fts",
                    }),
                })
            })
            .take(limit)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    async fn semantic_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
    ) -> Option<Vec<SearchHit>> {
        let db = self.state.doc_db.clone()?;
        let cfg = &self.state.config;
        let client = OllamaEmbeddingClient::new(&cfg.embedding_base_url, &cfg.embedding_model)
            .with_api_key(resolve_api_key(&cfg.embedding_base_url));
        let semantic = SemanticSearch::new(client, VectorStore::new(&cfg.embedding_model))
            .with_query_prefix(cfg.embedding_query_prefix.clone());
        let query_emb = semantic.embed_query(query).await?;
        let conn_guard = db.lock().await;
        let pairs: Vec<(String, String)> = docs
            .values()
            .map(|d| (d.id.clone(), d.content.clone()))
            .collect();
        let pending = semantic.pending_documents(&conn_guard, &pairs).ok()?;
        if !pending.is_empty() {
            return None;
        }
        let allowed: std::collections::HashSet<String> = docs.keys().cloned().collect();
        let results = semantic
            .search_with_embedding_filtered(&conn_guard, &query_emb, limit, Some(&allowed))
            .ok()?;
        drop(conn_guard);
        let out: Vec<SearchHit> = results
            .into_iter()
            .filter_map(|r| {
                let doc = docs.get(&r.id)?;
                Some(SearchHit {
                    id: r.id,
                    uri: None,
                    path: Some(doc.path.clone()),
                    title: Some(doc_title(doc)),
                    snippet: extract_query_snippet(&doc.content, query),
                    score: r.score,
                    metadata: serde_json::json!({
                        "source": "document",
                        "mode": "semantic",
                    }),
                })
            })
            .take(limit)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    async fn hybrid_search_docs(
        &self,
        query: &str,
        limit: usize,
        docs: &HashMap<String, Document>,
        expand: bool,
        original_weight: f64,
    ) -> Option<Vec<SearchHit>> {
        let db = self.state.doc_db.clone()?;
        let cfg = &self.state.config;
        let fts5 = FTS5Search::new("").ok()?;
        let bm25 = if self.state.bm25_ready.load(Ordering::Relaxed) {
            Some(self.state.bm25_index.lock().await.clone())
        } else {
            Some(build_bm25_from_docs(docs, None))
        };
        let key = resolve_api_key(&cfg.embedding_base_url);
        let client = OllamaEmbeddingClient::new(&cfg.embedding_base_url, &cfg.embedding_model)
            .with_api_key(key);
        let semantic = SemanticSearch::new(client, VectorStore::new(&cfg.embedding_model))
            .with_query_prefix(cfg.embedding_query_prefix.clone());
        let reranker = if cfg.use_reranker {
            Some(Reranker::http(
                &cfg.rerank_base_url,
                &cfg.rerank_model,
                resolve_api_key(&cfg.rerank_base_url),
            ))
        } else {
            None
        };
        let engine = HybridSearch::new(fts5, Some(semantic), bm25, reranker, None);
        let expanded_results = if expand {
            let expander = crate::query_expansion::QueryExpander::new(
                &cfg.query_expansion_base_url,
                &cfg.query_expansion_model,
                resolve_api_key(&cfg.query_expansion_base_url),
            );
            match expander.expand(query).await {
                Some(exp) if !exp.is_empty() => engine
                    .search_expanded(&db, query, &exp, limit, docs, original_weight)
                    .await
                    .ok(),
                _ => None,
            }
        } else {
            None
        };
        let results = match expanded_results {
            Some(r) => r,
            None => engine.search(&db, query, limit, docs).await.ok()?,
        };
        let out: Vec<SearchHit> = results
            .into_iter()
            .filter_map(|r| hybrid_result_to_hit(r, query, docs))
            .take(limit)
            .collect();
        (!out.is_empty()).then_some(out)
    }

    /// Semantic scores for memory blocks using cached embeddings, lazily
    /// embedding query and missing block vectors. Returns None on failure so
    /// callers fall back to lexical ranking.
    async fn memory_vector_scores(
        &self,
        query: &str,
        blocks: &[MemoryBlock],
    ) -> Option<HashMap<String, f64>> {
        if blocks.is_empty() {
            return None;
        }
        let cfg = &self.state.config;
        let backing_off = self
            .state
            .embed_backoff_until
            .lock()
            .ok()
            .map(|t| t.is_some_and(|until| until > std::time::Instant::now()))
            .unwrap_or(false);
        if backing_off {
            return None;
        }
        let cached = {
            let store = self.state.memory_store.lock().await;
            store.cached_embeddings(&cfg.embedding_model, blocks)
        };
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_secs(self.state.dedup.embed_timeout_secs.max(1));
        let client = OllamaEmbeddingClient::new(&cfg.embedding_base_url, &cfg.embedding_model)
            .with_api_key(resolve_api_key(&cfg.embedding_base_url));
        let mut requests: Vec<(Option<usize>, String)> =
            vec![(None, format!("{}{}", cfg.embedding_query_prefix, query))];
        for (i, b) in blocks.iter().enumerate() {
            if !cached.contains_key(&b.label) {
                requests.push((Some(i), b.content.clone()));
            }
        }
        let mut query_vec: Option<Vec<f32>> = None;
        let mut fresh: Vec<(String, String, Vec<f32>)> = Vec::new();
        let mut missing_vecs: HashMap<String, Vec<f32>> = HashMap::new();
        let mut failed = false;
        for chunk in requests.chunks(crate::types::SEMANTIC_BATCH_SIZE) {
            let texts: Vec<String> = chunk.iter().map(|(_, t)| t.clone()).collect();
            let embs = match tokio::time::timeout_at(deadline, client.embed(texts)).await {
                Ok(Ok(e)) if e.len() == chunk.len() => e,
                _ => {
                    failed = true;
                    break;
                }
            };
            for ((owner, _), v) in chunk.iter().zip(embs) {
                if v.is_empty() {
                    continue;
                }
                match owner {
                    None => query_vec = Some(v),
                    Some(i) => {
                        let b = &blocks[*i];
                        fresh.push((b.label.clone(), b.content.clone(), v.clone()));
                        missing_vecs.insert(b.label.clone(), v);
                    }
                }
            }
        }
        if failed {
            if let Ok(mut until) = self.state.embed_backoff_until.lock() {
                *until = Some(
                    std::time::Instant::now()
                        + std::time::Duration::from_secs(self.state.dedup.embed_backoff_secs),
                );
            }
        }
        if !fresh.is_empty() {
            let store = self.state.memory_store.lock().await;
            let _ = store.cache_embeddings(&cfg.embedding_model, &fresh);
        }
        let query_vec = query_vec?;
        let mut scores = HashMap::new();
        for b in blocks {
            if let Some(v) = cached.get(&b.label).or_else(|| missing_vecs.get(&b.label)) {
                scores.insert(
                    b.label.clone(),
                    crate::vector_store::cosine_similarity(&query_vec, v),
                );
            }
        }
        (scores.len() == blocks.len()).then_some(scores)
    }

    /// Ranked memory blocks with computed query score.
    pub(crate) async fn collect_memory_ranked(
        &self,
        query: &str,
        limit: usize,
        mode: SearchMode,
        params: &MemorySearchParams<'_>,
    ) -> Result<Vec<(MemoryBlock, f64)>, String> {
        let blocks = {
            let store = self.state.memory_store.lock().await;
            let filters = ListFilters {
                scope: Some("all".to_string()),
                project: params.project.map(|p| p.to_string()),
                include_global: params.project.is_some(),
                include_event_logs: false,
                ..Default::default()
            };
            store
                .list_blocks(&filters)
                .map_err(|e| format!("memory list failed: {e}"))?
        };

        let mut ranked: Vec<(MemoryBlock, f64)> = if query.is_empty() {
            blocks.into_iter().map(|b| (b, 0.0)).collect()
        } else {
            let texts: Vec<String> = blocks
                .iter()
                .map(|b| format!("{} {} {}", b.label, b.description, b.content))
                .collect();
            let mut semantic: Vec<(usize, f64)> = Vec::new();
            if matches!(mode, SearchMode::Semantic | SearchMode::Hybrid) {
                if let Some(scores) = self.memory_vector_scores(query, &blocks).await {
                    semantic = blocks
                        .iter()
                        .enumerate()
                        .filter_map(|(i, b)| scores.get(&b.label).map(|s| (i, *s)))
                        .collect();
                }
            }
            let order = rank_texts_with_semantic(&texts, query, mode, &semantic, usize::MAX);
            order
                .into_iter()
                .filter_map(|(idx, score)| blocks.get(idx).cloned().map(|b| (b, score)))
                .collect()
        };

        if let Some(tags) = params.tags {
            ranked.retain(|(b, _)| tags.iter().all(|t| b.tags.contains(t)));
        }
        if let Some(min_imp) = params.min_importance {
            ranked.retain(|(b, _)| b.importance >= min_imp);
        }
        if let Some(max_days) = params.max_age_days {
            let now = chrono::Utc::now();
            ranked.retain(|(b, _)| {
                let ts = b.last_accessed.as_deref().or(b.created_at.as_deref());
                match ts {
                    Some(ts_str) => match chrono::DateTime::parse_from_rfc3339(ts_str) {
                        Ok(dt) => {
                            let age_days =
                                (now - dt.with_timezone(&chrono::Utc)).num_seconds().max(0) as f64
                                    / 86400.0;
                            age_days <= max_days as f64
                        }
                        Err(_) => true,
                    },
                    None => true,
                }
            });
        }
        if params.decay_aware {
            let mut blocks: Vec<MemoryBlock> = ranked.into_iter().map(|(b, _)| b).collect();
            apply_decay_scoring(&mut blocks);
            ranked = blocks
                .into_iter()
                .map(|b| {
                    let s = b.decay_score;
                    (b, s)
                })
                .collect();
        }
        ranked.truncate(limit);
        Ok(ranked)
    }

    pub(crate) async fn collect_memory_hits(
        &self,
        query: &str,
        limit: usize,
        mode: SearchMode,
        params: &MemorySearchParams<'_>,
    ) -> Result<Vec<SearchHit>, String> {
        let ranked = self
            .collect_memory_ranked(query, limit, mode, params)
            .await?;
        let store = self.state.memory_store.lock().await;
        for (block, _) in &ranked {
            let _ = store.increment_frequency(&block.label);
        }
        Ok(ranked
            .into_iter()
            .map(|(b, score)| memory_block_to_hit(&b, score))
            .collect())
    }

    /// Search memory blocks with filtering and BM25/FTS/hybrid ranking.
    pub(crate) async fn search_memory(
        &self,
        query: &str,
        limit: usize,
        mode: SearchMode,
        params: MemorySearchParams<'_>,
    ) -> String {
        let ranked = match self
            .collect_memory_ranked(query, limit, mode, &params)
            .await
        {
            Ok(r) => r,
            Err(e) => return status("❌", "Error", &e),
        };
        if ranked.is_empty() {
            return status(
                "ℹ️",
                "No results",
                &format!("no memory blocks matching '{query}'"),
            );
        }
        {
            let store = self.state.memory_store.lock().await;
            for (block, _) in &ranked {
                let _ = store.increment_frequency(&block.label);
            }
        }
        let blocks: Vec<MemoryBlock> = ranked.into_iter().map(|(b, _)| b).collect();
        format_matched_blocks(&blocks, params.decay_aware)
    }
}

pub(crate) fn memory_block_to_hit(block: &MemoryBlock, score: f64) -> SearchHit {
    SearchHit {
        id: block.label.clone(),
        uri: Some(format!("memory://{}", block.label)),
        path: None,
        title: Some(block.label.clone()),
        snippet: preview(&block.content, SNIPPET_MAX_LEN),
        score,
        metadata: serde_json::json!({
            "source": "memory",
            "label": block.label,
            "description": block.description,
            "tags": block.tags,
            "scope": block.scope,
            "project": block.project,
            "importance": block.importance,
            "durability": block.durability,
            "memory_type": block.memory_type,
            "prediction": block.prediction,
            "verify_by": block.verify_by,
            "outcome": block.outcome,
            "updated_at": block.updated_at.clone().or_else(|| block.last_accessed.clone()).or_else(|| block.created_at.clone()),
        }),
    }
}

fn doc_title(doc: &Document) -> String {
    doc.path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| doc.id.clone())
}

fn hybrid_result_to_hit(
    r: HybridResult,
    query: &str,
    docs: &HashMap<String, Document>,
) -> Option<SearchHit> {
    let doc = docs.get(&r.id)?;
    let snippet = r
        .snippet
        .unwrap_or_else(|| extract_query_snippet(&doc.content, query));
    let mut metadata = serde_json::json!({
        "source": "document",
        "mode": "hybrid",
        "signals": {
            "bm25": r.bm25_score,
            "fts5": r.fts5_score,
            "semantic": r.semantic_score,
            "rerank": r.rerank_score,
        },
    });
    if !r.matched_queries.is_empty() {
        metadata["variants"] = serde_json::json!(r.matched_queries);
    }
    Some(SearchHit {
        id: r.id,
        uri: None,
        path: Some(doc.path.clone()),
        title: Some(doc_title(doc)),
        snippet,
        score: r.score,
        metadata,
    })
}

/// Compute decay_score for each block and sort by decay_score descending.
pub(crate) fn apply_decay_scoring(blocks: &mut [MemoryBlock]) {
    let now = chrono::Utc::now();
    for b in blocks.iter_mut() {
        let recency_ref = b.last_accessed.as_deref().or(b.created_at.as_deref());
        let age_days = match recency_ref {
            Some(ts) => match chrono::DateTime::parse_from_rfc3339(ts) {
                Ok(dt) => {
                    (now - dt.with_timezone(&chrono::Utc)).num_seconds().max(0) as f64 / 86400.0
                }
                Err(_) => 0.0,
            },
            None => 0.0,
        };
        b.decay_score = b.importance * (-0.03 * age_days).exp();
    }
    blocks.sort_by(|a, b| {
        b.decay_score
            .partial_cmp(&a.decay_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

// ---------------------------------------------------------------------------
// Document search helpers
// ---------------------------------------------------------------------------

/// Check if a document path should be excluded.
fn is_path_excluded(path: &str, custom_excludes: Option<&[String]>) -> bool {
    for pattern in SEARCH_EXCLUDED_PATH_PATTERNS {
        if path.contains(pattern) {
            return true;
        }
    }
    if let Some(excludes) = custom_excludes {
        for pattern in excludes {
            if path.contains(pattern.as_str()) {
                return true;
            }
        }
    }
    false
}

/// Build a BM25 index on-the-fly from a documents HashMap.
fn build_bm25_from_docs(
    docs: &HashMap<String, Document>,
    path_excludes: Option<&[String]>,
) -> BM25Search {
    let mut bm25 = BM25Search::new();
    for (id, doc) in docs.iter() {
        if is_path_excluded(&doc.path, path_excludes) {
            continue;
        }
        let tokens = tokenize(&doc.content);
        bm25.add_document(id, &tokens);
    }
    bm25
}

/// Extract a snippet around the first query term match.
pub(crate) fn extract_query_snippet(content: &str, query: &str) -> String {
    let content_lower = content.to_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();

    for term in &terms {
        let term_lower = term.to_lowercase();
        if let Some(idx) = content_lower.find(&term_lower) {
            let start = idx.saturating_sub(SNIPPET_MAX_LEN / 3);
            let end = (start + SNIPPET_MAX_LEN).min(content.len());
            let start = content.floor_char_boundary(start);
            let end = content.floor_char_boundary(end);
            let prefix = if start > 0 { "..." } else { "" };
            let suffix = if end < content.len() { "..." } else { "" };
            return format!("{prefix}{}{suffix}", &content[start..end]);
        }
    }

    let end = content.len().min(SNIPPET_MAX_LEN);
    let end = content.floor_char_boundary(end);
    let suffix = if end < content.len() { "..." } else { "" };
    format!("{}{suffix}", &content[..end])
}

/// Format structured hits into markdown output.
fn format_document_results(results: &[SearchHit]) -> String {
    let mut output = String::with_capacity(results.len() * 150);
    for (i, r) in results.iter().enumerate() {
        use std::fmt::Write;
        let _ = writeln!(output, "### {}. {} (score: {:.4})", i + 1, r.id, r.score);
        if let Some(path) = r.path.as_deref().filter(|p| !p.is_empty()) {
            let _ = writeln!(output, "**Path**: {path}");
        }
        if let Some(signals) = r.metadata.get("signals").and_then(|s| s.as_object()) {
            let parts: Vec<String> = signals.iter().map(|(k, v)| format!("{k}={}", v)).collect();
            let _ = writeln!(output, "**Signals**: {}", parts.join(" "));
        }
        if let Some(context) = r.metadata.get("context").and_then(|c| c.as_str()) {
            let _ = writeln!(output, "**Context**: {context}");
        }
        if let Some(variants) = r.metadata.get("variants").and_then(|v| v.as_array()) {
            let labels: Vec<String> = variants
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if !labels.is_empty() {
                let _ = writeln!(output, "**Variants**: {}", labels.join(", "));
            }
        }
        let _ = writeln!(output, "> {}", r.snippet.replace('\n', "\n> "));
        output.push('\n');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::memory_blocks::MemoryBlockStore;
    use crate::server::state::AppState;
    use crate::server::{McpServer, SearchParams};
    use std::sync::Arc;

    fn test_server() -> (tempfile::TempDir, McpServer) {
        let dir = tempfile::TempDir::new().unwrap();
        let config = Config {
            search_root: dir.path().to_path_buf(),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
            vfs_root: dir.path().join("vfs"),
            embedding_model: "embeddinggemma-300m-bf16".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "r".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "e".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        };
        let conn = crate::server::open_doc_db(&config.db_path, &config.embedding_model).unwrap();
        let state = AppState::new(config, MemoryBlockStore::in_memory().unwrap()).with_doc_db(conn);
        (dir, McpServer::new(Arc::new(state)))
    }

    fn make_doc(id: &str, content: &str, path: &str) -> Document {
        Document {
            id: id.to_string(),
            content: content.to_string(),
            path: path.to_string(),
            modified_at: 0,
            indexed_at: 0,
            freshness_bucket: String::new(),
            retention_signal: String::new(),
            parent_id: None,
            content_type: String::new(),
        }
    }

    async fn seed_docs(server: &McpServer) {
        let docs = vec![
            make_doc("d1", "rust hybrid search implementation", "/docs/a.md"),
            make_doc("d2", "cooking recipe for pasta", "/docs/b.md"),
        ];
        let mut map = server.state.documents.lock().await;
        let mut bm25 = server.state.bm25_index.lock().await;
        for d in &docs {
            let tokens = tokenize(&d.content);
            bm25.add_document(&d.id, &tokens);
            map.insert(d.id.clone(), d.clone());
        }
        drop(bm25);
        drop(map);
        if let Some(db) = &server.state.doc_db {
            let conn = db.lock().await;
            let fts = FTS5Search::new("").unwrap();
            fts.upsert(
                &conn,
                "d1",
                "rust hybrid search implementation",
                "/docs/a.md",
                0,
                "prose",
            )
            .unwrap();
        }
        server
            .state
            .indexing_complete
            .store(true, Ordering::Relaxed);
        server.state.bm25_ready.store(true, Ordering::Relaxed);
    }

    fn search_params(mode: &str) -> SearchParams {
        SearchParams {
            query: Some("hybrid search".to_string()),
            collection: Some("documents".to_string()),
            mode: Some(mode.to_string()),
            limit: Some(5),
            doc_id: None,
            tags: None,
            min_importance: None,
            max_age_days: None,
            decay_aware: None,
            path_excludes: None,
            project: None,
            expand: None,
        }
    }

    #[tokio::test]
    async fn document_search_bm25_mode() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("bm25")).await;
        assert!(out.contains("d1"), "got: {out}");
        assert!(!out.contains("d2"), "got: {out}");
    }

    #[tokio::test]
    async fn document_search_hybrid_degrades_to_bm25_without_embedding() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("hybrid")).await;
        assert!(out.contains("d1"), "got: {out}");
        assert!(out.contains("Signals"), "got: {out}");
    }

    #[tokio::test]
    async fn document_search_semantic_falls_back_when_unreachable() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("semantic")).await;
        assert!(out.contains("d1"), "got: {out}");
    }

    #[tokio::test]
    async fn search_results_include_context_metadata() {
        let (dir, server) = test_server();
        seed_docs(&server).await;
        let tree = crate::context_tree::ContextTree::new(dir.path().join("vfs/.meta/context.json"));
        tree.add("/docs", "project documentation").unwrap();
        let out = server.handle_search(search_params("bm25")).await;
        assert!(
            out.contains("**Context**: project documentation"),
            "got: {out}"
        );
    }

    #[tokio::test]
    async fn expanded_mode_degrades_to_normal_search() {
        let (_dir, server) = test_server();
        seed_docs(&server).await;
        let out = server.handle_search(search_params("expanded")).await;
        assert!(out.contains("d1"), "got: {out}");
    }

    #[tokio::test]
    async fn invalid_mode_reports_error() {
        let (_dir, server) = test_server();
        let out = server.handle_search(search_params("bogus")).await;
        assert!(out.contains("invalid mode"), "got: {out}");
    }
}
