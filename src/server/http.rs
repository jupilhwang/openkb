//! HTTP transport for the MCP server plus thin REST endpoints.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rmcp::schemars::schema_for;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::config::Config;

use super::state::AppState;
use super::{
    AgentAddParams, AgentGetParams, AgentListParams, AgentQueryParams, AgentSearchParams,
    CtxExecuteParams, CtxFetchParams, McpServer, MemoryParams, SearchParams, SystemParams,
    WorkspaceParams,
};

const PROTOCOL_VERSION: &str = "2024-11-05";

pub fn pid_file_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("serve-http.pid")
}

pub fn write_pid_file(path: &Path, pid: u32, port: u16) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, json!({"pid": pid, "port": port}).to_string())
}

pub fn read_pid_file(path: &Path) -> Option<(u32, u16)> {
    let data = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&data).ok()?;
    let pid = v.get("pid")?.as_u64()? as u32;
    let port = v.get("port")?.as_u64()? as u16;
    Some((pid, port))
}

pub fn process_alive(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

pub fn daemon_status(path: &Path) -> String {
    match read_pid_file(path) {
        Some((pid, port)) if process_alive(pid) => {
            format!("openkb http server running (pid {pid}, port {port})")
        }
        Some((pid, port)) => format!(
            "openkb http server not running (stale pidfile: pid {pid}, port {port})"
        ),
        None => "openkb http server not running".to_string(),
    }
}

pub fn stop_daemon(path: &Path) -> std::io::Result<String> {
    match read_pid_file(path) {
        Some((pid, _)) if process_alive(pid) => {
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
            let _ = std::fs::remove_file(path);
            Ok(format!("stopped openkb http server (pid {pid})"))
        }
        Some(_) => {
            let _ = std::fs::remove_file(path);
            Ok("openkb http server was not running (removed stale pidfile)".to_string())
        }
        None => Ok("openkb http server not running".to_string()),
    }
}

pub async fn bind_http(port: u16) -> anyhow::Result<(TcpListener, u16)> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let actual = listener.local_addr()?.port();
    Ok((listener, actual))
}

pub async fn run_http_server(
    state: Arc<AppState>,
    port: u16,
    pid_file: Option<PathBuf>,
) -> anyhow::Result<()> {
    let (listener, actual) = bind_http(port).await?;
    serve_http_listener(state, listener, actual, pid_file).await
}

pub async fn serve_http_listener(
    state: Arc<AppState>,
    listener: TcpListener,
    port: u16,
    pid_file: Option<PathBuf>,
) -> anyhow::Result<()> {
    if let Some(path) = &pid_file {
        let _ = write_pid_file(path, std::process::id(), port);
    }
    let server = McpServer::new(state);
    eprintln!("[openkb] MCP HTTP server listening on http://127.0.0.1:{port}/mcp");
    loop {
        let (stream, _addr) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[openkb] accept error: {e}");
                continue;
            }
        };
        let server = server.clone();
        tokio::spawn(async move {
            handle_connection(stream, server).await;
        });
    }
}

async fn handle_connection(mut stream: TcpStream, server: McpServer) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp).await {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return,
        }
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 1024 * 1024 {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path_full = parts.next().unwrap_or("/").to_string();
    let path = path_full.split('?').next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    while buf.len() < header_end + content_length {
        match stream.read(&mut tmp).await {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => return,
        }
    }
    let end = (header_end + content_length).min(buf.len());
    let body = &buf[header_end..end];
    let response = route(&server, &method, &path, body).await;
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.flush().await;
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn json_response(status: u16, reason: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: content-type, authorization\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn accepted() -> String {
    "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
}

fn no_content() -> String {
    "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: content-type, authorization\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
}

fn bad_request(e: impl std::fmt::Display) -> String {
    json_response(
        400,
        "Bad Request",
        &json!({"status": "error", "error": format!("invalid request: {e}")}).to_string(),
    )
}

async fn route(server: &McpServer, method: &str, path: &str, body: &[u8]) -> String {
    if method == "OPTIONS" {
        return no_content();
    }
    match (method, path) {
        ("GET", "/health") => {
            let docs = server.state.documents.lock().await.len();
            let payload = json!({
                "status": "ok",
                "service": "openkb",
                "version": env!("CARGO_PKG_VERSION"),
                "project": server.state.project_name,
                "documents": docs,
                "indexing_complete": server.state.indexing_complete.load(Ordering::Relaxed),
                "bm25_ready": server.state.bm25_ready.load(Ordering::Relaxed),
            });
            json_response(200, "OK", &payload.to_string())
        }
        ("POST", "/search") => match serde_json::from_slice::<SearchParams>(body) {
            Ok(params) => {
                let result = server.handle_search(params).await;
                json_response(200, "OK", &json!({"status": "ok", "result": result}).to_string())
            }
            Err(e) => json_response(
                400,
                "Bad Request",
                &json!({"status": "error", "error": format!("invalid request: {e}")}).to_string(),
            ),
        },
        ("POST", "/memory/search") => match serde_json::from_slice::<Value>(body) {
            Ok(v) => {
                let params = SearchParams {
                    query: v.get("query").and_then(|x| x.as_str()).map(String::from),
                    collection: Some("memory".to_string()),
                    mode: v.get("mode").and_then(|x| x.as_str()).map(String::from),
                    expand: None,
                    limit: v.get("limit").and_then(|x| x.as_i64()),
                    doc_id: None,
                    tags: v.get("tags").and_then(|x| serde_json::from_value(x.clone()).ok()),
                    min_importance: v.get("min_importance").and_then(|x| x.as_f64()),
                    max_age_days: v.get("max_age_days").and_then(|x| x.as_i64()),
                    decay_aware: v.get("decay_aware").and_then(|x| x.as_bool()),
                    path_excludes: None,
                    project: v.get("project").and_then(|x| x.as_str()).map(String::from),
                };
                let result = server.handle_search(params).await;
                json_response(200, "OK", &json!({"status": "ok", "result": result}).to_string())
            }
            Err(e) => json_response(
                400,
                "Bad Request",
                &json!({"status": "error", "error": format!("invalid request: {e}")}).to_string(),
            ),
        },
        ("POST", "/resources/add") => match serde_json::from_slice::<Value>(body) {
            Ok(v) => {
                let params = WorkspaceParams {
                    action: "ingest".to_string(),
                    uri: None,
                    path: v.get("path").and_then(|x| x.as_str()).map(String::from),
                    content: None,
                    pattern: None,
                    query: None,
                    source: v.get("source").and_then(|x| x.as_str()).map(String::from),
                    to: v.get("to").and_then(|x| x.as_str()).map(String::from),
                    description: v.get("description").and_then(|x| x.as_str()).map(String::from),
                    tags: v.get("tags").and_then(|x| serde_json::from_value(x.clone()).ok()),
                    site: v.get("site").and_then(|x| x.as_bool()),
                    watch_interval: v.get("watch_interval").and_then(|x| x.as_f64()),
                    max_depth: None,
                    limit: None,
                    name: None,
                    peer_id: None,
                    namespace: None,
                    depth: v.get("depth").and_then(|x| x.as_u64()).map(|x| x as u32),
                    max_pages: v.get("max_pages").and_then(|x| x.as_u64()).map(|x| x as usize),
                    delay_ms: v.get("delay_ms").and_then(|x| x.as_u64()),
                    same_prefix: v.get("same_prefix").and_then(|x| x.as_str()).map(String::from),
                    sitemap: v.get("sitemap").and_then(|x| x.as_bool()),
                    table: v.get("table").and_then(|x| x.as_str()).map(String::from),
                    url_env: v.get("url_env").and_then(|x| x.as_str()).map(String::from),
                    db_url: v.get("db_url").and_then(|x| x.as_str()).map(String::from),
                };
                let result = server.handle_workspace(params).await;
                let is_error = result.starts_with('❌');
                let status = if is_error { 400 } else { 200 };
                let reason = if is_error { "Bad Request" } else { "OK" };
                json_response(status, reason, &json!({"status": if is_error {"error"} else {"ok"}, "result": result}).to_string())
            }
            Err(e) => json_response(
                400,
                "Bad Request",
                &json!({"status": "error", "error": format!("invalid request: {e}")}).to_string(),
            ),
        },
        ("POST", "/openkb/search") => match serde_json::from_slice::<AgentSearchParams>(body) {
            Ok(p) => json_response(200, "OK", &server.handle_agent_search(p).await),
            Err(e) => bad_request(e),
        },
        ("POST", "/openkb/query") | ("POST", "/query") => {
            match serde_json::from_slice::<AgentQueryParams>(body) {
                Ok(p) => json_response(200, "OK", &server.handle_agent_query(p).await),
                Err(e) => bad_request(e),
            }
        }
        ("POST", "/openkb/get") | ("POST", "/get") => {
            match serde_json::from_slice::<AgentGetParams>(body) {
                Ok(p) => json_response(200, "OK", &server.handle_agent_get(p).await),
                Err(e) => bad_request(e),
            }
        }
        ("POST", "/openkb/add") | ("POST", "/openkb/resources/add") => {
            match serde_json::from_slice::<AgentAddParams>(body) {
                Ok(p) => json_response(200, "OK", &server.handle_agent_add(p).await),
                Err(e) => bad_request(e),
            }
        }
        ("POST", "/openkb/list") => match serde_json::from_slice::<AgentListParams>(body) {
            Ok(p) => json_response(200, "OK", &server.handle_agent_list(p).await),
            Err(e) => bad_request(e),
        },
        ("POST", "/openkb/memory") => match serde_json::from_slice::<MemoryParams>(body) {
            Ok(p) => json_response(200, "OK", &server.handle_agent_memory(p).await),
            Err(e) => bad_request(e),
        },
        ("POST", "/mcp") => match serde_json::from_slice::<Value>(body) {
            Ok(req) => match handle_mcp_jsonrpc(server, &req).await {
                Some(resp) => json_response(200, "OK", &resp.to_string()),
                None => accepted(),
            },
            Err(e) => json_response(
                400,
                "Bad Request",
                &json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("Parse error: {e}")}}).to_string(),
            ),
        },
        _ => json_response(
            404,
            "Not Found",
            &json!({"status": "error", "error": "not found"}).to_string(),
        ),
    }
}

fn tool_descriptors() -> Vec<Value> {
    vec![
        json!({
            "name": "search",
            "description": "Unified search across documents and memory collections. Set doc_id to retrieve a document by ID. collection: 'documents' (default), 'memory', or 'all'. mode: 'hybrid' (default), 'bm25', 'relevance', 'fts', 'semantic', or 'expanded'.",
            "inputSchema": serde_json::to_value(schema_for!(SearchParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "memory",
            "description": "Unified memory block operations: get, set, delete, list, search, update, replace, consolidate, stats, related, unarchive, recall, handoff, distill, promote, auto-promote.",
            "inputSchema": serde_json::to_value(schema_for!(MemoryParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "system",
            "description": "System operations: index a directory, run project onboarding, check onboarding status, trigger maintenance, show status, compress JSON, run doctor health probe, or get aggregate stats.",
            "inputSchema": serde_json::to_value(schema_for!(SystemParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "ctx_execute",
            "description": "Execute sandboxed code (bash or python) with a timeout, capturing stdout/stderr/exit-code. Large outputs are stored as handles resolvable via ctx_fetch.",
            "inputSchema": serde_json::to_value(schema_for!(CtxExecuteParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "ctx_fetch",
            "description": "Fetch an execution artifact handle produced by ctx_execute.",
            "inputSchema": serde_json::to_value(schema_for!(CtxFetchParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "workspace",
            "description": "Virtual workspace operations: VFS (list, tree, read, write, glob, grep, find), resources (ingest, resources, watches, cancel_watch, refresh), skills (skills, skill, skill_search), peers (peers, peer_get, peer_set, peer_delete, peer_classify), context metadata (context_add, context_list, context_remove).",
            "inputSchema": serde_json::to_value(schema_for!(WorkspaceParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_search",
            "description": "Search documents and memory blocks (structured JSON results[]). Use for questions about docs, past decisions, preferences, error patterns. Do not use to fetch full known content (use openkb_get). Example: {\"query\":\"error pattern\",\"collection\":\"all\",\"top_k\":5}.",
            "inputSchema": serde_json::to_value(schema_for!(AgentSearchParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_query",
            "description": "High-quality one-shot search with lex/vec/hyde query expansion + RRF + reranker (graceful fallback). Use when precision matters; do not use for exact keyword lookups. Example: {\"query\":\"how to deploy\",\"top_k\":5}.",
            "inputSchema": serde_json::to_value(schema_for!(AgentQueryParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_get",
            "description": "Fetch full content by document id, file path (~/path), file:// URI, or memory label, optionally lines A:B or chunk N with neighbor context and metadata. Use after search. Example: {\"target\":\"~/Documents/guide.md\",\"lines\":\"1:40\"}.",
            "inputSchema": serde_json::to_value(schema_for!(AgentGetParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_add",
            "description": "Ingest file/dir/URL/site/feed/sqlite:///postgres:// source. Use to add knowledge; do not use to read or delete. Example: {\"source\":\"https://example.com\",\"site\":true,\"depth\":2}.",
            "inputSchema": serde_json::to_value(schema_for!(AgentAddParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_list",
            "description": "List resources, documents, or memory blocks. Use to discover available content. Example: {\"kind\":\"resources\"}.",
            "inputSchema": serde_json::to_value(schema_for!(AgentListParams)).unwrap_or(json!({"type":"object"}))
        }),
        json!({
            "name": "openkb_memory",
            "description": "Memory actions entrypoint: remember/set, get, list, search, recall, distill, handoff, update, replace, delete, consolidate, stats, promote. Example: {\"action\":\"recall\",\"trigger\":\"session_start\"}.",
            "inputSchema": serde_json::to_value(schema_for!(MemoryParams)).unwrap_or(json!({"type":"object"}))
        }),
    ]
}

pub async fn handle_mcp_jsonrpc(server: &McpServer, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let Some(id) = id else {
        return None;
    };
    let outcome: Result<Value, (i32, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": req
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "openkb", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Local knowledge and memory engine. For questions about documents, past decisions, preferences, or error patterns: call openkb_search or openkb_query first, then openkb_get to read full context before answering and cite sources. At session start call openkb_memory action=recall; when learning durable facts call openkb_memory action=remember/distill/handoff."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_descriptors()})),
        "tools/call" => call_tool(server, req).await,
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        }),
    })
}

async fn call_tool(server: &McpServer, req: &Value) -> Result<Value, (i32, String)> {
    let name = req
        .pointer("/params/name")
        .and_then(|v| v.as_str())
        .ok_or((-32602, "missing tool name".to_string()))?;
    let args = req
        .pointer("/params/arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let parse_err = |e: serde_json::Error| (-32602, format!("invalid arguments: {e}"));
    let text = match name {
        "search" => {
            let p: SearchParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_search(p).await
        }
        "memory" => {
            let p: MemoryParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_memory(p).await
        }
        "system" => {
            let p: SystemParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_system(p).await
        }
        "ctx_execute" => {
            let p: CtxExecuteParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_ctx_execute(p).await
        }
        "ctx_fetch" => {
            let p: CtxFetchParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_ctx_fetch(p).await
        }
        "workspace" => {
            let p: WorkspaceParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_workspace(p).await
        }
        "openkb_search" => {
            let p: AgentSearchParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_search(p).await
        }
        "openkb_query" => {
            let p: AgentQueryParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_query(p).await
        }
        "openkb_get" => {
            let p: AgentGetParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_get(p).await
        }
        "openkb_add" => {
            let p: AgentAddParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_add(p).await
        }
        "openkb_list" => {
            let p: AgentListParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_list(p).await
        }
        "openkb_memory" => {
            let p: MemoryParams = serde_json::from_value(args).map_err(parse_err)?;
            server.handle_agent_memory(p).await
        }
        other => return Err((-32602, format!("Unknown tool: {other}"))),
    };
    Ok(json!({
        "content": [{"type": "text", "text": text}],
        "isError": false
    }))
}

pub fn server_config_pid_path(config: &Config) -> PathBuf {
    pid_file_path(&config.cache_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::MemoryBlockStore;
    use std::net::SocketAddr;

    fn test_server() -> (tempfile::TempDir, McpServer) {
        let dir = tempfile::TempDir::new().unwrap();
        let config = Config {
            search_root: dir.path().to_path_buf(),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
            vfs_root: dir.path().join("vfs"),
            embedding_model: "m".to_string(),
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
        };
        let state = AppState::new(config, MemoryBlockStore::in_memory().unwrap());
        (dir, McpServer::new(Arc::new(state)))
    }

    async fn http_call(addr: SocketAddr, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await.unwrap();
        let text = String::from_utf8_lossy(&out).to_string();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (status, body)
    }

    #[tokio::test]
    async fn rest_health_search_and_resources() {
        let (dir, server) = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = server.state.clone();
        tokio::spawn(async move {
            let _ = serve_http_listener(state, listener, addr.port(), None).await;
        });

        let (status, body) = http_call(addr, "GET", "/health", "").await;
        assert_eq!(status, 200);
        assert!(body.contains("\"service\":\"openkb\""), "body: {body}");

        let (status, body) =
            http_call(addr, "POST", "/search", r#"{"query":"hello","collection":"memory"}"#).await;
        assert_eq!(status, 200, "body: {body}");
        assert!(body.contains("No results"), "body: {body}");

        let src = dir.path().join("note.txt");
        std::fs::write(&src, "hello").unwrap();
        let payload = json!({"source": src.to_string_lossy(), "description": "note"}).to_string();
        let (status, body) = http_call(addr, "POST", "/resources/add", &payload).await;
        assert_eq!(status, 200, "body: {body}");
        assert!(body.contains("viking://resources/note.txt"), "body: {body}");
    }

    #[tokio::test]
    async fn mcp_jsonrpc_over_http_lists_and_calls_tools() {
        let (dir, server) = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = server.state.clone();
        tokio::spawn(async move {
            let _ = serve_http_listener(state, listener, addr.port(), None).await;
        });

        let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#;
        let (status, body) = http_call(addr, "POST", "/mcp", init).await;
        assert_eq!(status, 200, "body: {body}");
        assert!(body.contains("\"name\":\"openkb\""), "body: {body}");

        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let (status, body) = http_call(addr, "POST", "/mcp", list).await;
        assert_eq!(status, 200);
        assert!(body.contains("\"workspace\""), "body: {body}");
        assert!(body.contains("\"inputSchema\""), "body: {body}");

        let call = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"workspace","arguments":{"action":"write","uri":"http-test/a.md","content":"hi"}}}"#;
        let (status, body) = http_call(addr, "POST", "/mcp", call).await;
        assert_eq!(status, 200, "body: {body}");
        assert!(body.contains("Written"), "body: {body}");
        assert!(dir.path().join("vfs/http-test/a.md").exists());

        let notify = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let (status, _) = http_call(addr, "POST", "/mcp", notify).await;
        assert_eq!(status, 202);
    }

    #[test]
    fn pidfile_roundtrip_and_stop() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("serve-http.pid");
        assert!(daemon_status(&path).contains("not running"));
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        write_pid_file(&path, child.id(), 7777).unwrap();
        assert_eq!(read_pid_file(&path), Some((child.id(), 7777)));
        assert!(daemon_status(&path).contains("running"));
        let out = stop_daemon(&path).unwrap();
        assert!(out.contains("stopped"), "out: {out}");
        let _ = child.wait();
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn openkb_rest_and_new_mcp_tools() {
        let (dir, server) = test_server();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = server.state.clone();
        tokio::spawn(async move {
            let _ = serve_http_listener(state, listener, addr.port(), None).await;
        });

        let (status, body) =
            http_call(addr, "POST", "/openkb/search", r#"{"query":"hello","mode":"bm25"}"#).await;
        assert_eq!(status, 200, "body: {body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["status"], "ok");
        assert!(v["results"].is_array());

        let src = dir.path().join("rest.md");
        std::fs::write(&src, "rest added content").unwrap();
        let add = json!({"source": src.to_string_lossy(), "description": "rest doc"}).to_string();
        let (status, body) = http_call(addr, "POST", "/openkb/add", &add).await;
        assert_eq!(status, 200, "body: {body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        let uri = v["results"][0]["uri"].as_str().unwrap().to_string();
        assert!(uri.contains("rest.md"), "uri: {uri}");

        let get = json!({"target": uri, "lines": "1:1"}).to_string();
        let (status, body) = http_call(addr, "POST", "/get", &get).await;
        assert_eq!(status, 200, "body: {body}");
        assert!(body.contains("rest added content"), "body: {body}");

        let (status, body) =
            http_call(addr, "POST", "/openkb/list", r#"{"kind":"resources"}"#).await;
        assert_eq!(status, 200);
        assert!(body.contains("rest.md"), "body: {body}");

        let list = r#"{"jsonrpc":"2.0","id":9,"method":"tools/list"}"#;
        let (_, body) = http_call(addr, "POST", "/mcp", list).await;
        assert!(body.contains("\"openkb_search\""), "body: {body}");
        assert!(body.contains("\"openkb_get\""), "body: {body}");
        assert!(body.contains("\"openkb_memory\""), "body: {body}");
    }

}
