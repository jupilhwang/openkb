//! MCP server module for openkb.
//!
//! Provides a JSON-RPC server (stdio and HTTP) exposing search, memory, system,
//! workspace, and agent-facing (`openkb_*`) tools.
//! Uses the `rmcp` crate for MCP protocol handling.
//!
//! Architecture:
//! - `AppState` holds all shared mutable state behind `tokio::sync::Mutex`
//! - `McpServer` wraps `Arc<AppState>` and implements `ServerHandler` via rmcp macros
//! - Tool handlers delegate to the underlying stores/engines

use std::sync::Arc;

use rmcp::model::{ServerCapabilities, ServerInfo};
use rmcp::service::ServiceExt;
use rmcp::{tool, ServerHandler};

use crate::error::OpenkbError;

// Sub-modules
mod format;
mod handlers;
pub mod http;
mod init;
mod params;
mod state;

// Re-exports for public API
pub use format::{
    format_matched_blocks, format_memory_block, format_memory_block_with_decay, format_related_to,
    preview, status,
};
pub use handlers::workspace::run_workspace as execute_workspace;
pub use init::{
    background_backfill, boot_index, boot_index_readonly, delete_docs_from_db,
    fts_backfill_blocking, index_embeddings, init_app_state, load_docs_from_db, migrate_cache_dir,
    open_doc_db, seed_default_blocks, sync_vfs_bundle, sync_vfs_index, try_acquire_backfill_leader,
};
pub use params::{
    AgentAddParams, AgentGetParams, AgentListParams, AgentQueryParams, AgentSearchParams,
    CtxExecuteParams, CtxFetchParams, MemoryParams, SearchParams, SystemParams, WorkspaceParams,
};
pub use state::AppState;

// ---------------------------------------------------------------------------
// McpServer — rmcp tool handler
// ---------------------------------------------------------------------------

/// MCP server that exposes search, memory, and system tools.
#[derive(Clone)]
pub struct McpServer {
    pub(crate) state: Arc<AppState>,
}

impl McpServer {
    /// Create a new MCP server with the given shared state.
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }

    /// Run the server on stdio transport.
    ///
    /// This blocks until the client disconnects.
    pub async fn run_stdio(self) -> std::result::Result<(), OpenkbError> {
        let transport = rmcp::transport::io::stdio();
        let server = self.serve(transport).await.map_err(|e: std::io::Error| {
            OpenkbError::Io(std::io::Error::other(format!("MCP server error: {e}")))
        })?;
        server.waiting().await.map_err(|e| {
            OpenkbError::Io(std::io::Error::other(format!("MCP server error: {e}")))
        })?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tool implementations via rmcp macros
// ---------------------------------------------------------------------------

#[tool(tool_box)]
impl McpServer {
    #[tool(
        name = "search",
        description = "Unified search across documents and memory collections.\n\n- Set doc_id to retrieve a specific document by ID.\n- collection: 'documents' (default), 'memory', or 'all'\n- mode: 'hybrid' (default), 'bm25', or 'semantic' (only for documents collection)"
    )]
    async fn search(&self, #[tool(aggr)] params: SearchParams) -> String {
        self.handle_search(params).await
    }

    #[tool(
        name = "memory",
        description = "Unified memory block operations: get, set, delete, list, search, update, replace, consolidate, stats, related, unarchive, recall, handoff, distill, promote, auto-promote, supersede (label=old, related_to=[{label:new}]), review (list possible duplicates), dismiss (label + related_to=[{label:other}]: not duplicates).\n\nNote: 'log' action has been removed — use 'set' with tags=['event-log'] instead.\n\nFor recall action: optionally pass k (top-K events, 1-100) and since (RFC3339 timestamp) to include event store data."
    )]
    async fn memory(&self, #[tool(aggr)] params: MemoryParams) -> String {
        self.handle_memory(params).await
    }

    #[tool(
        name = "system",
        description = "System operations: index a directory, run project onboarding, check onboarding status, trigger maintenance, show status, compress JSON, run doctor health probe, or get aggregate stats."
    )]
    async fn system(&self, #[tool(aggr)] params: SystemParams) -> String {
        self.handle_system(params).await
    }

    #[tool(
        name = "ctx_execute",
        description = "Execute sandboxed code (think-in-code pattern). Runs a script in bash or python with a timeout, captures stdout/stderr/exit-code. Large outputs are stored as handles resolvable via ctx_fetch."
    )]
    async fn ctx_execute(&self, #[tool(aggr)] params: CtxExecuteParams) -> String {
        self.handle_ctx_execute(params).await
    }

    #[tool(
        name = "ctx_fetch",
        description = "Fetch an execution artifact handle produced by ctx_execute. Resolves a sha256:<hex> handle and returns the stored payload inline."
    )]
    async fn ctx_fetch(&self, #[tool(aggr)] params: CtxFetchParams) -> String {
        self.handle_ctx_fetch(params).await
    }

    #[tool(
        name = "workspace",
        description = "Virtual workspace operations: VFS (list, tree, read, write, glob, grep, find), resources (ingest, resources, watches, cancel_watch, refresh), skills (skills, skill, skill_search), peers (peers, peer_get, peer_set, peer_delete, peer_classify), and context metadata (context_add, context_list, context_remove)."
    )]
    async fn workspace(&self, #[tool(aggr)] params: WorkspaceParams) -> String {
        self.handle_workspace(params).await
    }

    #[tool(
        name = "openkb_search",
        description = "Search documents and memory blocks and return structured JSON results[] with id/uri/path/title/snippet/score/metadata. Use when answering questions about past decisions, docs, code, or stored memory. Do not use for fetching full content of a known URI/label (use openkb_get). Example: {\"query\":\"error handling pattern\",\"collection\":\"all\",\"top_k\":5,\"mode\":\"hybrid\"}."
    )]
    async fn openkb_search(&self, #[tool(aggr)] params: AgentSearchParams) -> String {
        self.handle_agent_search(params).await
    }

    #[tool(
        name = "openkb_query",
        description = "High-quality one-shot search: lex/vec/hyde query expansion + RRF + reranker (graceful fallback). Use when precision matters and latency is acceptable; do not use for simple exact keyword lookups (use openkb_search with mode bm25) or when expansion endpoints are unavailable. Example: {\"query\":\"how to deploy the service\",\"expand\":true,\"query_weight\":2.0,\"top_k\":5}."
    )]
    async fn openkb_query(&self, #[tool(aggr)] params: AgentQueryParams) -> String {
        self.handle_agent_query(params).await
    }

    #[tool(
        name = "openkb_get",
        description = "Fetch full content by document id, file path (including ~/path), file:// URI, or memory label; supports lines A:B and chunk N with neighboring chunk context and resource metadata. Use after search/openkb_query narrowed down candidates. Do not use to discover unknown items (use openkb_search or openkb_list). Example: {\"target\":\"~/Documents/guide.md\",\"lines\":\"10:40\"}."
    )]
    async fn openkb_get(&self, #[tool(aggr)] params: AgentGetParams) -> String {
        self.handle_agent_get(params).await
    }

    #[tool(
        name = "openkb_add",
        description = "Ingest a local file/directory, URL, crawled site (robots/sitemap/conditional fetch), feed/sitemap, or read-only sqlite:///postgres:// database into VFS and search index. Use when adding new knowledge sources. Do not use for reading existing content (use openkb_get) or deleting data. Example: {\"source\":\"https://example.com\",\"site\":true,\"depth\":2,\"max_pages\":20}."
    )]
    async fn openkb_add(&self, #[tool(aggr)] params: AgentAddParams) -> String {
        self.handle_agent_add(params).await
    }

    #[tool(
        name = "openkb_list",
        description = "List resources, indexed documents, or memory blocks as structured JSON. Use to discover what is available before searching/getting. Do not use when you already have a query (use openkb_search). Example: {\"kind\":\"resources\",\"limit\":20}."
    )]
    async fn openkb_list(&self, #[tool(aggr)] params: AgentListParams) -> String {
        self.handle_agent_list(params).await
    }

    #[tool(
        name = "openkb_memory",
        description = "Single entrypoint for memory actions: remember/set, get, list, search, recall, distill, handoff, update, replace, delete, consolidate, stats, promote, related, supersede, review, dismiss. Recall triggers: session_start, before_task, before_delegate, on_failure. A 'Merged' write reply means no new block was created. Use at session start (recall), when a durable decision/error pattern/preference is learned (remember/distill with tags), or at session end (handoff). Do not use for document search (use openkb_search). Example: {\"action\":\"remember\",\"label\":\"ErrorPattern_x\",\"content\":\"...\",\"tags\":[\"error-pattern\"]}."
    )]
    async fn openkb_memory(&self, #[tool(aggr)] params: MemoryParams) -> String {
        self.handle_agent_memory(params).await
    }
}

#[tool(tool_box)]
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            instructions: Some(
                "Local knowledge and memory engine. For questions about documents, past decisions, preferences, or error patterns: call openkb_search or openkb_query first, then openkb_get to read full context before answering and cite sources. At session start call openkb_memory action=recall; when learning durable facts call openkb_memory action=remember/distill/handoff. Legacy tools search/memory/system/workspace remain compatible."
                    .into(),
            ),
            capabilities: ServerCapabilities::builder().enable_tools().build(),
            ..Default::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::config::Config;
    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};
    use crate::types::Document;

    fn test_config(dir: &Path) -> Config {
        Config {
            search_root: dir.to_path_buf(),
            db_path: dir.join("index.sqlite"),
            cache_dir: dir.to_path_buf(),
            vfs_root: dir.join("vfs"),
            embedding_model: "test-model".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "test-rerank".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "test-expand".to_string(),
            query_expansion_enabled: false,
            use_reranker: true,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        }
    }

    /// Minimal OpenAI-compatible embeddings endpoint. Texts containing "cat" or
    /// "kitten" get [1,0], "EMPTY" gets no vector, everything else gets [0,1].
    fn fake_embedding_server() -> String {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let Ok(clone) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(clone);
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
                let req: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                let data: Vec<serde_json::Value> = req["input"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .enumerate()
                            .map(|(i, t)| {
                                let t = t.as_str().unwrap_or("");
                                let emb: Vec<f32> = if t.contains("EMPTY") {
                                    vec![]
                                } else if t.contains("cat") || t.contains("kitten") {
                                    vec![1.0, 0.0]
                                } else {
                                    vec![0.0, 1.0]
                                };
                                serde_json::json!({"index": i, "embedding": emb})
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let out = serde_json::json!({ "data": data }).to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    out.len(),
                    out
                );
            }
        });
        format!("http://{addr}/v1")
    }

    fn make_server_with_embeddings(dir: &Path, base_url: &str) -> McpServer {
        let mut config = test_config(dir);
        config.embedding_base_url = base_url.to_string();
        let store = MemoryBlockStore::in_memory().expect("in-memory store");
        let mut state = AppState::new(config, store);
        state.dedup = crate::memory_blocks::DedupConfig::defaults();
        McpServer::new(Arc::new(state))
    }

    fn make_server(dir: &Path) -> McpServer {
        let config = test_config(dir);
        let store = MemoryBlockStore::in_memory().expect("in-memory store");
        let mut state = AppState::new(config, store);
        // Do not read the machine's ~/.config/openkb/config.toml in tests.
        state.dedup = crate::memory_blocks::DedupConfig::defaults();
        McpServer::new(Arc::new(state))
    }

    // -- Write-time dedup --

    async fn mem(server: &McpServer, v: serde_json::Value) -> String {
        server
            .handle_memory(serde_json::from_value(v).expect("params"))
            .await
    }

    #[tokio::test]
    async fn memory_set_merges_review_and_supersede() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());
        let text = "The deploy script needs AWS_PROFILE set before running.";

        let r = mem(
            &server,
            serde_json::json!({"action":"set","label":"deploy-notes","content":text}),
        )
        .await;
        assert!(r.contains("Saved"), "{r}");

        // Same content under an alias label: folded into the existing block.
        let r = mem(
            &server,
            serde_json::json!({"action":"set","label":"Deploy_Notes","content":text}),
        )
        .await;
        assert!(r.contains("Merged"), "{r}");
        let r = mem(
            &server,
            serde_json::json!({"action":"get","label":"Deploy_Notes"}),
        )
        .await;
        assert!(r.contains("not found"), "{r}");

        // Unrelated content: plain save, review queue stays empty.
        let r = mem(&server, serde_json::json!({"action":"set","label":"other","content":"completely different words about cats"})).await;
        assert!(
            r.contains("Saved") && !r.contains("possible duplicate"),
            "{r}"
        );
        let r = mem(&server, serde_json::json!({"action":"review"})).await;
        assert!(r.contains("empty"), "{r}");

        let r = mem(&server, serde_json::json!({"action":"supersede","label":"other","related_to":[{"label":"deploy-notes"}]})).await;
        assert!(r.contains("Superseded"), "{r}");
        let r = mem(
            &server,
            serde_json::json!({"action":"supersede","label":"other"}),
        )
        .await;
        assert!(r.contains("Error"), "{r}");
    }

    #[tokio::test]
    async fn concurrent_near_identical_sets_do_not_both_create() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());
        let text = "The deploy script needs AWS_PROFILE set before running.";
        // With a candidate present, each write awaits the embedding call, which is
        // where two unserialized writes would interleave and both come out "new".
        let seed = mem(
            &server,
            serde_json::json!({"action":"set","label":"seed_block","content":"cats"}),
        )
        .await;
        assert!(seed.contains("Saved"), "{seed}");
        let (a, b) = tokio::join!(
            mem(
                &server,
                serde_json::json!({"action":"set","label":"note_one","content":text})
            ),
            mem(
                &server,
                serde_json::json!({"action":"set","label":"note_two","content":text})
            ),
        );
        let merged = [&a, &b].iter().filter(|r| r.contains("Merged")).count();
        assert_eq!(merged, 1, "a={a} b={b}");
        let mut stored = 0;
        for label in ["note_one", "note_two"] {
            let r = mem(&server, serde_json::json!({"action":"get","label":label})).await;
            if !r.contains("not found") {
                stored += 1;
            }
        }
        assert_eq!(stored, 1);
    }

    #[tokio::test]
    async fn distill_dedups_get_shows_superseded_and_recall_shows_trace_outcome() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());
        let text = "Root cause was a stale lockfile; delete it before retrying the build.";

        let r = mem(
            &server,
            serde_json::json!({"action":"distill","label":"Analysis_lockfile_a","content":text}),
        )
        .await;
        assert!(r.contains("Distilled"), "{r}");
        let r = mem(
            &server,
            serde_json::json!({"action":"distill","label":"Analysis_lockfile_b","content":text}),
        )
        .await;
        assert!(r.contains("Merged"), "{r}");

        mem(
            &server,
            serde_json::json!({"action":"set","label":"old_decision","content":"use plan A"}),
        )
        .await;
        mem(&server, serde_json::json!({"action":"set","label":"new_decision","content":"switch to plan B entirely"})).await;
        mem(&server, serde_json::json!({"action":"supersede","label":"old_decision","related_to":[{"label":"new_decision"}]})).await;
        let r = mem(
            &server,
            serde_json::json!({"action":"get","label":"old_decision"}),
        )
        .await;
        assert!(
            r.contains("Superseded by") && r.contains("new_decision"),
            "{r}"
        );

        let trace = r#"{"task_signature":"fix build","strategy":"retry blindly","success":false}"#;
        let r = mem(&server, serde_json::json!({"action":"set","label":"Trace_1_build","content":trace,"memory_type":"reasoning-trace"})).await;
        assert!(r.contains("Saved"), "{r}");
        let r = mem(
            &server,
            serde_json::json!({"action":"recall","trigger":"before_task"}),
        )
        .await;
        assert!(r.contains("[FAILED] fix build"), "{r}");

        // review → dismiss
        mem(
            &server,
            serde_json::json!({"action":"set","label":"Claude-Code","content":"uses hooks"}),
        )
        .await;
        let r = mem(&server, serde_json::json!({"action":"set","label":"claude_code","content":"entirely unrelated words about gardening"})).await;
        assert!(r.contains("possible duplicate"), "{r}");
        let r = mem(&server, serde_json::json!({"action":"dismiss","label":"claude_code","related_to":[{"label":"Claude-Code"}]})).await;
        assert!(r.contains("Dismissed"), "{r}");
        let r = mem(&server, serde_json::json!({"action":"review"})).await;
        assert!(r.contains("empty"), "{r}");
    }

    #[tokio::test]
    async fn distill_reports_possible_duplicate() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());
        mem(
            &server,
            serde_json::json!({"action":"distill","label":"Analysis-Hooks","content":"uses hooks"}),
        )
        .await;
        let r = mem(&server, serde_json::json!({"action":"distill","label":"analysis_hooks","content":"entirely unrelated words about gardening"})).await;
        assert!(
            r.contains("Distilled") && r.contains("possible duplicate"),
            "{r}"
        );
    }

    #[tokio::test]
    async fn writes_without_candidates_do_not_wait_for_the_dedup_lock() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());
        let guard = server.state.dedup_lock.lock().await; // another write is "embedding"

        // Empty store: nothing to compare, so no queueing.
        let quick = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            mem(
                &server,
                serde_json::json!({"action":"set","label":"first_note","content":"alpha"}),
            ),
        )
        .await
        .expect("a write with no candidates must not wait for the dedup lock");
        assert!(quick.contains("Saved"), "{quick}");

        // With a candidate present the write must wait its turn.
        let blocked = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            mem(
                &server,
                serde_json::json!({"action":"set","label":"second_note","content":"beta"}),
            ),
        )
        .await;
        assert!(
            blocked.is_err(),
            "a write with candidates should queue behind the lock"
        );
        drop(guard);
        let done = mem(
            &server,
            serde_json::json!({"action":"set","label":"second_note","content":"beta"}),
        )
        .await;
        assert!(done.contains("Saved"), "{done}");
    }

    #[tokio::test]
    async fn embedding_failure_starts_a_backoff() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut config = test_config(dir.path());
        config.embedding_base_url = "http://127.0.0.1:1/v1".to_string(); // nothing listens
        let store = MemoryBlockStore::in_memory().unwrap();
        let mut state = AppState::new(config, store);
        state.dedup = crate::memory_blocks::DedupConfig::defaults();
        let server = McpServer::new(Arc::new(state));

        mem(
            &server,
            serde_json::json!({"action":"set","label":"seed_one","content":"cats"}),
        )
        .await;
        let until = server
            .state
            .embed_backoff_until
            .lock()
            .unwrap()
            .expect("backoff set");
        assert!(until > std::time::Instant::now());
        mem(
            &server,
            serde_json::json!({"action":"set","label":"seed_two","content":"dogs"}),
        )
        .await;
        let until2 = server
            .state
            .embed_backoff_until
            .lock()
            .unwrap()
            .expect("backoff kept");
        assert!(until2 > std::time::Instant::now());
    }

    #[tokio::test]
    async fn cosine_path_merges_by_meaning_not_wording() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server_with_embeddings(dir.path(), &fake_embedding_server());
        mem(&server, serde_json::json!({"action":"set","label":"pets","content":"cat facts for the household"})).await;
        // Different words, same vector: characters alone would not reach 0.95.
        let r = mem(&server, serde_json::json!({"action":"set","label":"pet_notes","content":"kitten information, nothing alike"})).await;
        assert!(r.contains("Merged"), "{r}");
    }

    #[tokio::test]
    async fn new_block_vector_is_cached_once_written() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server_with_embeddings(dir.path(), &fake_embedding_server());
        mem(
            &server,
            serde_json::json!({"action":"set","label":"cat_seed","content":"cat notes"}),
        )
        .await;
        let r = mem(
            &server,
            serde_json::json!({"action":"set","label":"dog_notes","content":"dog notes"}),
        )
        .await;
        assert!(r.contains("Saved"), "{r}");
        let store = server.state.memory_store.lock().await;
        let model = server.state.config.embedding_model.clone();
        let saved = store.get_block("dog_notes").unwrap().unwrap();
        assert!(store
            .cached_embeddings(&model, std::slice::from_ref(&saved))
            .contains_key("dog_notes"));
    }

    /// Live check against a real embedding server. Skipped unless
    /// `OPENKB_LIVE_EMBED` names an OpenAI-compatible base URL, e.g.
    /// `OPENKB_LIVE_EMBED=http://127.0.0.1:8000/v1 cargo test live_ -- --ignored`.
    /// The API key comes from the usual resolution (env, or omlx settings for local URLs).
    #[tokio::test]
    #[ignore]
    async fn live_embedding_server_thresholds() {
        let Ok(url) = std::env::var("OPENKB_LIVE_EMBED") else {
            return;
        };
        let dir = tempfile::TempDir::new().unwrap();
        let mut config = test_config(dir.path());
        config.embedding_base_url = url.clone();
        config.embedding_model = std::env::var("OPENKB_LIVE_MODEL")
            .unwrap_or_else(|_| "embeddinggemma-300m-bf16".to_string());
        let store = MemoryBlockStore::in_memory().expect("in-memory store");
        let mut state = AppState::new(config, store);
        state.dedup = crate::memory_blocks::DedupConfig::defaults();
        let server = McpServer::new(Arc::new(state));

        let base = "배포 스크립트 실행 전에 AWS_PROFILE을 설정해야 한다";
        let r = mem(
            &server,
            serde_json::json!({"action":"set","label":"deploy_env","content":base}),
        )
        .await;
        assert!(r.contains("Saved"), "{r}");
        assert!(
            server.state.embed_backoff_until.lock().unwrap().is_none(),
            "server unreachable: backoff set"
        );

        // Near-identical wording: cosine ~0.98, above merge (0.95).
        let r = mem(&server, serde_json::json!({"action":"set","label":"deploy_env_copy","content":"배포 스크립트 실행 전에 AWS_PROFILE을 설정해야 합니다"})).await;
        assert!(r.contains("Merged"), "near-duplicate should merge: {r}");

        // English paraphrase: cosine ~0.86, between review (0.75) and merge (0.95).
        let r = mem(&server, serde_json::json!({"action":"set","label":"deploy_env_en","content":"Set AWS_PROFILE before running the deploy script"})).await;
        assert!(
            r.contains("possible duplicate"),
            "paraphrase should be queued for review: {r}"
        );

        // Unrelated: cosine ~0.1, plain save.
        let r = mem(&server, serde_json::json!({"action":"set","label":"lunch_note","content":"오늘 점심은 김치찌개를 먹었다"})).await;
        assert!(
            r.contains("Saved") && !r.contains("possible duplicate"),
            "{r}"
        );
    }

    // -- AppState creation --

    #[test]
    fn app_state_creation_with_temp_dir() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = test_config(dir.path());
        let store = MemoryBlockStore::in_memory().unwrap();
        let state = AppState::new(config, store);
        assert!(!state.project_name.is_empty());
        assert!(!state.indexing_complete.load(Ordering::Relaxed));
        assert!(!state.bm25_ready.load(Ordering::Relaxed));
    }

    // -- Memory tool: set, get, delete --

    #[tokio::test]
    async fn memory_set_and_get() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // Set
        let result = server
            .handle_memory(MemoryParams {
                action: "set".to_string(),
                label: Some("test_block".to_string()),
                content: Some("hello world".to_string()),
                scope: None,
                project: None,
                description: Some("test desc".to_string()),
                limit: None,
                tags: Some(vec!["test-tag".to_string()]),
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: Some("latency drops".to_string()),
                verify_by: Some("2026-01-02".to_string()),
                outcome: Some("pending".to_string()),
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(result.contains("✅"), "Expected success, got: {result}");
        assert!(result.contains("test_block"));

        // Get
        let result = server
            .handle_memory(MemoryParams {
                action: "get".to_string(),
                label: Some("test_block".to_string()),
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("hello world"),
            "Expected content, got: {result}"
        );
        assert!(result.contains("test desc"));
        assert!(result.contains("test-tag"));
        assert!(result.contains("**Prediction**: latency drops"));
        assert!(result.contains("**Verify by**: 2026-01-02T23:59:59+00:00"));
        assert!(result.contains("**Outcome**: pending"));
    }

    #[tokio::test]
    async fn memory_delete() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // Set then delete
        let set_params = MemoryParams {
            action: "set".to_string(),
            label: Some("to_delete".to_string()),
            content: Some("content".to_string()),
            scope: None,
            project: None,
            description: None,
            limit: None,
            tags: None,
            query: None,
            old_str: None,
            new_str: None,
            clear_project: None,
            importance: None,
            decay_aware: None,
            min_importance: None,
            include_archived: None,
            related_to: None,
            memory_type: None,
            durability: None,
            prediction: None,
            verify_by: None,
            outcome: None,
            include_event_logs: None,
            trigger: None,
            title: None,
            body: None,
            k: None,
            since: None,
            dry_run: None,
        };
        server.handle_memory(set_params).await;

        let result = server
            .handle_memory(MemoryParams {
                action: "delete".to_string(),
                label: Some("to_delete".to_string()),
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(result.contains("✅"), "Expected success, got: {result}");
        assert!(result.contains("Deleted"));

        // Verify gone
        let result = server
            .handle_memory(MemoryParams {
                action: "get".to_string(),
                label: Some("to_delete".to_string()),
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("not found"),
            "Expected not found, got: {result}"
        );
    }

    // -- Search tool with empty index --

    #[tokio::test]
    async fn search_empty_memory() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_search(SearchParams {
                query: Some("test".to_string()),
                collection: Some("memory".to_string()),
                mode: None,
                limit: None,
                doc_id: None,
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(
            result.contains("No results"),
            "Expected no results, got: {result}"
        );
    }

    #[tokio::test]
    async fn search_invalid_collection() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_search(SearchParams {
                query: Some("test".to_string()),
                collection: Some("invalid".to_string()),
                mode: None,
                limit: None,
                doc_id: None,
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(
            result.contains("invalid collection"),
            "Expected error, got: {result}"
        );
    }

    // -- System tool: status --

    #[tokio::test]
    async fn system_status() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_system(SystemParams {
                action: "status".to_string(),
                path: None,
                project: None,
                source: None,
                max_chars: None,
            })
            .await;
        assert!(
            result.contains("Server Status"),
            "Expected status, got: {result}"
        );
        assert!(result.contains("Indexing complete"));
    }

    // -- System tool: check_onboarding --

    #[tokio::test]
    async fn system_check_onboarding_not_done() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_system(SystemParams {
                action: "check_onboarding".to_string(),
                path: None,
                project: None,
                source: None,
                max_chars: None,
            })
            .await;
        assert!(
            result.contains("not performed"),
            "Expected not performed, got: {result}"
        );
    }

    // -- Memory tool: invalid action --

    #[tokio::test]
    async fn memory_invalid_action() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "bogus".to_string(),
                label: None,
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("invalid action"),
            "Expected error, got: {result}"
        );
    }

    // -- Memory tool: log action removed --

    #[tokio::test]
    async fn memory_log_action_removed() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "log".to_string(),
                label: None,
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Removed"),
            "Expected removed, got: {result}"
        );
        assert!(result.contains("audit-safe"));
    }

    // -- Memory tool: recall --

    #[tokio::test]
    async fn memory_recall_session_start() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "recall".to_string(),
                label: None,
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: Some("session_start".to_string()),
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Recall Pack"),
            "Expected recall pack, got: {result}"
        );
    }

    // -- Memory tool: stats --

    #[tokio::test]
    async fn memory_stats() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "stats".to_string(),
                label: None,
                content: None,
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Memory Stats"),
            "Expected stats, got: {result}"
        );
        assert!(result.contains("Total"));
        assert!(result.contains("Active"));
    }

    // -- Formatting helpers --

    #[test]
    fn status_format() {
        let s = status("✅", "Done", "all good");
        assert_eq!(s, "✅ Done: all good");
    }

    #[test]
    fn preview_truncates() {
        let long = "a".repeat(300);
        let p = preview(&long, 200);
        assert_eq!(p.len(), 203); // 200 + "..."
        assert!(p.ends_with("..."));
    }

    #[test]
    fn preview_short_unchanged() {
        let short = "hello";
        assert_eq!(preview(short, 200), "hello");
    }

    #[test]
    fn format_memory_block_basic() {
        let block = MemoryBlock {
            label: "test".to_string(),
            content: "hello world".to_string(),
            scope: "global".to_string(),
            description: "a test block".to_string(),
            tags: vec!["tag1".to_string()],
            limit: 5000,
            ..Default::default()
        };
        let formatted = format_memory_block(&block);
        assert!(formatted.contains("### test [global]"));
        assert!(formatted.contains("**Description**: a test block"));
        assert!(formatted.contains("**Tags**: tag1"));
        assert!(formatted.contains("11/5000 chars"));
    }

    // -- Seed default blocks --

    #[test]
    fn seed_default_blocks_creates_a2a_queue() {
        let store = MemoryBlockStore::in_memory().unwrap();
        seed_default_blocks(&store);
        let block = store.get_block("a2a_queue").unwrap();
        assert!(block.is_some());
        assert_eq!(block.unwrap().content, "[]");
    }

    #[test]
    fn seed_default_blocks_idempotent() {
        let store = MemoryBlockStore::in_memory().unwrap();
        seed_default_blocks(&store);
        seed_default_blocks(&store); // second call should be no-op
        let block = store.get_block("a2a_queue").unwrap().unwrap();
        assert_eq!(block.content, "[]");
    }

    // -- System tool: invalid action --

    #[tokio::test]
    async fn system_invalid_action() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_system(SystemParams {
                action: "bogus".to_string(),
                path: None,
                project: None,
                source: None,
                max_chars: None,
            })
            .await;
        assert!(
            result.contains("invalid action"),
            "Expected error, got: {result}"
        );
    }

    // -- Memory tool: handoff --

    #[tokio::test]
    async fn memory_handoff() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "handoff".to_string(),
                label: Some("Handoff_dev_to_qa".to_string()),
                content: Some("Task complete, ready for review".to_string()),
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Handoff saved"),
            "Expected handoff saved, got: {result}"
        );
        assert!(result.contains("type=handoff"));
    }

    // -- Memory tool: distill --

    #[tokio::test]
    async fn memory_distill() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_memory(MemoryParams {
                action: "distill".to_string(),
                label: Some("Analysis_test".to_string()),
                content: Some("Analysis of the codebase".to_string()),
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Distilled"),
            "Expected distilled, got: {result}"
        );
        assert!(result.contains("type=analysis"));
    }

    // -- Memory tool: promote --

    #[tokio::test]
    async fn memory_promote() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // First create a block
        server
            .handle_memory(MemoryParams {
                action: "set".to_string(),
                label: Some("promote_test".to_string()),
                content: Some("content".to_string()),
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;

        // Promote to durable
        let result = server
            .handle_memory(MemoryParams {
                action: "promote".to_string(),
                label: Some("promote_test".to_string()),
                content: Some("durable".to_string()),
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        assert!(
            result.contains("Promoted"),
            "Expected promoted, got: {result}"
        );
        assert!(result.contains("durability=durable"));
    }

    // -- Search with doc_id --

    #[tokio::test]
    async fn search_by_doc_id_not_found() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        let result = server
            .handle_search(SearchParams {
                query: None,
                collection: None,
                mode: None,
                limit: None,
                doc_id: Some("nonexistent".to_string()),
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(
            result.contains("not found"),
            "Expected not found, got: {result}"
        );
    }

    #[tokio::test]
    async fn search_by_doc_id_found() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // Insert a document
        {
            let mut docs = server.state.documents.lock().await;
            docs.insert(
                "test_doc".to_string(),
                Document {
                    id: "test_doc".to_string(),
                    content: "document content here".to_string(),
                    path: "/test/file.md".to_string(),
                    modified_at: 0,
                    indexed_at: 0,
                    freshness_bucket: String::new(),
                    retention_signal: String::new(),
                    parent_id: None,
                    content_type: String::new(),
                },
            );
        }

        let result = server
            .handle_search(SearchParams {
                query: None,
                collection: None,
                mode: None,
                limit: None,
                doc_id: Some("test_doc".to_string()),
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(
            result.contains("document content here"),
            "Expected content, got: {result}"
        );
        assert!(result.contains("/test/file.md"));
    }

    // -- Memory search with content matching --

    #[tokio::test]
    async fn search_memory_finds_matching_blocks() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // Create some blocks
        for (label, content) in [
            ("ErrorPattern_001", "Login failed for user"),
            ("Reflexion_001", "Should have tested earlier"),
            ("UserPref_001", "Prefer dark mode"),
        ] {
            server
                .handle_memory(MemoryParams {
                    action: "set".to_string(),
                    label: Some(label.to_string()),
                    content: Some(content.to_string()),
                    scope: None,
                    project: None,
                    description: None,
                    limit: None,
                    tags: None,
                    query: None,
                    old_str: None,
                    new_str: None,
                    clear_project: None,
                    importance: None,
                    decay_aware: None,
                    min_importance: None,
                    include_archived: None,
                    related_to: None,
                    memory_type: None,
                    durability: None,
                    prediction: None,
                    verify_by: None,
                    outcome: None,
                    include_event_logs: None,
                    trigger: None,
                    title: None,
                    body: None,
                    k: None,
                    since: None,
                    dry_run: None,
                })
                .await;
        }

        let result = server
            .handle_search(SearchParams {
                query: Some("Login".to_string()),
                collection: Some("memory".to_string()),
                mode: None,
                limit: None,
                doc_id: None,
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(
            result.contains("ErrorPattern_001"),
            "Expected matching block, got: {result}"
        );
        assert!(
            !result.contains("Reflexion_001"),
            "Should not contain non-matching block"
        );
    }

    #[tokio::test]
    async fn memory_semantic_search_uses_embeddings_even_without_keyword_overlap() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server_with_embeddings(dir.path(), &fake_embedding_server());
        mem(
            &server,
            serde_json::json!({"action":"set","label":"cat_notes","content":"cat info"}),
        )
        .await;
        mem(
            &server,
            serde_json::json!({"action":"set","label":"dog_notes","content":"dog info"}),
        )
        .await;
        let result = server
            .handle_search(SearchParams {
                query: Some("kitten".to_string()),
                collection: Some("memory".to_string()),
                mode: Some("semantic".to_string()),
                limit: Some(5),
                doc_id: None,
                tags: None,
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
                project: None,
                expand: None,
            })
            .await;
        assert!(result.contains("cat_notes"), "got: {result}");
        assert!(
            result.find("cat_notes").unwrap() < result.find("dog_notes").unwrap_or(usize::MAX),
            "semantic match should rank first: {result}"
        );
        let store = server.state.memory_store.lock().await;
        let model = server.state.config.embedding_model.clone();
        for label in ["cat_notes", "dog_notes"] {
            let block = store.get_block(label).unwrap().unwrap();
            assert!(
                store
                    .cached_embeddings(&model, &[block])
                    .contains_key(label),
                "missing cached embedding for {label}"
            );
        }
    }

    // -- System index path traversal protection --

    #[tokio::test]
    async fn system_index_rejects_path_traversal() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        // Mark indexing as complete so we can test the path validation
        server
            .state
            .indexing_complete
            .store(true, Ordering::Relaxed);

        // Attempt path traversal with ".."
        let result = server
            .handle_system(SystemParams {
                action: "index".to_string(),
                path: Some("../../../etc".to_string()),
                project: None,
                source: None,
                max_chars: None,
            })
            .await;

        assert!(
            result.contains("outside allowed scope")
                || result.contains("invalid")
                || result.contains("inaccessible"),
            "Expected path traversal rejection, got: {result}"
        );
    }

    #[tokio::test]
    async fn system_index_rejects_absolute_path_outside_root() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        server
            .state
            .indexing_complete
            .store(true, Ordering::Relaxed);

        // Attempt to index /etc (absolute path outside search_root)
        let result = server
            .handle_system(SystemParams {
                action: "index".to_string(),
                path: Some("/etc".to_string()),
                project: None,
                source: None,
                max_chars: None,
            })
            .await;

        assert!(
            result.contains("outside allowed scope") || result.contains("invalid path"),
            "Expected absolute path rejection, got: {result}"
        );
    }

    #[tokio::test]
    async fn system_index_allows_path_within_root() {
        let dir = tempfile::TempDir::new().unwrap();
        // Create a subdirectory within the temp dir
        let subdir = dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();

        let server = make_server(dir.path());

        server
            .state
            .indexing_complete
            .store(true, Ordering::Relaxed);

        // Index a valid subdirectory
        let result = server
            .handle_system(SystemParams {
                action: "index".to_string(),
                path: Some(subdir.to_string_lossy().to_string()),
                project: None,
                source: None,
                max_chars: None,
            })
            .await;

        assert!(
            result.contains("Indexed") || result.contains("0 documents"),
            "Expected successful indexing, got: {result}"
        );
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn system_index_rejects_symlink_escape() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = make_server(dir.path());

        server
            .state
            .indexing_complete
            .store(true, Ordering::Relaxed);

        // Create a symlink inside the allowed root that points outside
        let symlink_path = dir.path().join("escape_link");
        std::os::unix::fs::symlink("/etc", &symlink_path).unwrap();

        // Attempt to index via the symlink
        let result = server
            .handle_system(SystemParams {
                action: "index".to_string(),
                path: Some(symlink_path.to_string_lossy().to_string()),
                project: None,
                source: None,
                max_chars: None,
            })
            .await;

        // The symlink resolves to /etc which is outside allowed scope
        assert!(
            result.contains("outside allowed scope"),
            "Expected symlink escape rejection, got: {result}"
        );
    }
}
