---
name: openkb
description: Local knowledge and memory engine. Use for questions about project docs, past decisions, preferences, error patterns, or session memory; search first, then fetch full content with openkb_get before answering.
---

# openkb — local knowledge & memory engine

Use `openkb` whenever an answer depends on **stored knowledge** rather than the current prompt: documentation, resources ingested from files/URLs/sites/databases, past decisions, user preferences, error patterns, or prior session snapshots.

## When to use

- **Session start**: call `openkb_memory` with `{"action":"recall","trigger":"session_start"}` (or run `openkb memory recall --trigger session_start`) to load snapshots, preferences, error patterns, and PDCA state.
- **Questions about docs / past work**: call `openkb_search` (fast, structured) or `openkb_query` (best quality: lex/vec/hyde expansion + RRF + reranker).
- **Need full text / exact lines / a chunk**: call `openkb_get` on the URI/path/id/label returned by search.
- **New knowledge to ingest**: `openkb_add` / `openkb add` for local files/directories, URLs, crawled sites, sitemap/RSS feeds, sqlite/postgres, UpNote (`upnote://`), or external connector plugins (`connector` + `params`).
- **Discover what exists**: `openkb_list` with `kind: resources|docs|memory|all`.
- **Durable facts**: `openkb_memory` with `action: remember` (or `set`), `distill`, or `handoff`.

## When NOT to use

- Do not call `openkb_get` to discover unknown items — search or list first.
- Do not use `openkb_add` for reading or deleting data.
- Do not answer from snippets alone: snippets are truncated previews. Call `openkb_get` and cite the source path/URI when accuracy matters.
- Do not store secrets or credentials in memory blocks.

## Workflow (search → get → answer)

1. `openkb_search` / `openkb_query` → collect candidate `id` / `uri` / `path` / `snippet` / `score` / `metadata.context`.
2. Pick the top candidates and call `openkb_get` (optionally `lines` or `chunk`) to read the authoritative text and metadata.
3. Answer using the fetched content and cite `path`/`uri`/`label`.
4. If you learn something durable (decision, preference, error pattern), call `openkb_memory` `remember` with clear `label`, `description`, `content`, `tags`.

## Connecting (HTTP daemon default)

openkb runs as a single shared local HTTP MCP daemon: `http://127.0.0.1:7777/mcp` (macOS launchd service `com.openkb.serve`, KeepAlive). stdio `openkb serve` is a fallback only.

```bash
openkb daemon install      # install/load launchd service
openkb daemon status       # launchd + pidfile + port
openkb daemon restart
openkb serve --http --daemon --status / --stop / --restart
```

Client configs: opencode `{"type":"remote","url":"http://127.0.0.1:7777/mcp"}`; Claude Code `{"type":"http","url":"http://127.0.0.1:7777/mcp"}`; Codex `[mcp_servers.openkb] url = "http://127.0.0.1:7777/mcp"`; Gemini `{"httpUrl":"http://127.0.0.1:7777/mcp"}`. The streamable `/mcp` endpoint supports `Accept: application/json, text/event-stream`, SSE, `Mcp-Session-Id`, and protocol versions `2024-11-05`/`2025-03-26`/`2025-06-18`.

## MCP tools

| Tool | Purpose | Example arguments |
| --- | --- | --- |
| `openkb_search` | Structured hybrid search over documents + memory | `{"query":"login error pattern","collection":"all","top_k":5}` |
| `openkb_query` | Expansion + RRF + rerank one-shot search | `{"query":"how to deploy","top_k":5,"expand":true,"query_weight":2.0}` |
| `openkb_get` | Full content by id, file path, `file://` URI, or label (lines/chunk) | `{"target":"~/Documents/guide.md","lines":"1:80"}` |
| `openkb_add` | Ingest file/dir/URL/site/feed/DB | `{"source":"https://example.com","site":true,"depth":1,"max_pages":20}` |
| `openkb_list` | List resources/docs/memory | `{"kind":"resources","limit":20}` |
| `openkb_memory` | Memory actions incl. remember/recall/distill/handoff | `{"action":"remember","label":"UserPref_x","content":"..."}` |

Legacy tools `search`, `memory`, `system`, `ctx_execute`, `ctx_fetch`, `workspace` remain available.

## CLI examples

```bash
openkb query "how to deploy the service" --top-k 5 --json
openkb search "error pattern" --collection memory --mode hybrid
openkb get ~/Documents/guide.md --lines 20:60 --json
openkb add notes.md --description "project notes" --tags '["docs"]'
openkb add https://example.com --site --depth 1 --max-pages 20 --delay-ms 500
openkb add --db-url sqlite:///tmp/app.db --table users --description "users"
openkb add upnote:// --to resources/upnote --watch-interval 60
openkb add --connector myplugin --option bucket=notes source://value --to resources/notes
openkb list resources --json
openkb memory recall --trigger session_start
openkb memory set --label ErrorPattern_x --content "..." --tags '["error-pattern"]'
openkb doctor --json
openkb serve --http --daemon --port 7777
openkb daemon status
```

## Memory write rules

- Use stable, descriptive labels: `ErrorPattern_*`, `UserPref_*`, `Reflexion_*`, `Handoff_*`, `Analysis_*`, `SessionSnapshot_latest`.
- Set `tags` such as `["error-pattern"]`, `["user-preference"]`, `["session-snapshot"]` so recall can find them.
- Keep `SessionSnapshot_latest` concise (< 2000 chars) and overwrite it at phase changes.
- Record corrections immediately with `ErrorPattern_*` blocks.
- To verify a prediction/learning later, set `prediction`, `verify_by` (YYYY-MM-DD or RFC 3339), and leave `outcome` unset or `"pending"` until checked. `openkb doctor` reports due items; record the result with `openkb memory update --label <label> --outcome "confirmed|refuted|..."`.

## References

- `references/mcp-setup.md` — per-client MCP setup (Claude Code, Claude Desktop, Codex, Gemini CLI, OpenCode).
