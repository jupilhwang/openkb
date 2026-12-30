//! Write-time resolution and dedup for new memory blocks.
//!
//! Two separate questions, asked in order when a *new* label is written:
//! 1. Resolution: is this label an alias of an existing block of the same type
//!    (`Claude-Code` vs `claude_code`)? Names only, no content.
//! 2. Dedup: is the content the same as an existing block? Decided from a
//!    similarity score with three outcomes:
//!    - `score >= merge`: fold into the existing block (`merged_from` edge)
//!    - `score >= review`: store, and queue a `possible_duplicate` edge for a human
//!    - otherwise: plain new block
//!
//! A name alias lowers the merge bar to `review`: same name plus similar
//! content is the same entity. Scores are supplied by the caller so the async
//! embedding call stays outside the store; [`lexical_scores`] is the fallback.
//!
//! `consolidate` still runs afterwards as a safety net for blocks written
//! through paths that skip this step (handoff, bulk import, direct SQL).

use std::collections::HashMap;

use crate::error::Result;

use super::graph::REL_POSSIBLE_DUPLICATE;
use super::helpers::{infer_memory_type, similarity_ratio_thresholded};
use super::types::{ListFilters, MemoryBlock};
use super::MemoryBlockStore;

/// Types worth deduplicating. Snapshots, handoffs, event logs and traces are
/// events: two similar ones are two occurrences, not one fact.
const DEDUP_TYPES: &[&str] = &[
    "general",
    "error-pattern",
    "user-preference",
    "reflexion",
    "analysis",
];

/// Upper bound for the embedding budget and backoff, in seconds.
const MAX_EMBED_SECS: u64 = 3600;

/// Candidates compared per write.
// ponytail: first 200 by recency; add an ANN index if one type outgrows that.
const MAX_CANDIDATES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DedupThresholds {
    pub merge: f64,
    pub review: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum WriteOutcome {
    Created,
    /// Label already existed; plain overwrite.
    Updated,
    Merged {
        into: String,
        score: f64,
    },
    Review {
        with: String,
        score: f64,
    },
}

/// Name key for alias resolution: lowercase alphanumerics only.
pub fn canonical_key(label: &str) -> String {
    label
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn effective_type(block: &MemoryBlock) -> String {
    if block.memory_type.is_empty() || block.memory_type == "general" {
        infer_memory_type(&block.label, &block.tags)
    } else {
        block.memory_type.clone()
    }
}

/// True when the lines `incoming` adds to `target` fit within its limit.
/// Otherwise `truncate_to_limit` would silently drop the new content.
pub fn merge_fits(target: &MemoryBlock, incoming: &MemoryBlock) -> bool {
    let known: std::collections::HashSet<&str> = target.content.split('\n').collect();
    let added: usize = incoming
        .content
        .split('\n')
        .filter(|l| !known.contains(l))
        .map(|l| l.chars().count() + 1)
        .sum();
    target.content.chars().count() + added <= target.limit.max(0) as usize
}

/// `[memory.dedup]` settings, validated once at startup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DedupConfig {
    pub thresholds: DedupThresholds,
    pub embed_timeout_secs: u64,
    pub embed_backoff_secs: u64,
}

impl DedupConfig {
    /// Clamp to `[0, 1]`, and never let `review` exceed `merge` (a review band
    /// above the merge bar would silently turn the review tier into "new").
    pub fn new(merge: f64, review: f64, embed_timeout_secs: u64, embed_backoff_secs: u64) -> Self {
        let merge = merge.clamp(0.0, 1.0);
        let review = review.clamp(0.0, 1.0);
        if review > merge {
            eprintln!(
                "openkb: [memory.dedup] review_threshold {review} is above merge_threshold {merge}; using {merge} for both"
            );
        }
        Self {
            thresholds: DedupThresholds {
                merge,
                review: review.min(merge),
            },
            // An absurd value would overflow the deadline arithmetic.
            embed_timeout_secs: embed_timeout_secs.min(MAX_EMBED_SECS),
            embed_backoff_secs: embed_backoff_secs.min(MAX_EMBED_SECS),
        }
    }

    fn from_settings(s: &crate::config_file::Settings) -> Self {
        let d = &s.memory.dedup;
        Self::new(
            d.merge_threshold,
            d.review_threshold,
            d.embed_timeout_secs,
            d.embed_backoff_secs,
        )
    }

    /// Defaults merged with the user's config file.
    pub fn load() -> Self {
        Self::from_settings(&crate::config_file::Settings::load())
    }

    /// Embedded defaults only (tests).
    pub fn defaults() -> Self {
        Self::from_settings(&crate::config_file::Settings::defaults())
    }
}

/// Character-level similarity in `[0, 1]`: the fallback when embeddings are down.
/// Similarity of two texts. Below `floor` the answer may be 0 (early exit).
pub fn lexical_score(a: &str, b: &str, floor: f64) -> f64 {
    similarity_ratio_thresholded(a, b, floor)
}

/// `floor` is the review threshold: lower scores are never acted on, so the
/// comparison exits early for them.
pub fn lexical_scores(
    block: &MemoryBlock,
    candidates: &[MemoryBlock],
    floor: f64,
) -> HashMap<String, f64> {
    candidates
        .iter()
        .map(|c| {
            let s = lexical_score(&block.content, &c.content, floor);
            (c.label.clone(), s)
        })
        .collect()
}

impl MemoryBlockStore {
    /// Existing active blocks `block` must be compared against. Empty when the
    /// write is an update, or when the type is not deduplicated.
    pub fn dedup_candidates(&self, block: &MemoryBlock) -> Result<Vec<MemoryBlock>> {
        let ty = effective_type(block);
        if !DEDUP_TYPES.contains(&ty.as_str()) || block.label.starts_with("Wiki/") {
            return Ok(Vec::new());
        }
        if self.get_block(&block.label)?.is_some() {
            return Ok(Vec::new());
        }
        let mut found = self.list_blocks(&ListFilters {
            scope: Some("all".to_string()),
            memory_type: Some(ty),
            ..Default::default()
        })?;
        found.retain(|c| c.project == block.project && !c.read_only);
        found.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        found.truncate(MAX_CANDIDATES);
        Ok(found)
    }

    /// Write `block`, resolving it against `scores` (candidate label → similarity).
    pub fn write_deduped(
        &self,
        block: &MemoryBlock,
        scores: &HashMap<String, f64>,
        th: DedupThresholds,
    ) -> Result<WriteOutcome> {
        if self.get_block(&block.label)?.is_some() {
            self.set_block(block)?;
            return Ok(WriteOutcome::Updated);
        }

        let key = canonical_key(&block.label);
        // (merge-eligible, score, label); highest wins, merge-eligible first.
        let mut best: Option<(bool, f64, &String)> = None;
        // Step 1, resolution: the best same-name candidate, whatever its content score.
        let mut alias_hit: Option<(f64, &String)> = None;
        for (label, &score) in scores {
            let alias = !key.is_empty() && canonical_key(label) == key && *label != block.label;
            // Only candidates that can change the outcome matter. Skip ones that
            // vanished while scores were being computed (no dangling edges).
            let candidate = self.get_block(label)?;
            let stale = candidate.as_ref().is_none_or(|c| {
                c.archived
                    || c.project != block.project
                    || effective_type(c) != effective_type(block)
            });
            if (score < th.review && !alias) || stale {
                continue;
            }
            if alias
                && alias_hit.map_or(true, |(s, l)| {
                    (score, std::cmp::Reverse(label)) > (s, std::cmp::Reverse(l))
                })
            {
                alias_hit = Some((score, label));
            }
            if score < th.review {
                continue;
            }
            let mergeable = score >= th.merge || (alias && score >= th.review);
            let better = match best {
                None => true,
                Some((bm, bs, bl)) => {
                    (mergeable, score, std::cmp::Reverse(label)) > (bm, bs, std::cmp::Reverse(bl))
                }
            };
            if better {
                best = Some((mergeable, score, label));
            }
        }

        // Protected or verification-tracked blocks carry their own metadata;
        // folding them into another block would drop it. Send those to review.
        let safe_to_merge = !self.is_protected(block)
            && block.prediction.is_none()
            && block.verify_by.is_none()
            && block.outcome.is_none();

        if let Some((mergeable, score, existing)) = best {
            if score >= th.review {
                if mergeable && safe_to_merge {
                    if let Some(target) = self.get_block(existing)? {
                        if !target.read_only && merge_fits(&target, block) {
                            self.merge_into_survivor(existing, block)?;
                            return Ok(WriteOutcome::Merged {
                                into: existing.clone(),
                                score,
                            });
                        }
                    }
                }
                self.set_block(block)?;
                self.add_edge(&block.label, existing, REL_POSSIBLE_DUPLICATE)?;
                return Ok(WriteOutcome::Review {
                    with: existing.clone(),
                    score,
                });
            }
        }
        self.set_block(block)?;
        // Same name as an existing block but different content: not merged, yet
        // worth a human look, so queue it instead of leaving it for the next consolidate.
        if let Some((score, label)) = alias_hit {
            self.add_edge(&block.label, label, REL_POSSIBLE_DUPLICATE)?;
            return Ok(WriteOutcome::Review {
                with: label.clone(),
                score,
            });
        }
        Ok(WriteOutcome::Created)
    }

    /// Dedup write that is safe across processes. Candidates are re-read inside
    /// one IMMEDIATE transaction. Candidates that appeared after `snapshot` was
    /// taken (from another write, possibly another process) are scored by
    /// characters here, so the decision never runs on a stale list.
    pub fn write_deduped_fresh(
        &self,
        block: &MemoryBlock,
        snapshot: &HashMap<String, f64>,
        th: DedupThresholds,
    ) -> Result<WriteOutcome> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = (|| {
            let candidates = self.dedup_candidates(block)?;
            let unknown: Vec<MemoryBlock> = candidates
                .iter()
                .filter(|c| !snapshot.contains_key(&c.label))
                .cloned()
                .collect();
            let mut scores = snapshot.clone();
            scores.retain(|label, _| candidates.iter().any(|c| &c.label == label));
            scores.extend(lexical_scores(block, &unknown, th.review));
            self.write_deduped(block, &scores, th)
        })();
        match &result {
            Ok(_) => {
                if let Err(e) = self.conn.execute_batch("COMMIT") {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return Err(e.into());
                }
            }
            Err(_) => {
                let _ = self.conn.execute_batch("ROLLBACK");
            }
        }
        result
    }

    /// Synchronous write path for the CLI: character similarity, no embeddings.
    pub fn write_with_lexical_dedup(
        &self,
        block: &MemoryBlock,
        th: DedupThresholds,
    ) -> Result<WriteOutcome> {
        self.write_deduped_fresh(block, &HashMap::new(), th)
    }

    /// Flag active same-type blocks whose labels are aliases of each other.
    /// Returns the number of new review edges. Used by `consolidate`.
    pub(crate) fn flag_alias_duplicates(&self) -> Result<usize> {
        let active = self.list_blocks(&ListFilters {
            scope: Some("all".to_string()),
            ..Default::default()
        })?;
        let mut groups: HashMap<(String, Option<String>, String), Vec<&MemoryBlock>> =
            HashMap::new();
        for b in &active {
            let ty = effective_type(b);
            if DEDUP_TYPES.contains(&ty.as_str()) && !b.label.starts_with("Wiki/") {
                groups
                    .entry((ty, b.project.clone(), canonical_key(&b.label)))
                    .or_default()
                    .push(b);
            }
        }
        let mut known: std::collections::HashSet<(String, String)> =
            self.review_queue()?.into_iter().collect();
        for (a, b) in self.dismissed_pairs()? {
            known.insert((b.clone(), a.clone()));
            known.insert((a, b));
        }
        let mut flagged = 0;
        for mut members in groups.into_values() {
            if members.len() < 2 {
                continue;
            }
            members.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.label.cmp(&b.label)));
            let oldest = members[0];
            for newer in &members[1..] {
                if !known.contains(&(newer.label.clone(), oldest.label.clone())) {
                    self.add_edge(&newer.label, &oldest.label, REL_POSSIBLE_DUPLICATE)?;
                    flagged += 1;
                }
            }
        }
        Ok(flagged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TH: DedupThresholds = DedupThresholds {
        merge: 0.95,
        review: 0.85,
    };

    fn blk(label: &str, content: &str) -> MemoryBlock {
        MemoryBlock {
            label: label.into(),
            content: content.into(),
            ..Default::default()
        }
    }

    fn scores(pairs: &[(&str, f64)]) -> HashMap<String, f64> {
        pairs.iter().map(|(l, s)| (l.to_string(), *s)).collect()
    }

    #[test]
    fn canonical_key_ignores_case_and_separators() {
        assert_eq!(canonical_key("Claude-Code"), canonical_key("claude_code"));
        assert_ne!(canonical_key("claude"), canonical_key("claudes"));
    }

    #[test]
    fn three_tiers() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("existing", "line one\nline two")).unwrap();

        let new = blk("fresh", "line one\nextra");
        assert_eq!(
            s.write_deduped(&new, &scores(&[("existing", 0.5)]), TH)
                .unwrap(),
            WriteOutcome::Created
        );

        let review = blk("maybe", "text");
        assert!(matches!(
            s.write_deduped(&review, &scores(&[("existing", 0.9)]), TH)
                .unwrap(),
            WriteOutcome::Review { .. }
        ));
        assert_eq!(
            s.review_queue().unwrap(),
            vec![("maybe".to_string(), "existing".to_string())]
        );
        assert!(s.get_block("maybe").unwrap().is_some());

        let dup = blk("dup", "line one\nline three");
        assert!(matches!(
            s.write_deduped(&dup, &scores(&[("existing", 0.97)]), TH)
                .unwrap(),
            WriteOutcome::Merged { .. }
        ));
        assert!(s.get_block("dup").unwrap().is_none());
        let merged = s.get_block("existing").unwrap().unwrap();
        assert!(merged.content.contains("line three"));
        assert!(merged.related_to.iter().any(|r| r["label"] == "dup"));
    }

    #[test]
    fn alias_lowers_the_merge_bar() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("Claude-Code", "uses hooks")).unwrap();
        let out = s
            .write_deduped(
                &blk("claude_code", "uses hooks too"),
                &scores(&[("Claude-Code", 0.9)]),
                TH,
            )
            .unwrap();
        assert!(matches!(out, WriteOutcome::Merged { .. }), "{out:?}");
        // Different name at the same score only goes to review.
        s.set_block(&blk("Other", "uses hooks")).unwrap();
        let out = s
            .write_deduped(
                &blk("Third", "uses hooks again"),
                &scores(&[("Other", 0.9)]),
                TH,
            )
            .unwrap();
        assert!(matches!(out, WriteOutcome::Review { .. }), "{out:?}");
    }

    #[test]
    fn read_only_survivor_downgrades_to_review_and_updates_overwrite() {
        let s = MemoryBlockStore::in_memory().unwrap();
        let mut ro = blk("locked", "x");
        ro.read_only = true;
        s.set_block(&ro).unwrap();
        assert!(matches!(
            s.write_deduped(&blk("n", "x"), &scores(&[("locked", 0.99)]), TH)
                .unwrap(),
            WriteOutcome::Review { .. }
        ));
        s.set_block(&blk("u", "old")).unwrap();
        assert_eq!(
            s.write_deduped(&blk("u", "new"), &scores(&[("locked", 0.99)]), TH)
                .unwrap(),
            WriteOutcome::Updated
        );
        assert_eq!(s.get_block("u").unwrap().unwrap().content, "new");
    }

    #[test]
    fn protected_or_overflowing_merges_go_to_review() {
        let s = MemoryBlockStore::in_memory().unwrap();
        let mut small = blk("existing", "line one\nline two");
        small.limit = 25;
        s.set_block(&small).unwrap();

        let mut pinned = blk("n1", "line one\nmore");
        pinned.tags = vec!["pinned".into()];
        assert!(matches!(
            s.write_deduped(&pinned, &scores(&[("existing", 0.97)]), TH)
                .unwrap(),
            WriteOutcome::Review { .. }
        ));

        let big = blk("n2", "line one\na much longer new line that cannot fit");
        assert!(matches!(
            s.write_deduped(&big, &scores(&[("existing", 0.97)]), TH)
                .unwrap(),
            WriteOutcome::Review { .. }
        ));
        assert!(s.get_block("existing").unwrap().unwrap().content.len() <= 25);
    }

    #[test]
    fn candidates_respect_type_project_and_updates() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("a", "x")).unwrap();
        let mut other_proj = blk("b", "x");
        other_proj.project = Some("p".into());
        s.set_block(&other_proj).unwrap();
        let mut snap = blk("SessionSnapshot_1", "x");
        snap.memory_type = "session-snapshot".into();
        s.set_block(&snap).unwrap();

        let labels: Vec<_> = s
            .dedup_candidates(&blk("new", "x"))
            .unwrap()
            .into_iter()
            .map(|c| c.label)
            .collect();
        assert_eq!(labels, vec!["a".to_string()]);
        // Existing label = update, no candidates. Event types are skipped.
        assert!(s.dedup_candidates(&blk("a", "y")).unwrap().is_empty());
        assert!(s
            .dedup_candidates(&blk("SessionSnapshot_2", "x"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn alias_with_different_content_is_queued_for_review() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("Claude-Code", "uses hooks")).unwrap();
        let out = s
            .write_deduped(
                &blk("claude_code", "totally other text"),
                &scores(&[("Claude-Code", 0.2)]),
                TH,
            )
            .unwrap();
        assert!(matches!(out, WriteOutcome::Review { .. }), "{out:?}");
        assert!(s.get_block("claude_code").unwrap().is_some());
        assert_eq!(s.review_queue().unwrap().len(), 1);
        // A different name at the same low score stays a plain new block.
        let out = s
            .write_deduped(&blk("zebra", "x"), &scores(&[("Claude-Code", 0.2)]), TH)
            .unwrap();
        assert_eq!(out, WriteOutcome::Created);
    }

    #[test]
    fn dismissed_pairs_are_not_flagged_again() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("Claude-Code", "a")).unwrap();
        s.set_block(&blk("claude_code", "b")).unwrap();
        assert_eq!(s.flag_alias_duplicates().unwrap(), 1);
        s.dismiss_duplicate("claude_code", "Claude-Code").unwrap();
        assert!(s.review_queue().unwrap().is_empty());
        assert_eq!(s.flag_alias_duplicates().unwrap(), 0);
        assert!(s.review_queue().unwrap().is_empty());
        assert!(s.dismiss_duplicate("claude_code", "Claude-Code").is_err());
    }

    #[test]
    fn config_never_lets_review_exceed_merge() {
        let c = DedupConfig::new(0.8, 0.9, 5, 30);
        assert_eq!(
            c.thresholds,
            DedupThresholds {
                merge: 0.8,
                review: 0.8
            }
        );
        let c = DedupConfig::new(2.0, -1.0, 5, 30);
        assert_eq!(
            DedupConfig::new(0.9, 0.8, u64::MAX, u64::MAX).embed_timeout_secs,
            MAX_EMBED_SECS
        );
        assert_eq!(
            c.thresholds,
            DedupThresholds {
                merge: 1.0,
                review: 0.0
            }
        );
        assert_eq!(
            DedupConfig::defaults().thresholds,
            DedupThresholds {
                merge: 0.95,
                review: 0.75
            }
        );
    }

    #[test]
    fn fresh_write_scores_candidates_missing_from_the_snapshot() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("n1", "same text")).unwrap();
        // Snapshot taken before n1 existed: it must still be considered.
        let out = s
            .write_deduped_fresh(&blk("n2", "same text"), &HashMap::new(), TH)
            .unwrap();
        assert!(matches!(out, WriteOutcome::Merged { .. }), "{out:?}");
    }

    #[test]
    fn vanished_candidate_is_ignored() {
        let s = MemoryBlockStore::in_memory().unwrap();
        let out = s
            .write_deduped(&blk("n", "x"), &scores(&[("deleted_meanwhile", 0.99)]), TH)
            .unwrap();
        assert_eq!(out, WriteOutcome::Created);
        assert!(s.review_queue().unwrap().is_empty());
    }

    #[test]
    fn merge_keeps_incoming_links_and_tags() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("deploy-notes", "AWS_PROFILE must be set"))
            .unwrap();
        s.set_block(&blk("runbook", "unrelated")).unwrap();
        let mut dup = blk("deploy_notes_2", "AWS_PROFILE must be set");
        dup.tags = vec!["ops".into()];
        dup.related_to = vec![serde_json::json!({"label": "runbook", "relation": "related"})];
        let out = s.write_with_lexical_dedup(&dup, TH).unwrap();
        assert!(matches!(out, WriteOutcome::Merged { .. }), "{out:?}");
        let kept = s.get_block("deploy-notes").unwrap().unwrap();
        assert!(kept.tags.contains(&"ops".to_string()));
        assert!(kept.related_to.iter().any(|r| r["label"] == "runbook"));
    }

    #[test]
    fn lexical_write_path_merges_duplicates() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("note_alpha_one", "shared text here"))
            .unwrap();
        let out = s
            .write_with_lexical_dedup(&blk("note_alpha_two", "shared text here"), TH)
            .unwrap();
        assert!(matches!(out, WriteOutcome::Merged { .. }), "{out:?}");
        assert!(s.get_block("note_alpha_two").unwrap().is_none());
    }

    #[test]
    fn flag_alias_duplicates_is_idempotent() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&blk("Claude-Code", "a")).unwrap();
        s.set_block(&blk("claude_code", "b")).unwrap();
        s.set_block(&blk("unrelated", "c")).unwrap();
        assert_eq!(s.flag_alias_duplicates().unwrap(), 1);
        assert_eq!(s.flag_alias_duplicates().unwrap(), 0);
        assert_eq!(s.review_queue().unwrap().len(), 1);
    }
}
