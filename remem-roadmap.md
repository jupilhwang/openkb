# MCP Memory — Practical Roadmap

> **Status**: Living document
> **Created**: 2026-03-31
> **Last updated**: 2026-04-02
> **Context**: Informed by CortexaDB research findings, current repo implementation, and the self-improving memory design (`docs/plans/2603301200-self-improving-memory-design.md`). This is the roadmap for _what to do next_ with the MCP memory subsystem.

---

## 1. Current State Summary

The MCP memory server (`src/remem/`) is a fully local, Python-based MCP server backed by SQLite. It provides:

| Capability | Status | Notes |
|---|---|---|
| Hybrid search (BM25 + FTS5 + semantic) | **Shipped** | RRF fusion, reranking via flashrank, fuzzy correction |
| Multilingual tokenization (Korean + CJK + ASCII) | **Shipped** | kiwipiepy morpheme analysis |
| Memory blocks with CRUD | **Shipped** | SQLite-backed, labeled blocks with scope/project/tags |
| Decay scoring | **Shipped** | `importance * exp(-0.03 * age_days)` |
| Frequency tracking | **Shipped** | Auto-incremented on access |
| Importance auto-escalation | **Shipped** | Frequency thresholds (10/25/50) auto-bump importance by 0.05; capped at 0.95 |
| Retention scoring | **Shipped** | `decay_score + min(frequency/20, 0.3)` — extends decay with frequency survival bonus |
| Capacity enforcement | **Shipped** | `MEMORY_MAX_ENTRIES=2000`, `MEMORY_MAX_BYTES=10MB`; enforced in `consolidate()` and `set()` |
| Protected tags | **Shipped** | `user-preference`, `protected`, `pinned` exempt from archival/deletion |
| Archival via consolidate | **Shipped** | Decay-based + capacity-overflow archival |
| Grace period + hard delete | **Shipped** | `archived_at` column; `purge_expired()` deletes after grace period (default 30d) |
| Unarchive / resurrection | **Shipped** | `memory(action="unarchive")` restores archived blocks |
| Similarity-based dedup | **Shipped** | Content merge with unique-line dedup + `merged_from` provenance links |
| Relationship graph (MVP) | **Shipped** | `related_to` field with `memory(action="related")` for 1-hop bidirectional traversal |
| SQLite consolidation | **Shipped** | Memory blocks, FTS5, and vectors in single `memory.sqlite`; old files auto-deleted |
| Preference auto-detection | **Shipped** | `preference-detector.ts` hook detects and stores user preferences |
| Learning loop | **Shipped** | Frequency → importance auto-escalation → retention boost feedback cycle |
| Journal entries | **Removed** | Journal subsystem removed; `memory(action="log")` returns error. Use `memory(action="set")` with `tags=["event-log"]` instead. |
| Live file watching | **Shipped** | watchdog-based incremental index updates |
| Session init protocol | **Shipped** | One-call `recall(session_start)` structured context loading |
| Error pattern / reflexion storage | **Shipped** | Convention-driven via agent instructions in AGENTS.md |
| Graceful degradation | **Shipped** | sqlite-vec failure, Ollama outage, BM25 warmup all handled |
| Memory taxonomy (memory_type) | **Shipped** | 8 formal types: error-pattern, reflexion, session-snapshot, user-preference, analysis, handoff, event-log, general. Auto-inferred from label prefix or tags. |
| Durability levels | **Shipped** | 3 levels: transient, candidate, durable. Durable blocks protected from auto-archival. |
| Recall action | **Shipped** | `memory(action="recall", trigger="...")` — one-call structured recall by trigger context |
| Handoff action | **Shipped** | `memory(action="handoff")` — agent-to-agent communication blocks with relationship links |
| Distill action | **Shipped** | `memory(action="distill")` — reusable analysis blocks with source provenance |
| Promote action | **Shipped** | `memory(action="promote")` — manual durability promotion |
| Event-log exclusion | **Shipped** | Event-log blocks excluded from list/recall by default; opt-in via `include_event_logs=True` |

**What is NOT yet implemented:**

- Retrieval scoring improvements (e.g., importance-weighted ranking in hybrid search, always-on decay for memory)
- Automatic preference extraction refinement (current detector is regex-based; NLP-based validation would improve accuracy)
- Multi-hop relationship traversal (current is 1-hop only)
- Auto-extract relationships from content (parse `Related Patterns: ErrorPattern_...` references in reflexion blocks)

---

## 2. CortexaDB Findings: What to Adopt, Prototype, Avoid

Based on prior research of CortexaDB's architecture and patterns, here is how each idea maps to our system:

### Adopted (Implemented)

| CortexaDB Idea | Our Implementation | Status |
|---|---|---|
| **Automatic forgetting with retention policy** | Retention scoring (decay + frequency bonus), capacity limits, archive-first with grace-period purge | **Shipped** |
| **Importance + recency weighting in retrieval** | Decay scoring with `last_accessed` recency; frequency survival bonus in retention | **Shipped** |
| **Dedup / consolidation of similar entries** | Similarity-based merging with content dedup and `merged_from` provenance links | **Shipped** |
| **Lightweight relationships between blocks** | `related_to` JSON field with 1-hop bidirectional traversal | **Shipped** |

### Prototype Later (Interesting, needs validation)

| CortexaDB Idea | Our Adaptation | Why Not Now |
|---|---|---|
| **Hierarchical memory (working → episodic → semantic)** | Map to: working = current session context, episodic = memory blocks tagged `event-log`, semantic = memory blocks with high importance | The existing system already approximates this via tags and importance levels; formalizing it has unclear ROI |
| **Automatic preference extraction (NLP-based)** | Current regex-based detector works; NLP-based validation would reduce false positives | Depends on reliable NLP pattern matching; current regex approach is good enough for now |

### Avoid For Now (High cost, low return given current constraints)

| CortexaDB Idea | Reason to Avoid |
|---|---|
| **V-language rewrite** | See Section 8 below. Python is the right choice for this project today. |
| **Full knowledge graph with entity resolution** | Over-engineered for a single-user, local-only system with ~2K memory blocks. Simple `related_to` labels suffice. |
| **Real-time streaming ingestion** | We already have live file watching. Memory block writes are infrequent and don't need a streaming pipeline. |
| **Multi-tenant isolation** | This is a single-user system. No need for tenant boundaries. |

---

## 3. Ranked Improvements by ROI

| Rank | Improvement | Effort | Impact | ROI | Status |
|---|---|---|---|---|---|
| ~~**1**~~ | ~~Automatic forgetting + capacity limits~~ | ~~Medium~~ | ~~High~~ | ~~Highest~~ | **Done** |
| ~~**2**~~ | ~~Similarity-based dedup in consolidate~~ | ~~Medium~~ | ~~Medium~~ | ~~High~~ | **Done** |
| **3** | Retrieval scoring with importance weighting | Small | Medium | **High** | Planned |
| ~~**4**~~ | ~~Protected tags for retention safety~~ | ~~Small~~ | ~~Medium~~ | ~~High~~ | **Done** |
| ~~**5**~~ | ~~`archived_at` + grace period + purge~~ | ~~Small~~ | ~~Medium~~ | ~~Medium~~ | **Done** |
| ~~**6**~~ | ~~Lightweight `related_to` relationships~~ | ~~Medium~~ | ~~Low-Medium~~ | ~~Medium~~ | **Done** |
| **7** | Auto-extract relationships from content | Medium | Low | **Low** | Planned |
| **8** | Hierarchical memory formalization | Large | Low | **Low** | Not started |

---

## 4. Automatic Forgetting — Implementation Summary

**Status:** ✅ Fully implemented across three phases.

**What shipped:**

1. **Retention score** — `decay_score + min(frequency/20, 0.3)` in `_retention_score_for_row()`.
2. **Capacity enforcement** — `enforce_capacity()` called during `consolidate()` and after each `set()`. Configurable via `MEMORY_MAX_ENTRIES` (2000), `MEMORY_MAX_BYTES` (10 MB).
3. **Protected tags** — `user-preference`, `protected`, `pinned` blocks exempt. Read-only blocks also exempt.
4. **Grace-period purge** — `purge_expired()` permanently deletes archived blocks older than `MEMORY_PURGE_GRACE_DAYS` (30 days).
5. **Unarchive/resurrection** — `memory(action="unarchive")` restores archived blocks.
6. **Stats** — `memory(action="stats")` reports retention health (avg/min/max scores, at-risk count), capacity usage, and purge-eligible count.

---

## 5. Consolidation / Dedup — Implementation Summary

**Status:** ✅ Fully implemented with content merge.

**What shipped:**

1. During `consolidate()`, after decay-based archival, blocks are grouped by label prefix and compared with `SequenceMatcher`.
2. Blocks with similarity > 0.8 are merged: the higher-retention block survives, unique lines from the duplicate are appended, and a `related_to` link with relation `"merged_from"` is added.
3. Only merge within the same label prefix group (e.g., two `ErrorPattern_*` blocks, but not an `ErrorPattern_*` with a `Reflexion_*`).
4. Content merge is default-on but can be disabled (`merge_content=False`).

---

## 6. Retrieval Scoring Improvements

**Status:** Partially addressed. Frequency tracking and decay scoring exist; further tuning is planned.

**Recommended improvements (remaining):**

1. **Always apply decay scoring for memory collection** — Make memory collection searches always decay-aware, since that is the useful default.

2. **Boost recently and frequently accessed blocks** — When formatting memory search results, include a secondary sort by frequency for blocks with similar decay scores.

3. **Surface retention_score in search results** — Currently only shown in `stats`; could be useful in search output for agents making retention decisions.

---

## 7. Graph / Relationship — Implementation Summary

**Status:** ✅ MVP implemented.

**What shipped:**

- `related_to` field (JSON array of `{label, relation}` objects) on all memory blocks.
- `memory(action="related", label="...")` returns 1-hop forward + reverse connections.
- Similarity merge automatically creates `merged_from` relationships.

**Remaining opportunities:**

- **Auto-extract relationships from content**: parse `Related Patterns: ErrorPattern_...` references in reflexion blocks and formalize as `related_to` entries.
- **Multi-hop traversal**: currently 1-hop only; deeper traversal if agent behaviors demand it.

---

## 8. V-Language Rewrite — Assessment & Recommendation

### Assessment

The MCP memory server is currently implemented in Python (~2,500 lines across 17 modules). A V-language rewrite was evaluated as a potential path to a single native binary with faster startup and lower memory footprint.

**Pros of V rewrite:**

- Single static binary — no Python/uv runtime dependency
- Faster startup (no Python interpreter warmup)
- Lower memory footprint
- V has SQLite bindings and basic HTTP client capabilities

**Cons of V rewrite:**

- V's ecosystem is immature for our dependencies: no equivalent of kiwipiepy (Korean NLP), flashrank (cross-encoder reranking), or stable Ollama client libraries
- SQLite FTS5 and sqlite-vec extension loading would need custom V bindings
- The FastMCP Python SDK provides stdio MCP transport for free; V has no MCP SDK
- Development velocity in V would be significantly slower — the team's expertise is in Python/TypeScript
- The current Python implementation is performant enough (startup is ~2s, dominated by file indexing, not Python overhead)

### Recommendation

**Do not rewrite in V.** The Python implementation is the right choice for the foreseeable future.

**Revisit if:** A strong native-binary constraint emerges (e.g., distribution to users without Python runtimes) OR V's ecosystem matures to cover our dependencies. Neither condition exists today.

---

## 9. Suggested Phased Roadmap

### ~~Phase 1: Retention & Forgetting~~ ✅ Complete

> All items shipped: retention scoring, capacity enforcement, protected tags, stats enhancement.

### ~~Phase 2: Dedup + Grace Period + Purge~~ ✅ Complete

> All items shipped: similarity-based merging with content merge, grace period via `archived_at`, `purge_expired()`, frequency-based auto-escalation.

### ~~Phase 3: Relationships + Resurrection~~ ✅ Complete

> All items shipped: `related_to` field, `memory(action="related")`, `memory(action="unarchive")`, preference auto-detection hook.

### Phase 4: Polish & Retrieval Improvements

> Goal: Improve search quality and reduce remaining friction.

| Item | Description | Depends On |
|---|---|---|
| Always-on decay for memory search | Default `decay_aware=True` for memory collection | — |
| Frequency-aware secondary sort | Break ties in search results by frequency | — |
| Auto-extract relationships from content | Parse `Related Patterns:` references in reflexion blocks | `related_to` field |
| Richer memory dashboard in `stats` | Category breakdown, retention distribution histogram | — |

**Estimated effort:** 1–2 focused sessions.
**Risk:** Low. Additive improvements that do not change existing behavior.

### ~~Phase 5: Dual-Purpose Memory / Operational Memory Layer~~ ✅ Complete

> **Branch**: `feature/memory-project-scoping-v1`
> **Shipped**: 2026-04-02

The memory system was extended from a pure search-and-store engine to a dual-purpose system that also serves as an **operational memory layer** for agents. This allows agents to recall context, hand off state to other agents, distill reusable insights, and manage memory lifecycle with explicit durability controls.

**What shipped:**

| Item | Description | Status |
|---|---|---|
| **Memory taxonomy** | Formal `memory_type` column with 8 types (`error-pattern`, `reflexion`, `session-snapshot`, `user-preference`, `analysis`, `handoff`, `event-log`, `general`). Auto-inferred from label prefix or tags when not set explicitly. | ✅ |
| **Durability levels** | `durability` column with 3 levels (`transient`, `candidate`, `durable`). Durable blocks protected from auto-archival. Analysis-type blocks default to `candidate` durability and 0.7 importance. | ✅ |
| **Recall action** | `memory(action="recall", trigger="session_start\|before_task\|before_delegate\|on_failure")` — one-call structured recall returning categorized blocks by trigger context. | ✅ |
| **Handoff action** | `memory(action="handoff", label="...", content="...")` — creates a `type=handoff` block for agent-to-agent communication with optional `related_to` links. | ✅ |
| **Distill action** | `memory(action="distill", label="...", content="...")` — stores reusable analysis block (`type=analysis`, `durability=candidate`, `importance=0.7`) with optional source links via `related_to`. | ✅ |
| **Promote action** | `memory(action="promote", label="...", content="durable")` — manually promotes a block's durability level (`transient` → `candidate` → `durable`). | ✅ |
| **Event-log exclusion** | Blocks with `memory_type='event-log'` excluded from `list`, `list_with_decay`, and `recall` results by default. Opt-in via `include_event_logs=True`. | ✅ |
| **Memory type filtering** | `list_blocks()` and `list_with_decay()` support `memory_type` and `exclude_types` parameters. | ✅ |
| **Schema migration** | `memory_type` and `durability` columns added via migration-safe `ALTER TABLE`, idempotent. | ✅ |
| **Backward compatibility** | Existing flows work unchanged — new params are optional with sensible defaults. | ✅ |
| **Documentation** | `AGENTS.md`, `agents/alfred.md`, `docs/remem-roadmap.md` updated with taxonomy, new actions, and usage guidance. | ✅ |

### Phase 6: Smarter Ranking & Policy Refinement (Future)

> Goal: Leverage memory taxonomy for improved retrieval quality and lifecycle policies.

| Item | Description | Depends On |
|---|---|---|
| Type-aware retrieval ranking | Boost relevance based on memory_type matching query context | Phase 5 taxonomy |
| Durability-aware retention scoring | Integrate durability level into retention score formula | Phase 5 durability |
| Auto-promote frequently-used candidate blocks | When a `candidate` block crosses a frequency threshold, auto-promote to `durable` | Phase 5 promote |
| Recall pack ranking | Sort blocks within each recall section by decay score / relevance | Phase 5 recall |
| Handoff expiration | Auto-archive handoff blocks after configurable TTL (e.g., 7 days) | Phase 5 handoff |

**Estimated effort:** 2–3 focused sessions.
**Risk:** Low. Refinements that build on the existing taxonomy infrastructure.

---

## 10. Open Questions

1. **Should `consolidate` run automatically at session end?** Currently it is manual (called during PDCA SCRIBE or via `/consolidate`). Automatic end-of-session consolidation would keep the database tidier but adds latency to session teardown.

2. **What is the right `max_entries` default?** 2000 is a starting point. Monitor actual block counts to validate or adjust.

3. **Should similarity-based merging be opt-in?** Some users may prefer to keep all blocks unmerged for auditability. Consider a `MEMORY_MERGE_ENABLED=true/false` env var.

4. **Multi-hop relationship traversal** — Is there a real agent use case for traversing 2+ hops? Current 1-hop covers the "see also" pattern; deeper traversal adds complexity. Wait for concrete demand before implementing.

5. **Recall pack sorting** — Should recall packs sort by decay score within each section? Currently blocks are returned in label order. Decay-aware sorting within recall sections would surface the most relevant blocks first.

6. **Handoff block TTL** — Should handoff blocks auto-expire? They are transient by design, but without a TTL they persist until consolidation sweeps them.
