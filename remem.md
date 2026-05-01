# MCP Memory — Technical Reference

> Current-state documentation for the local MCP memory subsystem.
> Source of truth: `src/remem/src/remem/` and `opencode.json`.
> **CLI Reference**: Load the `remem` skill for the full CLI command reference (`remem memory`, `remem search`, `remem system`).

---

## 1. What It Is

MCP Memory is a custom, local-only [Model Context Protocol](https://spec.modelcontextprotocol.io/) server that gives OpenCode agents persistent search and memory capabilities without any external service dependency. It runs as a stdio subprocess managed by OpenCode and exposes three MCP tools — `search`, `memory`, and `system` — all backed by SQLite databases and a local Ollama embedding model.

Its primary purpose: let agents find files, recall past decisions, store error patterns, log events, and onboard onto new projects — all within a single, self-contained process. It serves a dual role as both a **search corpus** (finding code and documentation) and an **operational memory layer** (recalling agent state, patterns, analyses, and handoffs across sessions).

---

## 2. Architecture Overview

```
opencode.json (MCP config)
  └─► uv run --directory ./src/remem python -m remem --search-root "$(pwd)" --embedding-model bge-m3:latest
        └─► FastMCP("memory", lifespan=lifespan)
              ├── search()        ← Unified search across collections
              ├── memory()        ← Memory block CRUD + retention + relationships
              └── system()        ← Directory indexing + project onboarding
```

### Major Modules

| Module | Responsibility |
|--------|---------------|
| `server.py` | FastMCP tool registration, lifespan (startup/shutdown), request routing |
| `hybrid.py` | Reciprocal Rank Fusion of BM25 + FTS5 + semantic results |
| `bm25.py` | In-memory BM25 with Unicode-aware (Korean + ASCII) tokenization |
| `fts5.py` | SQLite FTS5 with trigram + porter-stemmed dual tables; supports `table_prefix` for sharing a single DB file |
| `semantic.py` | Embedding-based vector search via Ollama + sqlite-vec |
| `vector_store.py` | SQLite-backed embedding cache with cosine distance search |
| `memory_blocks.py` | `MemoryBlockStore` — SQLite-backed named blocks with retention lifecycle, relationship graph, similarity merge, and capacity enforcement |
| `indexer.py` | `FileIndexer` — walks project tree, produces `Document` objects with chunking |
| `chunker.py` | Markdown-aware text splitter + JSON tree walker |
| `tokenizer.py` | Korean (kiwipiepy) + CJK + ASCII tokenizer |
| `fuzzy.py` | Vocabulary-based Levenshtein corrector for misspelled queries |
| `reranker.py` | Cross-encoder reranking via flashrank (`ms-marco-MiniLM-L-12-v2`) |
| `watcher.py` | `watchdog`-based filesystem observer that live-updates indices |
| `onboarding.py` | Project type detection, structure scanning, convention extraction |
| `types.py` | Shared dataclasses: `Document`, `SearchResult`, `HybridResult` |
| `_common.py` | YAML frontmatter parser (with PyYAML-free fallback) |

### SQLite Consolidation

Memory search previously used three separate SQLite files (`memory.sqlite` for blocks, `memory-index.sqlite` for FTS5, `memory-embeddings.sqlite` for vectors). These have been consolidated into a single `memory.sqlite` file:

- **FTS5** uses `table_prefix="mem_"` to coexist in the same DB as the blocks table.
- **VectorStore** opens `memory.sqlite` directly for embeddings.
- **Migration**: On startup, `_migrate_old_memory_files()` deletes the old derivative files (`memory-index.sqlite`, `memory-embeddings.sqlite`) since they are rebuilt from the authoritative block data.

The document search engine still uses its own files (`index.sqlite`, `embeddings.sqlite`).

---

## 3. Startup & Runtime Flow

### 3.1 Launch

OpenCode reads `opencode.json` → spawns the MCP server as a stdio child process:

```
sh -c "exec uv run --directory .../src/remem python -m remem \
       --search-root \"$(pwd)\" --embedding-model bge-m3:latest"
```

`__main__.py` parses CLI args, injects them as module-level sentinels (`_cli_search_root`, `_cli_embedding_model`), then calls `mcp.run(transport="stdio")`.

### 3.2 Lifespan Initialization (synchronous portion)

Inside `lifespan()`:

1. **Config resolution** — CLI arg > env var > default. Search root, DB path, embedding model, Ollama base URL, reranker toggle.
2. **MemoryBlockStore** created — opens `~/.cache/opencode-remem/memory.sqlite`, runs schema migration (adds `importance`, `frequency`, `last_accessed`, `archived`, `related_to`, `archived_at` columns if missing).
3. **Default blocks seeded** — currently only `a2a_queue` (agent-to-agent communication).
4. **File indexing** — `FileIndexer` walks the configured search root, producing `Document` objects with chunking for files over 2 KB. Directories matching exclusion patterns (`types.EXCLUDED_DIRS`) are skipped automatically.
5. **OllamaEmbeddingClient** created — configured for the local Ollama-compatible endpoint (default `http://localhost:11434/v1`). No HTTP connection is made at this point; the actual connection happens lazily on the first embedding request.
6. **Document HybridSearch engine** initialized with its own FTS5 (`index.sqlite`) + VectorStore (`embeddings.sqlite`).
7. **Old memory files migrated** — `_migrate_old_memory_files()` deletes stale `memory-index.sqlite` and `memory-embeddings.sqlite`.
8. **Memory HybridSearch engine** initialized — uses `memory.sqlite` with `table_prefix="mem_"` for FTS5 and a shared VectorStore.
9. **Background task** spawned — runs incremental FTS5 indexing, builds BM25 index, sets up fuzzy corrector, starts filesystem watchers.

Each search engine uses `open_only()` (opens FTS5 DB without full re-index) so the server becomes responsive before the background task completes.

### 3.3 Degraded Mode

If the `sqlite-vec` extension cannot be loaded, the failure is handled inside `VectorStore` at construction time. Search engines can still initialize normally — they simply receive a `VectorStore` whose vector operations are unavailable. At query time, vector-backed semantic retrieval returns empty results, and hybrid search effectively relies on non-semantic engines (FTS5 + BM25).

Ollama availability is **not** checked at startup. The `OllamaEmbeddingClient` is created during initialization, but actual connections to the Ollama API are made lazily — only when an operation actually requests embeddings (e.g., semantic query execution, add/update flows that compute embeddings, or watcher-triggered embedding updates). If Ollama is unreachable at that point, `embed()` calls fail, semantic results return empty, and the search pipeline gracefully falls back to its non-semantic engines.

### 3.4 Tool Call Flow

```
Agent calls search(query="...", collection="documents", mode="hybrid")
  → server.search() dispatches to _search_documents()
    → HybridSearch.search(query, limit)
      → asyncio.gather(BM25.search, FTS5.search, SemanticSearch.search)
      → RRF fusion → proximity boost → rerank (flashrank) → snippet extraction
    → format results → return markdown string to agent
```

### 3.5 Shutdown

`lifespan()` finally block: cancels background task, stops file watchers, closes all HybridSearch/VectorStore/MemoryBlockStore connections.

---

## 4. Tool Reference

### 4.1 `search()`

Unified search across documents and memory.

| Parameter | Type | Default | Description |
|-----------|------|---------|-------------|
| `query` | str | `""` | Search query |
| `collection` | str | `"documents"` | `"documents"`, `"memory"`, or `"all"` |
| `mode` | str | `"hybrid"` | `"hybrid"`, `"bm25"`, `"semantic"` (documents only) |
| `limit` | int | `5` | Max results (capped at 100) |
| `doc_id` | str? | `None` | Retrieve a specific document by ID |
| `tags` | list[str]? | `None` | Filter by tags (**memory only**) |
| `min_importance` | float? | `None` | Minimum importance threshold (memory) |
| `max_age_days` | int? | `None` | Maximum age filter (memory) |
| `decay_aware` | bool | `False` | Apply temporal decay scoring (memory) |

**Hybrid search pipeline** (documents collection):
1. BM25, FTS5 (trigram + porter), and semantic search run concurrently
2. Results fused via Reciprocal Rank Fusion (k=60)
3. Multi-term queries get proximity boosting
4. Top-20 candidates reranked by flashrank cross-encoder
5. Snippets extracted around first matching term
6. If zero results, fuzzy correction retries the query

**Default path exclusions** (documents collection): search results exclude paths matching `SEARCH_EXCLUDED_PATH_PATTERNS` — currently `/skills/` and `/agents/` — to reduce noise from skill and agent instruction files. Pass an explicit `path_excludes` override to change this behavior.

**Memory search** over-fetches 3x the limit, then filters by tags/importance/age/decay, tracks access frequency on matched blocks.

### 4.2 `memory()`

Memory block operations with 16 actions routed via `action` parameter.

| Action | Required Params | Description |
|--------|----------------|-------------|
| `get` | `label` | Retrieve block (auto-increments access frequency) |
| `set` | `label`, `content` | Create/update block (+ optional `importance`, `tags`, `scope`, `related_to`, `memory_type`, `durability`) |
| `delete` | `label` | Delete block (fails on read-only blocks) |
| `list` | — | List blocks, supports `scope`, `tags`, `decay_aware`, `min_importance`, `include_archived`, `memory_type`, `include_event_logs` |
| `search` | `query` | Hybrid search over memory blocks with optional tag/importance/decay filters |
| `update` | `label` | Append content or update metadata on existing block |
| `replace` | `label`, `old_str`, `new_str` | Find-and-replace within a block's content |
| `recall` | `trigger` (or `query`) | One-call structured recall by trigger (`session_start`, `before_task`, `before_delegate`, `on_failure`). Returns categorized sections of memory blocks. |
| `handoff` | `label`, `content` | Create a handoff block for agent-to-agent communication (`memory_type=handoff`, `durability=transient`). Supports `related_to` for source links. |
| `distill` | `label`, `content` | Store a reusable analysis block (`memory_type=analysis`, `durability=candidate`, `importance=0.7`). Supports `related_to` for source provenance links. |
| `promote` | `label`, `content`(=durability) | Promote a block's durability level (`transient` → `candidate` → `durable`). The `content` parameter is repurposed as the target durability value. |
| `consolidate` | — | Full lifecycle sweep: decay archival → similarity dedup with content merge → capacity enforcement → purge expired |
| `stats` | — | Return health metrics: total, active, archived, capacity usage, retention health, purge-eligible count, top patterns |
| `related` | `label` | Return 1-hop related blocks (forward + reverse `related_to` references) |
| `unarchive` | `label` | Resurrect an archived block (set `archived=0`, clear `archived_at`, reset `last_accessed`) |
| `log` | — | **Removed** — returns error. Was never audit-safe (mutable blocks). Use `set` with `tags=["event-log"]` instead. |

**Key memory block properties**: `label` (PK), `content`, `description`, `scope` (global/project), `project`, `tags` (JSON array), `limit` (max chars, default 5000), `read_only`, `importance` (0.0–1.0, default 0.5), `frequency`, `last_accessed`, `archived`, `archived_at`, `related_to` (JSON array of `{label, relation}` objects), `memory_type` (default `general`), `durability` (default `transient`).

**Memory types** (auto-inferred from label prefix or tags when not set explicitly):

| Type | Label Prefix | Description |
|------|-------------|-------------|
| `error-pattern` | `ErrorPattern_*` | Mistakes and prevention rules |
| `reflexion` | `Reflexion_*` | Self-critique / lessons learned |
| `session-snapshot` | `SessionSnapshot_*` | Session state for continuity |
| `user-preference` | `UserPref_*` / `UserPreference_*` | User-specified preferences |
| `analysis` | — | Distilled insights (defaults to `candidate` durability, importance 0.7) |
| `handoff` | — | Agent-to-agent communication blocks |
| `event-log` | `EventLog_*` | Audit trail (excluded from active retrieval by default) |
| `general` | — | Default for unrecognized labels |

**Durability levels** (controls retention behavior):

| Level | Description |
|-------|-------------|
| `transient` | Default. Subject to normal decay and archival. |
| `candidate` | Intermediate. Default for `analysis` type. Subject to review before promotion. |
| `durable` | Protected from auto-archival. Equivalent to protected tags. |

**Event-log exclusion**: Blocks with `memory_type='event-log'` are excluded from `list`, `list_with_decay`, and `recall` results by default. Pass `include_event_logs=True` to opt in. Direct `memory_type='event-log'` filter overrides the exclusion.

**Decay formula**: `decay_score = importance * exp(-0.03 * age_days)`

**Retention formula**: `retention_score = importance * exp(-0.03 * age_since_last_accessed) + min(frequency / 20, 0.3)`

---

## 5. Retention Lifecycle

Memory blocks follow a three-phase lifecycle: **Active → Archived → Deleted**.

### 5.1 Phase 1 — Retention Score + Capacity Enforcement (Implemented)

- **Retention score** extends the decay formula with a frequency survival bonus: `retention_score = decay_score + min(frequency / 20, 0.3)`.
- **Decay-based archival**: `consolidate()` archives active blocks whose retention score falls below the threshold (default 0.1).
- **Capacity limits**: configurable via environment variables — `MEMORY_MAX_ENTRIES` (default 2000), `MEMORY_MAX_BYTES` (default 10 MB). Enforced both during `consolidate()` and after each `set()` call.
- **Protected tags**: blocks tagged `user-preference`, `protected`, or `pinned` are exempt from automatic archival and deletion. Read-only blocks are also exempt.
- **Stats**: `memory(action="stats")` reports capacity usage, retention health (avg/min/max scores, at-risk count), and purge-eligible count.

### 5.2 Phase 2 — Grace Period + Hard Delete (Implemented)

- **`archived_at` column**: set when a block is archived, used to calculate grace period.
- **`purge_expired()`**: permanently deletes archived blocks that have been archived longer than the grace period (default 30 days via `MEMORY_PURGE_GRACE_DAYS`) and are not protected.
- **Called automatically** from within `consolidate()` after decay archival and similarity dedup.
- Safety: never purges read-only or protected-tag blocks.

### 5.3 Phase 3 — Pinned Resurrection (Implemented)

- **`unarchive` action**: `memory(action="unarchive", label="...")` restores an archived block — sets `archived=0`, clears `archived_at`, resets `last_accessed` to now.
- **Agents** are shown an unarchive hint when retrieving an archived block via `get`.

### Lifecycle Diagram

```
              ┌──────────────────────────────────────────┐
              │                ACTIVE                     │
              │  retention_score >= archive_threshold     │
              └──────────┬───────────────────────────────┘
                         │ retention_score < 0.1
                         ▼
              ┌──────────────────────────────────────────┐
              │              ARCHIVED                     │
              │  archived=1, archived_at set              │
              │  Still retrievable; shown with hint       │
              │  unarchive → back to ACTIVE               │
              └──────────┬───────────────────────────────┘
                         │ archived_at older than grace period (30d)
                         │ AND NOT protected
                         ▼
              ┌──────────────────────────────────────────┐
              │              DELETED                      │
              │  Row permanently removed from SQLite      │
              └──────────────────────────────────────────┘
```

---

## 6. Similarity Merge (Dedup)

Consolidation includes a similarity-based deduplication step that runs after decay-based archival.

### How It Works

1. Active blocks are grouped by **label prefix** (e.g., all `ErrorPattern_*` blocks form one group).
2. Within each group, blocks are compared using `SequenceMatcher` content similarity.
3. When similarity exceeds the threshold (default 0.8), the lower-retention block is archived.
4. **Content merge** (Phase 2, default on): before archiving the duplicate, unique lines from it are appended to the survivor block. A `related_to` link with relation `"merged_from"` is added to the survivor, preserving provenance.
5. Content merge can be disabled by passing `merge_content=False` to `consolidate()`.

### `consolidate()` Return Value

```python
{
    "archived_count": <int>,       # total archived (decay + dedup + capacity)
    "total_evaluated": <int>,      # blocks evaluated
    "decay_threshold": <float>,    # threshold used
    "dedup_archived_count": <int>, # archived via similarity
    "merge_count": <int>,          # content merges performed
    "purged_count": <int>,         # permanently deleted (past grace period)
}
```

---

## 7. Learning Loop

The memory system includes a frequency/importance feedback loop that rewards actively-used blocks.

### Access Tracking

- Every `get`, `search` hit, and `memory(action="search")` match calls `increment_frequency()`, which bumps `frequency` and updates `last_accessed`.
- `touch_block()` provides a lightweight alternative (no full content read).

### Auto-Escalation

When a block's access frequency crosses specific thresholds, its importance is automatically bumped:

| Frequency Threshold | Importance Bump |
|---------------------|-----------------|
| 10 | +0.05 |
| 25 | +0.05 |
| 50 | +0.05 |

Importance is capped at 0.95 and never lowered. This creates a virtuous feedback loop:

```
Useful block → retrieved by search → frequency++ → importance↑ → higher retention → stays alive longer
Useless block → never retrieved → frequency=0 → lower retention → archived → eventually deleted
```

---

## 8. Relationship Graph (MVP)

Memory blocks support lightweight directed relationships via the `related_to` field.

### Data Model

Each block has an optional `related_to` column (JSON array of `{label, relation}` objects):

```json
[
  {"label": "ErrorPattern_2603280900_login", "relation": "addresses"},
  {"label": "Reflexion_2603281000_auth", "relation": "merged_from"}
]
```

### Querying Relationships

`memory(action="related", label="...")` returns 1-hop connections in both directions:

- **Outgoing** (`→`): this block's `related_to` references
- **Incoming** (`←`): other blocks whose `related_to` references this block

This is a reverse-index scan — no separate graph table exists.

### Setting Relationships

Pass `related_to` when creating or updating a block:

```python
memory(action="set", label="Reflexion_2603281000_auth",
       content="...",
       related_to=[{"label": "ErrorPattern_2603280900_login", "relation": "addresses"}])
```

The similarity-merge system automatically adds `"merged_from"` relationships when deduplicating blocks.

---

## 9. Preference Auto-Store

A TypeScript hook (`plugins/hooks/processing/preference-detector.ts`) detects user preference signals in messages and auto-stores them to MCP memory. It runs as a processing hook within OpenCode's plugin system (separate from the MCP server itself).

**Detection**: regex patterns matching phrases like "use X instead of Y", "always use ...", "I prefer ...", "don't use ...".

**Storage**: detected preferences are written to memory blocks with `tags=["user-preference"]`, which makes them protected from automatic retention sweeps.

---

## 10. Storage Layout

```
~/.cache/opencode-remem/
  ├── index.sqlite          # FTS5 document index (trigram + porter tables)
  ├── embeddings.sqlite     # Vector embeddings cache for documents (sqlite-vec)
  └── memory.sqlite         # Memory blocks + FTS5 (mem_ prefixed tables) + vector embeddings
```

> **Migration note**: The old separate files `memory-index.sqlite` and `memory-embeddings.sqlite` are automatically deleted on startup. Their data is rebuilt from memory blocks into the consolidated `memory.sqlite`.

### Schema Migration

- **`MemoryBlockStore._migrate_schema()`** safely adds new columns (`importance`, `frequency`, `last_accessed`, `archived`, `related_to`, `archived_at`) via `ALTER TABLE ... ADD COLUMN` — no-op if column already exists.
- **FTS5 column migration**: `FTS5Search.open()` adds `modified_at` and `content_type` columns to the documents table if missing.

All SQLite databases use WAL journal mode for concurrent read/write safety.

### Capacity Configuration

| Environment Variable | Default | Description |
|----------------------|---------|-------------|
| `MEMORY_MAX_ENTRIES` | `2000` | Maximum active (non-archived) blocks |
| `MEMORY_MAX_BYTES` | `10485760` (10 MB) | Maximum total content size of active blocks |
| `MEMORY_PURGE_GRACE_DAYS` | `30` | Days an archived block survives before permanent deletion |

---

## 11. Key Strengths

1. **Fully local** — no cloud dependency; all data stays on disk under `~/.cache/` and `~/.config/`.
2. **Dual-purpose** — serves as both a search corpus (finding code/docs) and an operational memory layer (agent state, handoffs, analyses, patterns).
3. **Three-engine hybrid search** — BM25 + FTS5 (trigram + porter) + semantic embeddings, fused with RRF and optionally reranked.
4. **Multilingual tokenization** — Korean morpheme analysis (kiwipiepy), CJK character matching, and standard ASCII tokenization in a single pipeline.
5. **Component-level graceful degradation** — if `sqlite-vec` fails to load, only vector-backed semantic search becomes unavailable; the server and all search-engine initialization still proceed normally. Ollama outages are similarly scoped: the client is configured at startup but connects lazily, so an unreachable Ollama only affects operations that request embeddings (semantic queries, add/update flows, or watcher-triggered updates), not server initialization.
6. **Full retention lifecycle** — decay scoring, frequency tracking, importance weighting, automatic consolidation (archival → similarity dedup → capacity enforcement → grace-period purge).
7. **Memory taxonomy** — formal `memory_type` classification (8 types) with auto-inference from label prefix, plus `durability` levels (transient/candidate/durable) for lifecycle control.
8. **Structured recall** — one-call `recall` action returns categorized memory blocks by trigger context (session_start, before_task, before_delegate, on_failure).
9. **Agent handoffs** — `handoff` action creates typed blocks for agent-to-agent communication with relationship links.
10. **Analysis distillation** — `distill` action stores reusable insights with source provenance and elevated durability.
11. **Self-improving memory** — frequency/importance learning loop auto-escalates blocks that agents actually use; stale blocks naturally decay and are eventually deleted.
12. **Relationship graph** — lightweight `related_to` field with bidirectional traversal, automatically populated during similarity merges.
13. **Live file watching** — `watchdog` observers detect file changes and incrementally update all search indices.
14. **Incremental indexing** — FTS5 only processes new/changed/deleted documents, avoiding full re-index on every startup.
15. **Cross-encoder reranking** — flashrank's `ms-marco-MiniLM-L-12-v2` model improves precision on top results.
16. **Fuzzy correction** — misspelled queries automatically corrected via vocabulary-based Levenshtein distance.
17. **Consolidated storage** — memory blocks, FTS5 index, and vector embeddings share a single `memory.sqlite` file.
18. **Event-log isolation** — event-log blocks excluded from active retrieval by default, keeping audit trail separate from operational memory.

---

## 12. How Agents Use It

> Agents use the `remem` CLI for memory operations. For document/code search, use `Grep`/`Glob`/`Read` tools directly. Load the `remem` skill for full CLI reference.

### Session Initialization

At every session start, agents load context. The preferred one-call approach:

**CLI:**
```bash
remem memory recall --trigger session_start --project "<auto>"
```

**MCP tool (equivalent):**
```python
memory({ action: "recall", trigger: "session_start", project: "<auto>" })
```

This returns a structured pack with snapshots, error patterns, preferences, reflexions, and analyses.

> **Targeted queries**: For debugging or finer control, individual `remem search` and `remem memory search` calls remain available (e.g., `remem search --query "..." --mode bm25 --collection memory` or `remem memory search --query "..." --tags '["..."]' --decay-aware`). For document/code search, use `Grep`/`Glob`/`Read` tools. Prefer one-call recall for routine session initialization.

### Pre-Delegation Context Loading

Before handing off to another agent:

**CLI:**
```bash
remem memory recall --trigger before_delegate --project "<auto>"
```

Optionally persist a handoff block for the receiving agent:

**CLI:**
```bash
remem memory handoff --label "Handoff_dev_to_qa" \
  --content "Task: auth module, Changes: src/auth.py, Context: ..." \
  --related-to '[{"label": "ErrorPattern_2604021000_auth", "relation": "references"}]'
```

**MCP tool (equivalent):**
```python
memory({
  action: "handoff",
  label: "Handoff_dev_to_qa",
  content: "Task: auth module, Changes: src/auth.py, Context: ...",
  related_to: [{"label": "ErrorPattern_2604021000_auth", "relation": "references"}]
})
```

### Error Pattern Recording

When a mistake occurs, agents immediately store it:

**CLI:**
```bash
remem memory set --label "ErrorPattern_2603311200_stale-index" \
  --content "Trigger: ...\nMistake: ...\nRule: ...\nProject: opencode" \
  --importance 0.7 --tags '["error-pattern", "indexing"]'
```

**MCP tool (equivalent):**
```python
memory({
  action: "set",
  label: "ErrorPattern_2603311200_stale-index",
  content: "Trigger: ...\nMistake: ...\nRule: ...\nProject: opencode",
  importance: 0.7,
  tags: ["error-pattern", "indexing"]
})
```

### Distilling Reusable Insights

After learning something that transcends a specific task (patterns, strategies, integration knowledge):

**CLI:**
```bash
remem memory distill --label "Analysis_auth_patterns" \
  --content "Synthesized: auth module uses JWT with refresh tokens..." \
  --related-to '[{"label": "ErrorPattern_2603311200_auth", "relation": "distilled_from"}, {"label": "Reflexion_2603311300_auth", "relation": "distilled_from"}]'
```

**MCP tool (equivalent):**
```python
memory({
  action: "distill",
  label: "Analysis_auth_patterns",
  content: "Synthesized: auth module uses JWT with refresh tokens...",
  related_to: [
    {"label": "ErrorPattern_2603311200_auth", "relation": "distilled_from"},
    {"label": "Reflexion_2603311300_auth", "relation": "distilled_from"}
  ]
})
```

For high-value analyses, promote to durable:

**CLI:**
```bash
remem memory promote --label "Analysis_auth_patterns" --content durable
```

**MCP tool (equivalent):**
```python
memory({ action: "promote", label: "Analysis_auth_patterns", content: "durable" })
```

### Journal Logging (PDCA Cycles)

`memory(action="log")` has been removed because mutable memory blocks are not audit-safe. Use `remem memory set` directly instead:

**CLI:**
```bash
remem memory set --label "EventLog_YYMMDDHHmm_pdca-feature-x" \
  --content "# PDCA: remem startup fix\n\nPhase: DO\nResult: SUCCESS\nLearnings: ..." \
  --tags '["event-log", "remem"]' --importance 0.3
```

**MCP tool (equivalent):**
```python
memory({
  action: "set",
  label: "EventLog_YYMMDDHHmm_pdca-feature-x",
  content: "# PDCA: remem startup fix\n\nPhase: DO\nResult: SUCCESS\nLearnings: ...",
  tags: ["event-log", "remem"],
  importance: 0.3
})
```

> **Note**: Event-log blocks are excluded from `list`, `recall`, and `list_with_decay` results by default. Pass `include_event_logs=True` (MCP) or `--include-event-logs` (CLI) to retrieve them explicitly.

### Consolidation & Health Check

**CLI:**
```bash
remem memory consolidate   # decay archival + similarity dedup + capacity enforcement + purge expired
remem memory stats         # capacity, retention health, purge-eligible count
```

**MCP tool (equivalent):**
```python
memory({ action: "consolidate" })  # decay archival + similarity dedup + capacity enforcement + purge expired
memory({ action: "stats" })         # capacity, retention health, purge-eligible count
```

### Relationship Traversal

**CLI:**
```bash
remem memory related --label "ErrorPattern_2603280900_login"
```

**MCP tool (equivalent):**
```python
memory({ action: "related", label: "ErrorPattern_2603280900_login" })
# Returns: → Reflexion_2603281000_auth (addresses), ← ErrorPattern_2603280900_merged (merged_from)
```

### Resurrecting Archived Blocks

**CLI:**
```bash
remem memory unarchive --label "ErrorPattern_old_but_needed"
```

**MCP tool (equivalent):**
```python
memory({ action: "unarchive", label: "ErrorPattern_old_but_needed" })
```

---

## 13. Operational Caveats & Known Limitations

1. **Ollama must be running** for semantic search and embedding generation. The Ollama client connects lazily (not at startup), so a downed Ollama does **not** prevent initialization. Failures surface later — when an operation requests embeddings — and `embed()` calls cannot reach the Ollama API. In that case, semantic results return empty and the search pipeline falls back to FTS5 (+ BM25 if ready).
2. **BM25 is not immediately available** — it is built in a background task after startup. Queries during this window use FTS5 + semantic only. The response includes a status note.
3. **`sqlite-vec` extension required** — if it fails to load (platform/build issue), vector search is **disabled**: `VectorStore.search()` returns empty results. Semantic search produces no results and the hybrid pipeline relies on FTS5 + BM25 only.
4. **Embedding model must be pulled first** — `ollama pull bge-m3:latest` (or the configured model). A missing model causes embedding failures.
5. **Memory block content is truncated** to the block's `limit` (default 5000 chars) on write.
6. **Similarity-based merge is lossy** — when deduplicating, unique lines from the duplicate are appended to the survivor, but the original block structure is lost. The `merged_from` relationship in `related_to` preserves provenance.
7. **Purge is irreversible** — blocks deleted by `purge_expired()` are permanently removed from SQLite. The grace period (default 30 days) is the safety window. Use `unarchive` to rescue blocks before the grace period expires.
8. **Relationship graph is 1-hop only** — `memory(action="related")` traverses one level of forward and reverse references. No multi-hop graph traversal or transitive closure is available.
9. **Event logs** should be stored via `memory(action="set")` with `tags=["event-log"]` and importance=0.3, so they naturally decay and can be archived by consolidation. The former `memory(action="log")` shorthand has been removed.
10. **File watcher scope** — a watcher is started for the search root. Directories added via `system(action='index')` get their own watcher.
11. **Concurrent access** is protected by per-collection `asyncio.Lock`s (`_index_lock`, `_memory_lock`), but the SQLite connections themselves are single-threaded per store.
12. **No remote sync** — all storage is local to the machine. There is no replication or backup mechanism built in.
13. **Preference detector** runs as a separate TypeScript hook in the OpenCode plugin system, not within the MCP server process. It writes to MCP memory via SQLite but does not participate in the MCP tool protocol.

---

## 14. Typical Tool Usage Examples

> CLI examples shown first, followed by MCP tool equivalents. Document search operations require the MCP server (no CLI equivalent).

### Search for project files *(MCP server only — document search)*

```
search(query="authentication middleware", collection="documents", mode="hybrid", limit=5)
```

### Retrieve a specific document by ID *(MCP server only)*

```
search(doc_id="c3JjL21jcC1tZW1vcnkvcHlwcm9qZWN0LnRvbWw")
```

### Store a user preference

```bash
remem memory set --label "UserPref_commit_style" --content "Use conventional commits with scope" --importance 0.9 --tags '["user-preference"]'
```

### Search memory with decay scoring

```bash
remem memory search --query "deployment error" --tags '["error-pattern"]' --decay-aware --limit 5
```

### Log a PDCA event

```bash
remem memory set --label "EventLog_YYMMDDHHmm_pdca" --content "..." --tags '["event-log"]' --importance 0.3
```

### Store a block with relationships

```bash
remem memory set --label "Reflexion_2603281000_auth" --content "..." --related-to '[{"label": "ErrorPattern_2603280900_login", "relation": "addresses"}]'
```

### One-call session recall

```bash
remem memory recall --trigger session_start --project opencode
```

### Pre-delegation recall

```bash
remem memory recall --trigger before_delegate --project opencode
```

### Create a handoff block

```bash
remem memory handoff --label "Handoff_dev_to_qa" --content "Task complete, needs review" --related-to '[{"label": "source_block", "relation": "references"}]'
```

### Distill reusable analysis

```bash
remem memory distill --label "Analysis_auth_patterns" --content "Auth uses JWT with refresh..." --related-to '[{"label": "src1", "relation": "distilled_from"}]'
```

### Promote durability

```bash
remem memory promote --label "Analysis_auth_patterns" --content durable
```

### Query relationships

```bash
remem memory related --label "ErrorPattern_2603280900_login"
```

### Resurrect an archived block

```bash
remem memory unarchive --label "ErrorPattern_old_but_needed"
```

### Run consolidation (full lifecycle)

```bash
remem memory consolidate
```

### Check memory health

```bash
remem memory stats
```

### Run project onboarding *(MCP server only)*

```
system(action="onboarding")
```

---

## 15. Divergences from Older Docs/Design Notes

| Area | Older docs/plans may say | Current implementation |
|------|--------------------------|----------------------|
| **Tool count** | 3 tools (`search`, `memory`, `journal`) | 3 tools: `search`, `memory`, `system`. Journal subsystem removed — use `memory(action='set')` with `tags=['event-log']` for event logging |
| **Journal tool** | Full-featured standalone tool | Removed entirely. `memory(action='log')` also removed — use `memory(action='set')` with tags instead |
| **Memory actions** | 10 actions | 16 actions (added `related`, `unarchive`, `recall`, `handoff`, `distill`, `promote`; `log` kept as error stub) |
| **Persona/human blocks** | Seeded as default memory blocks | No longer seeded; handled by `AGENTS.md` instructions instead |
| **Memory storage** | Markdown files (legacy) | SQLite-backed (`memory.sqlite`); legacy .md files are migrated on first startup then the DB is authoritative |
| **Memory search files** | Three separate SQLite files for memory | Consolidated: single `memory.sqlite` with prefixed FTS5 tables and shared VectorStore |
| **Embedding model** | Various references to `nomic-embed-text` or custom Korean models | Default is `bge-m3:latest` via Ollama; configurable via CLI/env |
| **Similarity-based merging** | Some design notes mention merging as future work | **Implemented**: content merge with unique-line dedup and `merged_from` provenance links |
| **Retention / forgetting** | Design doc proposes phases 1-3 | All three phases implemented: retention scoring, grace-period purge, pinned resurrection |
| **Relationship graph** | Design notes mention as optional later phase | **Implemented**: `related_to` field with bidirectional traversal via `memory(action="related")` |
| **Vector store** | Earlier versions may reference in-memory embeddings | Current uses `sqlite-vec` extension for persistent, indexed vector search |
| **Search collections** | Some older docs only mention documents | Two collections: `documents`, `memory`, plus `all` (combined) |
