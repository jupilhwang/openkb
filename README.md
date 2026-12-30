# openkb

Local knowledge and memory engine for AI coding assistants and LLM agents. Single Rust binary, SQLite storage, MCP server (stdio + HTTP), CLI, and thin REST API.

## Quick start

```bash
cargo install --path . --force

openkb doctor                       # check LLM services, index, cache, memory counts, due verifications
openkb query "how does auth work"   # smart hybrid: expansion + BM25/vector + rerank
openkb search "error pattern" --mode hybrid --json
openkb get ~/Documents/guide.md --lines 1:80 --json
# Source ingestion/connectors moved to harness-service (/v1/collector/ingest).
openkb search "example query"
openkb list resources --json
openkb serve --http --daemon --port 7777   # default: shared HTTP MCP daemon
openkb daemon install               # install/load macOS launchd com.openkb.serve (KeepAlive)
openkb daemon status                # launchd/pidfile/port status
openkb daemon restart
openkb serve --http --daemon --restart / --status / --stop
openkb serve                        # fallback: stdio MCP (single client)
openkb install --agent claude,codex,gemini,opencode --dry-run
openkb install --agent all          # installs HTTP client configs + launchd daemon
```

### Zero-config model services

Default models and the server URL live in [`config/defaults.toml`](config/defaults.toml), not in the Rust code. To change them, create `~/.config/openkb/config.toml` (or set `OPENKB_CONFIG`) with only the keys you want to override:

```toml
[embedding]
model = "bge-m3-mlx-fp16"
base_url = "http://127.0.0.1:8000/v1"

[rerank]
model = "bge-reranker-v2-m3-ko"
```

Precedence: env var, then user file, then `config/defaults.toml`. Changing the embedding model changes the vector size, so re-embed after a switch. The defaults target a local omlx server at `http://127.0.0.1:8001/v1`; the bearer key is resolved from `OPENKB_API_KEY` / `OPENAI_API_KEY`, else `auth.api_key` in `~/.omlx/settings.json` (only for localhost URLs). Every service degrades gracefully to BM25 when unreachable or unauthorized.

| Purpose | Default model (from `config/defaults.toml`) | Env overrides |
| --- | --- | --- |
| Embedding | `embeddinggemma-300m-bf16` (768-dim; queries get the `task: search result | query: ` prompt) | `OPENKB_EMBEDDING_BASE_URL`, `EMBEDDING_MODEL`, `OPENKB_EMBEDDING_QUERY_PREFIX`, `OPENAI_BASE_URL` |
| Reranker (`POST /rerank`) | `hs-rerank-1` (hindsight-ai, MIT, multilingual cross-encoder) | `OPENKB_RERANK_BASE_URL`, `OPENKB_RERANK_MODEL` |
| Query expansion (`POST /chat/completions`) | `qmd-query-expansion-1.7B` | `OPENKB_QUERY_EXPANSION_BASE_URL`, `OPENKB_QUERY_EXPANSION_MODEL`, `OPENKB_QUERY_EXPANSION=1` |

Other env vars: `SEARCH_ROOT`, `SEARCH_DB` (default `~/.cache/openkb/index.sqlite`), `OPENKB_VFS_ROOT` (default `~/.cache/openkb/vfs`), `OPENKB_CACHE_DIR`, `OPENKB_HTTP_PORT`, `SEARCH_RERANKER=false`.

## Agents / LLM usage

### MCP transport

The default integration is a single shared HTTP MCP daemon at `http://127.0.0.1:7777/mcp` (launchd `com.openkb.serve`, KeepAlive + RunAtLoad). All clients (opencode remote, Claude Code HTTP, Codex `--url`, Gemini `httpUrl`) connect to that one process, avoiding per-directory stdio servers and concurrent indexing/SQLite contention. stdio `openkb serve` remains as a fallback only.

HTTP security: the daemon binds `127.0.0.1` only and does not emit wildcard CORS headers. Set `OPENKB_HTTP_TOKEN` to require `Authorization: Bearer <token>` (or `x-api-token`) on HTTP requests.

Streamable HTTP compatibility: `POST /mcp` supports JSON-RPC single/batch requests and responses (`application/json` or `text/event-stream` per `Accept`), `Mcp-Session-Id` issuance/validation, `MCP-Protocol-Version` negotiation (`2024-11-05`, `2025-03-26`, `2025-06-18`), `GET /mcp` -> 405, `DELETE /mcp` session termination. `initialize`/`tools/list` respond immediately; indexing/embedding backfill runs only in a single background leader.

### MCP tools

The MCP server exposes both agent-facing tools and backward-compatible tools.

| Tool | Use when | Key parameters | Example |
| --- | --- | --- | --- |
| `openkb_search` | Question about docs, past decisions, preferences, error patterns | `query`, `collection` (documents/memory/all), `kind`, `tags`, `project`, `mode`, `top_k`, `expand` | `{"query":"login error","collection":"all","top_k":5}` |
| `openkb_query` | Best-quality one-shot search (lex/vec/hyde expansion + RRF + rerank) | `query`, `collection`, `top_k`, `expand`, `query_weight` | `{"query":"how to deploy","expand":true,"top_k":5}` |
| `openkb_get` | Read full content after search narrowed candidates | `target` (id, file path, `file://` URI, or memory label), `lines` `"A:B"`, `chunk` | `{"target":"~/Documents/guide.md","lines":"10:40"}` |
| `openkb_add` | Retired: returns an error directing callers to harness-service `/v1/collector/ingest` | — | — |
| `openkb_list` | Discover available resources/docs/memory | `kind` (resources/docs/memory/all), `limit`, `project`, `tags` | `{"kind":"resources","limit":20}` |
| `openkb_memory` | Session recall, durable memory, distill, handoff | `action` (remember/set/recall/get/list/distill/handoff/...), `label`, `content`, `tags`, `trigger` | `{"action":"recall","trigger":"session_start"}` |

Legacy tools remain for storage/search/recall: `search`, `memory`, `system`, `ctx_execute`, `ctx_fetch`, `workspace`. `workspace` ingest/refresh/skills actions are retired and return a harness-service redirect error. New tools return consistent JSON: `{"status":"ok","count":N,"results":[{"id","uri","path","title","snippet","score","metadata"}...]}` where `metadata` carries source, signals, context annotations, query variants, resource description/tags, and timestamps. The MCP `initialize` response includes usage instructions ("search/query → get → cite", recall/remember workflow).

### CLI

`--json` prints only JSON to stdout; diagnostics go to stderr; exit code 0 on success, 1 on failure.

```bash
openkb query "how to deploy" --top-k 5 --json
openkb query "login bug" --no-expand
openkb search "pattern" --collection memory --mode bm25
openkb get ~/Documents/guide.md --lines 10:40 --chunk 0
openkb search "notes" --collection memory
openkb memory recall --trigger before_task --project myproj
openkb list memory --project myproj --json
openkb memory set --label Prediction_x --content "claim" --prediction "latency drops" --verify-by 2026-01-02
openkb memory update --label Prediction_x --outcome confirmed
openkb doctor --json
openkb serve --http --daemon --port 7777
openkb install --agent claude,codex,gemini,opencode
```

### HTTP endpoints

Start `openkb serve --http --daemon --port 7777` (default port 7777, localhost only). JSON over POST unless noted:

- `GET /health`
- `POST /vfs/sync` — incrementally sync VFS resource documents into the document index and in-memory docs/BM25
- `POST /mcp` — Streamable HTTP MCP (JSON-RPC 2.0: `initialize`, `notifications/initialized`, `tools/list`, `tools/call`; batched; JSON or SSE)
- `GET /mcp` — 405 Method Not Allowed (no server-initiated stream); `DELETE /mcp` — terminate `Mcp-Session-Id`
- `POST /openkb/search`, `/openkb/query`, `/openkb/get`, `/openkb/add`, `/openkb/list`, `/openkb/memory`
- Aliases: `POST /query`, `POST /get`
- Legacy/REST: `POST /search`, `POST /memory/search`, `POST /resources/add`

### Skills, hooks, and client installers

- `integrations/<agent>/skills/openkb/SKILL.md` — agent skill per client (Claude, Codex, Gemini, OpenCode; embedded by `openkb install` — keep copies in sync); `integrations/{claude,opencode}/skills/openkb/mcp-setup.md` — per-client MCP setup.
- `integrations/claude/` — Claude Code plugin (`.claude-plugin/plugin.json`, HTTP `.mcp.json`, skill, `/openkb-*` commands, and the `openkb hook` entrypoint for SessionStart, UserPromptSubmit, SubagentStart, PostCompact, and SessionEnd).
- `integrations/codex/`, `integrations/gemini/` (incl. Gemini extension), `integrations/opencode/` (incl. the `plugins/openkb.js` plugin with the same recall and session snapshots as the Claude hooks).
- `openkb install --agent all [--dry-run]` merges HTTP remote MCP configs with backups, updates skills/hooks, and installs the launchd daemon (plist at `~/Library/LaunchAgents/com.openkb.serve.plist`). `openkb daemon install|status|restart|uninstall` manages it directly.

## Resources: documents, crawling, and remote DBs

`openkb add` (alias `openkb ingest`), MCP `openkb_add`, and `workspace` `ingest`/`refresh`/skills actions are retired in openkb: they return an error directing callers to harness-service (`/v1/collector/ingest`, `/v1/skills`). Historical connector design is in `docs/plan.md`; the implementation now lives in harness-service (`src/connectors`, `src/resources`, `src/vfs`, `src/skills`). Original openkb reference:

- **Batch**: repeated sources on CLI or `--config sources.yaml` (`sources:` list with `source`, `description`, `tags`, `to`, `watch_interval`, crawl/DB options). Also URL lists and sitemap.xml / RSS / Atom feed URLs.
- **File conversion**: markdown/text/code as-is; HTML → title/meta/canonical + body markdown (script/style/nav/footer removed); JSON → markdown tables/readable key lines; CSV → markdown tables.
- **Crawling**: `--site`, `--depth`, `--max-pages`, `--delay-ms` (default 1000ms sequential), `--same-prefix`, `--sitemap` (default true), explicit User-Agent, `robots.txt` Disallow/Allow respected, HTML text extraction with canonical/URL metadata, conditional fetch (`ETag`/`If-None-Match`, `Last-Modified`/`If-Modified-Since`) skipping unchanged pages, 404/410 removal, `watch_interval` re-crawl via `refresh`.
- **Databases (read-only)**: `sqlite:///path.db` and `postgres://user:pass@host:5432/db`. `--table`, `--query` (SELECT/WITH only; write keywords rejected), `--db-url`, `--url-env NAME` for credentials from env. Large tables are chunked into markdown tables with column headers. Passwords are redacted from stored metadata, errors, and output. `mysql://` is not supported in this build and returns a clear error.
- **Connectors**: ingestion is routed through `src/connectors` (`Connector` trait + registry). Built-ins cover local files/dirs, HTTP/URLs/sites/feeds/sitemap, git, sqlite/postgres, and UpNote. New sources can be added as external CLI plugins without rebuilding openkb. An example `file://` plugin lives at `plugins/openkb-connector-file` (`OPENKB_CONNECTOR_DIR=$PWD/plugins openkb add file:///path/to/notes --to resources/notes --watch-interval 60`); see `plugins/README.md`.
- **UpNote**: `openkb add upnote:// --to resources/upnote --watch-interval 60` (or `upnote://<space>`, or an explicit backup/Markdown path). Resolves the newest macOS account under the UpNote backup container, defaults to `General Space`, excludes `trash` and `.DS_Store`, and stores `kind=upnote`. Override the backup root with `OPENKB_UPNOTE_BACKUP_DIR`.
- **Options**: `--connector <id>` selects a built-in or plugin; repeatable `--option key=value` (JSON values parsed when valid) passes connector-specific params. In `sources.yaml` use `connector: <id>` (alias `type:`) and `params: { key: value }`; MCP/REST use `connector` and `params` JSON fields.
- **External plugins**: an executable named `openkb-connector-<id>` in `$OPENKB_CONNECTOR_DIR`, `~/.config/openkb/connectors/`, or `PATH` (or an explicit executable path passed as `connector`). It reads one JSON request from stdin (`protocol`, `action: "sync"`, `connector`, `source`, `target`, `options`, `params`, `previous` state) and writes NDJSON events to stdout:
  - `{"type":"file","path":"notes/a.md","content":"..."}` or `content_base64`
  - `{"type":"delete","path":"notes/old.md"}`
  - `{"type":"meta","kind":"...","canonical":...,"etag":...,"last_modified":...,"content_hash":...,"state":{...}}`
  Paths are relative to the resource target and cannot escape it. Non-zero exit fails the ingest with stderr in the error. Emitted `state`, `etag`, `last_modified`, and `content_hash` are persisted and passed back as `previous` on `watch_interval` refreshes.
- **Indexing**: ingest/refresh syncs VFS resource documents into the FTS5/BM25/embedding index (`sync_vfs_index`), and server boot indexes VFS resources alongside `SEARCH_ROOT`.

## Architecture (Clean Architecture)

`cli` → `server` (MCP stdio/HTTP, REST) → handlers/use-cases → domain modules (`memory_blocks`, `peers`, `semantic`, `hybrid`, `reranker`, `query_expansion`, `chunker`, `context_tree`, `memory_search`). Collector/loader (`resources`, `connectors`, `vfs`, `skills`) moved to harness-service; openkb keeps storage/search/recall and existing VFS data. → infrastructure (`rusqlite`, `reqwest`, `postgres`). Dependencies point inward only.

## Compared to OpenViking and QMD

| Capability | openkb | OpenViking | QMD |
| --- | --- | --- | --- |
| Hybrid retrieval | BM25 + FTS5 + vector + RRF + reranker + rank-aware blending | vector + keyword | BM25/vector + reranker + typed expansion |
| Query expansion | lex/vec/hyde variants with weighted RRF (opt-in) | limited | yes |
| Memory blocks | 2,383+ blocks, recall/distill/handoff, decay/consolidation | yes | session indexing |
| VFS/resources | legacy stored resources only (ingestion/connectors moved to harness-service) | read-only/legacy | local docs |
| Skills/peers | loader retired to harness-service; peer registry remains | peers only | peers docs |
| Transports | stdio MCP + HTTP MCP + REST + CLI | MCP via plugin proxy | stdio MCP + HTTP daemon |
| Zero-config models | local omlx auto-discovery + graceful BM25 fallback | server deployment | local models |

## Testing

```bash
cargo test
```

Unit/integration tests are hermetic: local TCP mock servers for HTTP/rerank/crawler, local sqlite fixtures for DB ingestion, temp dirs for VFS/memory.
