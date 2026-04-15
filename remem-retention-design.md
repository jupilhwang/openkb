# MCP Memory — Retention & Automatic Forgetting Design

> **Status**: ✅ Fully implemented (Phases 1–3)
> **Created**: 2026-03-31
> **Last updated**: 2026-03-31
> **Context**: This design doc describes the automatic forgetting / retention policy for the MCP memory subsystem. All three phases have been implemented. See `src/remem/src/remem/memory_blocks.py` for the authoritative implementation.

---

## 1. Problem Statement

The MCP memory system grows without bound. Every `memory(action="set")` call creates or updates a block, and blocks accumulate indefinitely. Without a retention policy, the system's signal-to-noise ratio degrades over time, and eventually the database becomes a liability rather than an asset.

**Concrete symptoms** (that motivated this design):

- Memory SQLite database grows monotonically; there is no ceiling.
- Archived blocks remain in the database, consuming storage and slowing queries that scan all rows.
- Agents load stale context at session init because there is no proactive eviction.
- No protection against runaway block creation.

**Resolution**: All symptoms are now addressed by the implemented retention lifecycle.

---

## 2. Implementation Status

| Capability | Design Phase | Status | Implementation |
|---|---|---|---|
| Retention score computation | Phase 1 | ✅ **Implemented** | `_retention_score_for_row()` in `memory_blocks.py` |
| Capacity enforcement in `consolidate` | Phase 1 | ✅ **Implemented** | `enforce_capacity()` called from `consolidate()` |
| Capacity check in `set` | Phase 1 | ✅ **Implemented** | `enforce_capacity()` called after each `set_block()` |
| Protected tags | Phase 1 | ✅ **Implemented** | `PROTECTED_TAGS = {"user-preference", "protected", "pinned"}` |
| Stats enhancement (retention health) | Phase 1 | ✅ **Implemented** | `_compute_retention_health()`, `_count_purge_eligible()` |
| `archived_at` column | Phase 2 | ✅ **Implemented** | Migration column in `_MIGRATION_COLUMNS` |
| `archive_block()` sets `archived_at` | Phase 2 | ✅ **Implemented** | Timestamp set on archival |
| `purge_expired()` — hard delete | Phase 2 | ✅ **Implemented** | Deletes blocks past grace period; called from `consolidate()` |
| Grace period config (`MEMORY_PURGE_GRACE_DAYS`) | Phase 2 | ✅ **Implemented** | Default 30 days, env-configurable |
| `PROTECTED_TAGS` exempt from all sweeps | Phase 3 | ✅ **Implemented** | Checked in `_is_block_protected()` |
| Resurrection via `unarchive` | Phase 3 | ✅ **Implemented** | `memory(action="unarchive")` → `unarchive_block()` |
| Importance auto-escalation (learning loop) | Phase 3 | ✅ **Implemented** | `_maybe_escalate_importance()` at freq thresholds 10/25/50 |
| Frequency/importance feedback loop | Phase 3 | ✅ **Implemented** | `increment_frequency()` → `_maybe_escalate_importance()` |

---

## 3. Design Goals

### Goals (all achieved)

1. ✅ **Automatic forgetting** — The system ages out and eventually removes blocks that are no longer useful, without human intervention.
2. ✅ **Archive-first safety** — Blocks transition through `active → archived → deleted`, never jumping straight to deletion.
3. ✅ **Capacity enforcement** — Hard limits on entry count and total database size prevent unbounded growth.
4. ✅ **Protected memories** — Certain blocks (user preferences, critical rules) are exempt from automatic forgetting.
5. ✅ **Retrieval-aware** — Retention scoring interacts cleanly with the existing hybrid search pipeline; frequently-accessed blocks are retained longer.

### Non-Goals (unchanged)

1. **Real-time garbage collection** — Retention sweeps are periodic (on `consolidate`), not continuous.
2. **Cross-machine sync** — This design is local-only; no distributed retention coordination.
3. **User-facing undo** — Once a block is permanently deleted (past the grace period), it is gone. `unarchive` works only before purge.
4. **Content-aware retention** — The system does not analyze block _meaning_ to decide what to keep. Retention is based on metadata signals (importance, frequency, age, tags).

---

## 4. Retention Model

### 4.1 Signals

Each memory block has five retention-relevant signals, all present in the schema:

| Signal | Column | Description | Source |
|---|---|---|---|
| **Importance** | `importance` | 0.0–1.0 weight set at creation or auto-escalated by frequency | Agent-assigned or auto-bumped |
| **Last accessed** | `last_accessed` | ISO timestamp of most recent `get` or search hit | Auto-updated by `increment_frequency()` |
| **Frequency** | `frequency` | Total access count | Auto-incremented on every retrieval |
| **Archived** | `archived` | Boolean soft-delete flag | Set by `consolidate()` |
| **Archived at** | `archived_at` | ISO timestamp when archival occurred | Set by `archive_block()`; cleared by `unarchive_block()` |
| **Tags** | `tags` | JSON array of category labels | Agent-assigned; used for protected-tag checks |

### 4.2 Retention Score

```
retention_score = decay_score + frequency_bonus

where:
  decay_score    = importance * exp(-lambda * age_days)
  frequency_bonus = min(frequency / 20, 0.3)
  lambda         = 0.03 (23-day half-life)
  age_days       = days since last_accessed (or created_at if never accessed)
```

The frequency bonus rewards blocks that are actively retrieved. A block accessed 20+ times gets the maximum bonus of 0.3, which can keep a low-importance block alive longer if it is genuinely useful.

**Examples:**

| Block | importance | age_days | frequency | decay_score | freq_bonus | retention_score |
|---|---|---|---|---|---|---|
| Fresh error pattern | 0.7 | 0 | 0 | 0.700 | 0.000 | 0.700 |
| Heavily used preference | 0.5 | 60 | 25 | 0.083 | 0.300 | 0.383 |
| Stale, never accessed | 0.3 | 90 | 0 | 0.020 | 0.000 | 0.020 |
| Protected user pref | 0.9 | 120 | 5 | 0.025 | 0.075 | protected (exempt) |

### 4.3 Lifecycle States

```
              ┌──────────────────────────────────────────┐
              │                ACTIVE                     │
              │  retention_score >= archive_threshold     │
              └──────────┬───────────────────────────────┘
                         │ retention_score < archive_threshold (0.1)
                         ▼
              ┌──────────────────────────────────────────┐
              │              ARCHIVED                     │
              │  archived=1, archived_at set              │
              │  Still retrievable with include_archived  │
              │  Resurrectable via unarchive action       │
              └──────────┬───────────────────────────────┘
                         │ grace_period_days expired (default: 30)
                         │ AND NOT protected
                         ▼
              ┌──────────────────────────────────────────┐
              │              DELETED                      │
              │  Row removed from SQLite                  │
              └──────────────────────────────────────────┘
```

**Resurrection**: `memory(action="unarchive", label="...")` sets `archived=0`, clears `archived_at`, and resets `last_accessed` to now. This prevents premature deletion of blocks that turn out to be needed again.

---

## 5. Archive-First Policy

**Decision:** Archive-first with a configurable grace period (default 30 days).

The two-phase approach:
1. `consolidate()` archives blocks with low retention scores (Phase 1 behavior).
2. `purge_expired()` (called from within `consolidate()`) permanently deletes archived blocks that have been archived for longer than the grace period _and_ are not protected.

---

## 6. Capacity Controls

### 6.1 Configuration

| Variable | Default | Description |
|---|---|---|
| `MEMORY_MAX_ENTRIES` | `2000` | Maximum active (non-archived) blocks. When exceeded, lowest-retention blocks are archived. |
| `MEMORY_MAX_BYTES` | `10485760` (10 MB) | Maximum total content size across all active blocks. Triggers archival of lowest-retention blocks. |
| `MEMORY_PURGE_GRACE_DAYS` | `30` | Days an archived block survives before permanent deletion. |

### 6.2 Enforcement Points

1. **On `consolidate()`** — After decay-based archival and similarity dedup, `enforce_capacity()` archives lowest-retention active blocks until within limits.
2. **On `set()`** — After writing a new block, `enforce_capacity()` archives the single lowest-retention active block if over limit.

---

## 7. Retrieval / Ranking Interaction

| System | Uses | Purpose |
|---|---|---|
| **Hybrid search** | BM25 + FTS5 + semantic similarity, then RRF fusion, then reranking | Find relevant blocks for a query |
| **Memory search** | Hybrid results + tag filtering + optional decay scoring | Find relevant _memory_ blocks, with importance and age awareness |
| **Retention sweep** | retention_score (decay + frequency bonus) | Decide what to keep vs. archive vs. delete |
| **Learning loop** | `increment_frequency()` → `_maybe_escalate_importance()` | Auto-escalate importance for frequently-used blocks |

**Virtuous feedback loop:**

```
Useful block → retrieved by search → frequency++ → importance auto-bumped → higher retention → stays alive
Useless block → never retrieved → frequency stays 0 → lower retention → archived → grace period → deleted
```

---

## 8. Safety Rules

### 8.1 Protected Tags

Blocks with any of the following tags are **never** automatically archived or deleted:

| Tag | Rationale |
|---|---|
| `user-preference` | Explicit user choices should persist indefinitely |
| `protected` | General-purpose keep-alive tag |
| `pinned` | Alias for protected |

Agents or users can add the `protected` or `pinned` tag to any block to exempt it from retention sweeps.

### 8.2 Read-Only Blocks

Blocks with `read_only=1` are already immune to modification and deletion. Retention sweeps respect this: read-only blocks are never archived or deleted automatically.

### 8.3 Implementation

All safety checks are centralized in `_is_block_protected()`:

```python
def _is_block_protected(self, block: MemoryBlock) -> bool:
    if block.read_only:
        return True
    return bool(PROTECTED_TAGS & set(block.tags))
```

This method is called by `consolidate()`, `enforce_capacity()`, `purge_expired()`, and `_dedup_by_similarity()`.

---

## 9. Implementation Summary

### Phase 1: Retention Score + Capacity Limits ✅

| Task | Status |
|---|---|
| Retention score computation (`_retention_score_for_row`) | ✅ Done |
| `MEMORY_MAX_ENTRIES` / `MEMORY_MAX_BYTES` env var config | ✅ Done |
| `consolidate()` capacity enforcement via `enforce_capacity()` | ✅ Done |
| `set()`-time capacity check | ✅ Done |
| Retention health in `stats` output | ✅ Done |
| Tests | ✅ Done |

### Phase 2: Grace Period + Permanent Deletion ✅

| Task | Status |
|---|---|
| `archived_at` column via migration | ✅ Done |
| `archive_block()` sets `archived_at` timestamp | ✅ Done |
| `purge_expired()` — delete blocks past grace period | ✅ Done |
| `purge_expired()` called from `consolidate()` | ✅ Done |
| Grace period configurable via `MEMORY_PURGE_GRACE_DAYS` | ✅ Done |
| Tests | ✅ Done |

### Phase 3: Protected Tags + Resurrection ✅

| Task | Status |
|---|---|
| `PROTECTED_TAGS` constant and check in all retention sweeps | ✅ Done |
| `unarchive_block()` — resurrection on demand | ✅ Done |
| `memory(action="unarchive")` server action | ✅ Done |
| Importance auto-escalation at frequency thresholds | ✅ Done |
| `touch_block()` for lightweight access tracking | ✅ Done |
| Tests | ✅ Done |

---

## 10. Risks & Tradeoffs (Post-Implementation Assessment)

| Risk | Original Assessment | Actual Outcome |
|---|---|---|
| **Useful block accidentally deleted** | Low (with grace period) | Mitigated: 30-day grace period + `unarchive` action + protected tags |
| **Capacity limits too aggressive** | Medium | Configurable via env vars; 2000 entries is conservative for typical usage |
| **Performance overhead of retention sweep** | Low | Confirmed low: SQLite scans are fast for <2K rows |
| **Frequency bonus gaming** | Low | Capped at 0.3; no observed gaming behavior |
| **Complexity of multi-phase lifecycle** | Medium | Manageable: clear state machine with centralized `_is_block_protected()` check |

---

## Appendix: Key Code Locations

| Code | Location | Purpose |
|---|---|---|
| `_retention_score_for_row()` | `memory_blocks.py` | Compute retention score from decay + frequency bonus |
| `_is_block_protected()` | `memory_blocks.py` | Check protected tags and read-only status |
| `consolidate()` | `memory_blocks.py` | Full lifecycle: archival → dedup → capacity → purge |
| `enforce_capacity()` | `memory_blocks.py` | Archive lowest-retention blocks until within limits |
| `purge_expired()` | `memory_blocks.py` | Hard delete archived blocks past grace period |
| `archive_block()` | `memory_blocks.py` | Set `archived=1` and `archived_at` timestamp |
| `unarchive_block()` | `memory_blocks.py` | Clear archived status, reset `last_accessed` |
| `_maybe_escalate_importance()` | `memory_blocks.py` | Auto-bump importance at frequency thresholds |
| `touch_block()` | `memory_blocks.py` | Lightweight access tracking |
| `get_related()` | `memory_blocks.py` | 1-hop bidirectional relationship traversal |
| `_memory_unarchive()` | `server.py` | MCP action handler for `unarchive` |
| `_memory_related()` | `server.py` | MCP action handler for `related` |
| `_memory_consolidate()` | `server.py` | MCP action handler for `consolidate` |
