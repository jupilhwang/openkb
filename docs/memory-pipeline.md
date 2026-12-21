# openkb memory pipeline

> 구현된 구조와 다이어그램은 [`memory-architecture.md`](memory-architecture.md)를 본다. 이 문서는 현재 파이프라인 분석, 외부 글과의 비교, 개선 후보를 담는다.

Source of truth: `src/memory_blocks/` (`types.rs`, `retention.rs`, `consolidation.rs`, `recall.rs`) and the constants in `src/types.rs`.

## 1. Data model

A `MemoryBlock` is one row in `memory_blocks`, keyed by `label`.

| Field | Role |
|---|---|
| `memory_type` | `general`, `error-pattern`, `user-preference`, `reflexion`, `analysis`, `handoff`, `session-snapshot`, and others |
| `durability` | `transient` → `candidate` → `durable` (the tier) |
| `importance`, `frequency`, `last_accessed` | Inputs to the retention score |
| `archived`, `archived_at` | Soft delete, followed by purge after a grace period |
| `related_to` | JSON edges (`merged_from`, wiki links) |
| `prediction`, `verify_by`, `outcome` | Claims to verify later (the reasoning-feedback loop) |

## 2. Lifecycle

```
remember/distill/handoff → block (transient)
   │ access: increment_frequency (+importance at freq 10/25/…)
   ▼
auto_promote: candidate → durable when 2 of 3 hold
   (importance ≥ 0.8, frequency ≥ 3, age ≥ 7d)
   ▼
consolidate():
   1. decay archive   retention < threshold → archived (protected blocks skipped)
   2. dedup           similarity within label-prefix groups; survivor = highest retention
   3. capacity        archive the lowest retention until ≤ 2000 entries / 10 MiB
   4. purge           delete archived blocks older than 30d (protected blocks skipped)
```

- Retention score: `importance * exp(-0.03 * age_days) + min(frequency / 20, 0.3)`. Age is measured from `last_accessed`, falling back to `created_at`.
- Protected blocks: `read_only`, `durability == durable`, or tags `user-preference` / `protected` / `pinned`. These are never archived or purged automatically.
- Dedup:
  - The group key is the `^Name_\d` label prefix.
  - Similarity is `normalized_damerau_levenshtein` on characters. A length-gap pre-check skips pairs that cannot reach the threshold.
  - With `merge_content`, the survivor gets the duplicate's unique lines and a `merged_from` edge. The duplicate is then archived.

## 3. Recall

`recall(trigger, project)` builds named sections. Each section is capped at 50 entries.

| Trigger | Sections |
|---|---|
| `session_start` | snapshots, error_patterns, preferences, reflexions, analyses, wiki_pages (+backlinks) |
| `before_task` | error_patterns, analyses, preferences |
| `before_delegate` | snapshots, error_patterns, preferences, handoffs, analyses |
| `on_failure` | error_patterns, reflexions, snapshots, analyses |

## 3b. Implemented on branch `feat/memory-graph-dedup-reasoning`

- **Graph (`graph.rs`).** The `memory_links` view unions `related_to` JSON with the `memory_edges` table. It gives `backlink_count` (replaces the LIKE scan in recall), `traverse` (`WITH RECURSIVE`, depth-limited, cycle-safe), `supersede(old, new)` (edge plus archive) and `review_queue()`. The view parses JSON per query, which is fine up to the 2000-entry cap.
- **Write-time dedup (`dedup.rs`).** `memory_set` now resolves and dedups a *new* label before writing:
  - Resolution is the alias check: `canonical_key` lowercases and keeps alphanumerics, so `Claude-Code` equals `claude_code`.
  - Dedup is the content decision: score ≥ `merge_threshold` folds the new block into the existing one (`merged_from` edge, no new block). Score ≥ `review_threshold` stores it and queues a `possible_duplicate` edge. Otherwise it is a plain new block.
  - An alias match lowers the merge bar to the review threshold.
  - Scores are embedding cosine, falling back to character similarity when the embedding server is down.
  - Updates to an existing label, `Wiki/*`, and event-like types (snapshot, handoff, event-log, trace) skip dedup. Candidates are limited to the same type and project, at most 200.
  - Thresholds are in `config/defaults.toml` under `[memory.dedup]`.
- **Reasoning traces (`trace.rs`).** Memory type `reasoning-trace`. The content must be JSON `{task_signature, strategy, tools?, success, cost_ms?, notes?}`, validated in `set_block`. Failures are kept. `before_task` and `on_failure` recall return a `reasoning_traces` section. Pruning uses the existing decay and capacity rules.
- **Consolidate safety net.** `consolidate` gets a fifth phase that flags alias-named same-type duplicates as review edges. It never archives them. It stays the fallback for blocks written outside the write path (handoff, bulk import). `set`, `distill` and CLI `memory set` all dedup on write.
- **New memory actions.** `supersede` (label = old, `related_to=[{label:new}]`) and `review` (list the queue).

Write-latency and concurrency (see `dedup_scores` and `write_block` in `src/server/handlers/memory.rs`):
- Block embeddings are cached in `memory_embeddings`, keyed by label, model and content hash. A write embeds the new block plus only the candidates that miss the cache. Delete and purge drop the cached row.
- The embedding calls of one write share an `embed_timeout_secs` budget (default 5, `[memory.dedup]`). Embeddings that arrive in time are cached. Candidates that miss the deadline are scored by character similarity, and so is every candidate if the new block itself could not be embedded.
- MCP dedup writes run one at a time (`AppState::dedup_lock`), so near-identical concurrent writes cannot both be created. The store lock is not held while embedding.
- A candidate deleted between scoring and writing is ignored, so no dangling `possible_duplicate` edge is left.
- Mention links are whole-token and case-insensitive, so `Deployment_Runbook` is not matched by text that only names `Deployment_Runbook_v2`. Each consolidate refreshes the recent blocks' `mentions` edges and removes the ones their content no longer supports.

Known limits:
- The lock covers the MCP server only. The CLI runs in its own process, so a CLI write racing a server write can still create two near-identical blocks. Consolidate's alias flag catches only alias-named pairs.
- A cold cache with many candidates can exceed the 5-second budget on the first writes. The rest are cached on later writes.
- Cosine thresholds are uncalibrated for embeddinggemma, so tune `[memory.dedup]` after watching real scores.
- A merge is still a line union, so two contradicting facts with high similarity both survive in the merged block.
- Reasoning traces are recalled by recency, not by task similarity. Use `search` for similar tasks.

## 4. Comparison with the Reddit post (r/LLMDevs, "A year building agent memory on knowledge graphs")

Sources: the Reddit post (u/pauliusztin, pasted by the user) and five of his LinkedIn posts, fetched. The five are ontology modeling, frameworks vs from scratch, a year of GraphRAG, reasoning memory, and unified memory. The sixth, the personal-assistant book post, was fetched and gave only an architecture outline, so it added nothing to the comparison.

The design is a MongoDB knowledge graph with three memory types in one graph: short-term, long-term, and reasoning. Everything enters through one pipeline: Extract → Resolution → Embed → Deduplicate, which ends in new node / flag for review / merge. Its main points:

- **Resolution vs dedup.** Resolution normalizes names within a type. Dedup decides identity from full context. Mixing them "corrupts the graph silently".
- **Tiered thresholds.** ≥0.95 auto-merge, 0.85–0.95 human review, <0.85 new node.
- **Reasoning memory.** A trace stores task signature, strategy summary, tools used, success or failure, and cost and latency. Before planning, the agent consults traces of similar tasks to skip dead ends.
- **Reasoning-memory caveats.** Bad traces reinforce bad strategies, so pruning is the hardest part. Decay and similarity checks help. It is overkill for one-off tasks.
- **Graph model.** Nodes and edges are separate first-class documents in one collection, queried with `$graphLookup`. The alternatives are an append-only log plus materialized view (2–4x RAM, "powerful but expensive") and edges embedded in nodes (duplicated relations, fragile writes). The author's advice is to skip the immutable log unless truly needed.
- **Write triggers.** Conversations are distilled into long-term memory and traces by a hook (about every 10 turns) or at compaction. A nightly job reprocesses recent nodes to improve normalization, find duplicates and find new links.
- **Frameworks.** None. He uses storage, orchestration and the LLM API directly, and keeps the domain logic in his own code.

| Axis | Post | openkb today | Gap |
|---|---|---|---|
| Ingest | Extract entities and relations, then resolve | An agent writes blocks by hand (`remember`/`distill`/`handoff`) | No extraction or canonicalization step. Entities are implicit in the text. |
| Resolution | A separate step before merge | None | Aliases such as "Claude Code" and "claude-code" stay separate blocks. |
| Dedup | Embedding similarity with a 3-tier decision (merge / review / new) | Character edit distance within a label-prefix group; auto-archives at one threshold | No review tier, no embeddings, and the grouping hides cross-label duplicates. |
| Long-term | Typed POLE+O entities, Fact, Preference `SUPERSEDED_BY`, Document→Chunk | Flat blocks with `memory_type` and `durability`; edges as a JSON column | No typed entities, and no supersede relation. `user-preference` is only protected from deletion. |
| Short-term | Conversation→Message chain (`FIRST`/`NEXT`) | `session-snapshot` summaries | Message-level history is absent. This is a deliberate savings. |
| Reasoning | Trace→Step→ToolCall→Tool, with strategy, success and cost; consulted before planning | `reflexion`/`analysis` free text, plus `prediction`/`verify_by`/`outcome`; `before_task` recall has no traces | Outcomes are not structured, and they do not feed recall ranking. |
| Graph storage | One edge collection, `$graphLookup` for multi-hop | `related_to` JSON, backlinks via `LIKE` | Multi-hop traversal is impossible, and backlinks are a full scan. |
| Nightly refinement | Reprocess recent nodes to improve normalization and links | `consolidate` only archives, dedups and purges | No re-normalization or link discovery. |
| Immutable log | Warned against: RAM-heavy and costly | Soft-delete archive with a 30-day purge grace, plus a `merged_from` edge | Aligned. Do not add it. |

Where openkb is ahead:
- Retention and decay scoring, which the post's commenters had to add themselves after agents degraded by reusing old strategies.
- Capacity limits with purge.
- Protected tags.
- Trigger-based recall packs.
- Reversible merges. Soft delete plus `merged_from` addresses the question of correcting a bad merge without corrupting downstream relationships, which was raised in the post's comments and never answered.

Adopt, in order:
1. **An edge table with a supersede relation.** SQLite's `WITH RECURSIVE` covers `$graphLookup`, so no new dependency is needed.
2. **A three-tier dedup decision built on the existing embeddings.** Merge automatically at ≥0.95, put 0.85–0.95 in a review queue (`flag`), and treat anything lower as new. This replaces the single-threshold auto-archive. Keep the resolution step (alias canonicalization within a `memory_type`) separate from the identity decision.
3. **A structured `reasoning-trace` memory type.** Fields: `task_signature`, `strategy`, `tools`, `success`, `cost_ms`. Add it to the `before_task` recall section. Record failures too. Reuse the existing decay and protection rules for pruning, since the post names pruning as the hardest part.
4. **Optional: a nightly `consolidate` pass** that also re-checks recent blocks for aliases and missing links.

Skip: full POLE+O typing, a message-level store, an immutable log, and graph databases. For a local single-user store the cost outweighs the benefit.

## 5. Improvement candidates (from code review; items 1, 2 and 8 overlap with the section 4 recommendations)

Status on this branch: 1 (dedup is lexical and label-gated) is addressed by write-time embedding dedup. 2 (merge) now keeps the duplicate's links, tags and description, but contradicting lines still both survive. 3 (no supersession) is addressed by `supersede`. 5 (backlink scan) is addressed by the `memory_links` view. 8 (reasoning blocks) is addressed by the `reasoning-trace` type, though verified outcomes still do not feed importance. Items 4 (regex recompile), 6 (consolidate transaction) and 7 (auto_promote trigger) are untouched.

Ordered by value.

1. **Dedup is lexical and label-gated.**
   - Blocks whose label lacks the `Name_<digit>` pattern are never deduped, so cross-label duplicates survive.
   - Character-level edit distance misses paraphrases.
   - openkb already runs embeddings (embeddinggemma / bge-m3), so cosine similarity could be a second dedup pass.
   - The pairwise loop within a group is O(n²) edit-distance calls.
2. **`merge_into_survivor` is a line union.** Contradicting facts (new value vs old value) end up side by side, with no supersede or invalidate semantics. `outcome` and `prediction` are not merged.
3. **No time-aware supersession.** Newer facts do not invalidate older ones. They only compete through decay.
4. **`extract_label_prefix` recompiles its regex on every call.** Use `OnceLock<Regex>`.
5. **Backlink counting in `recall`:**
   - It does `LIKE '%"label":"…"%'` over the JSON column, which is a full scan per wiki page.
   - The value is passed as a bound parameter, but the code also does SQL-style `'` → `''` escaping. That corrupts any label containing an apostrophe.
   - A `block_links(src, dst, relation)` table would fix both.
6. **`consolidate` is not transactional.** A mid-run failure leaves half-applied archival. Wrap it in one SQLite transaction.
7. **`auto_promote` is manual-trigger only,** and `auto_escalate_importance` only fires on exact threshold equality. Verify that `consolidate` or a scheduler calls `auto_promote`.
8. **Reasoning blocks are only implicit** (`reflexion`, `analysis`). `prediction` / `verify_by` / `outcome` exist, but nothing feeds verified outcomes back into importance. A confirmed prediction could raise importance, and a refuted one could archive its source block.
