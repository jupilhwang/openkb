//! Typed links between memory blocks: backlinks, multi-hop traversal,
//! supersession and the duplicate review queue.
//!
//! `memory_links` is a view over two sources, so nothing has to be kept in sync:
//! - `related_to` JSON on each block (wiki links, `merged_from`, user supplied)
//! - the `memory_edges` table, for edges the system itself creates
//!
//! ponytail: the view parses `related_to` JSON on every query, which is fine up
//! to the 2000-entry capacity cap. Past that, materialize it into `memory_edges`.

use chrono::Utc;
use rusqlite::params;

use crate::error::{OpenkbError, Result};

use super::helpers::validate_label;
use super::types::{ListFilters, MemoryBlock};
use super::MemoryBlockStore;

/// Edge created when a new block looks like an existing one but is not merged.
pub const REL_POSSIBLE_DUPLICATE: &str = "possible_duplicate";
/// A human decided these two blocks are not duplicates; never flag them again.
pub const REL_NOT_DUPLICATE: &str = "not_duplicate";
/// Edge when a document or memory block names another block/document's label/title.
pub const REL_MENTIONS: &str = "mentions";
/// Explicit document→document or document→memory link.
pub const REL_LINKS_TO: &str = "links_to";
/// Only recent blocks are scanned for mentions.
const MENTION_WINDOW_DAYS: i64 = 7;
/// Shorter labels match too much free text to be a useful signal.
const MENTION_MIN_LABEL: usize = 12;
// ponytail: scans each recent block's text once per label (200 x labels). Fine at the
// 2000-block cap; switch to a single Aho-Corasick pass if consolidate gets slow.
const MENTION_MAX_RECENT: usize = 200;
// Matching is whole-token and case-insensitive (see `mentions_label`).
/// Edge from a replaced block to the block that replaces it.
pub const REL_SUPERSEDED_BY: &str = "superseded_by";

pub(crate) const GRAPH_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS memory_edges (
    src TEXT NOT NULL,
    dst TEXT NOT NULL,
    relation TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (src, dst, relation)
);
CREATE INDEX IF NOT EXISTS idx_memory_edges_dst ON memory_edges(dst);
CREATE TABLE IF NOT EXISTS doc_nodes (
    doc_id TEXT PRIMARY KEY,
    path TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    content_type TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS doc_edges (
    src TEXT NOT NULL,
    dst TEXT NOT NULL,
    relation TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (src, dst, relation)
);
CREATE INDEX IF NOT EXISTS idx_doc_edges_dst ON doc_edges(dst);
CREATE VIEW IF NOT EXISTS memory_links AS
    SELECT src, dst, relation FROM (
        SELECT b.label AS src,
               CASE WHEN j.type = 'object' THEN json_extract(j.value, '$.label') END AS dst,
               CASE WHEN j.type = 'object'
                    THEN COALESCE(json_extract(j.value, '$.relation'), 'related') END AS relation
        FROM memory_blocks b,
             json_each(CASE WHEN json_valid(b.related_to) THEN b.related_to ELSE '[]' END) j
    ) WHERE dst IS NOT NULL
    UNION
    SELECT src, dst, relation FROM memory_edges
    UNION
    SELECT src, dst, relation FROM doc_edges;
"#;

/// ASCII only: Korean particles (`...v2를 따라`) must not glue to the label.
fn is_label_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Labels are matched by weight, not bytes: a non-ASCII character counts 2, so a
/// 6-syllable Korean label qualifies like a 12-character ASCII one.
fn label_weight(label: &str) -> usize {
    label
        .chars()
        .map(|c| if c.is_ascii() { 1 } else { 2 })
        .sum()
}

/// True when `label` occurs in `content` as a whole token. Both arguments must
/// already be lowercased. `Deployment_Runbook` does not occur in text that only
/// names `Deployment_Runbook_v2`.
pub(crate) fn mentions_label(content: &str, label: &str) -> bool {
    content.match_indices(label).any(|(i, m)| {
        let before = &content[..i];
        let after = &content[i + m.len()..];
        let (b, a) = (before.chars().next_back(), after.chars().next());
        // A dot joins when a label character is on its far side: `v1.2`, not `v1. Next`.
        let glued_before = b.is_some_and(is_label_char)
            || (b == Some('.')
                && before[..before.len() - 1]
                    .chars()
                    .next_back()
                    .is_some_and(is_label_char));
        let glued_after = a.is_some_and(is_label_char)
            || (a == Some('.') && after[1..].chars().next().is_some_and(is_label_char));
        !glued_before && !glued_after
    })
}

/// Create the graph tables and view. Safe to run from several processes at
/// once; a view left by an older definition is replaced.
pub(crate) fn init(conn: &rusqlite::Connection) -> Result<()> {
    let stale: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'view' AND name = 'memory_links'",
            [],
            |r| r.get(0),
        )
        .ok()
        .filter(|sql: &String| !sql.contains("j.type = 'object'") || !sql.contains("doc_edges"));
    if stale.is_some() {
        conn.execute_batch("DROP VIEW IF EXISTS memory_links;")?;
    }
    conn.execute_batch(GRAPH_SCHEMA)?;
    Ok(())
}

impl MemoryBlockStore {
    /// Record a system edge (idempotent).
    pub fn add_edge(&self, src: &str, dst: &str, relation: &str) -> Result<()> {
        validate_label(src)?;
        validate_label(dst)?;
        self.conn.execute(
            "INSERT OR IGNORE INTO memory_edges (src, dst, relation, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![src, dst, relation, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Number of distinct blocks that link to `label`.
    pub fn backlink_count(&self, label: &str) -> Result<usize> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT src) FROM memory_links WHERE dst = ?1",
            params![label],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    /// Blocks reachable from `start` within `max_depth` hops, nearest first.
    /// `relation` limits the walk to one edge type. Cycles are safe.
    pub fn traverse(
        &self,
        start: &str,
        max_depth: u32,
        relation: Option<&str>,
    ) -> Result<Vec<(String, u32)>> {
        let max_depth = max_depth.min(8);
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE walk(label, depth) AS ( \
                 SELECT ?1, 0 \
                 UNION \
                 SELECT l.dst, w.depth + 1 FROM walk w \
                 JOIN memory_links l ON l.src = w.label \
                 WHERE w.depth < ?2 AND (?3 IS NULL OR l.relation = ?3) \
             ) \
             SELECT label, MIN(depth) AS d FROM walk \
             WHERE label != ?1 GROUP BY label ORDER BY d, label LIMIT 1000",
        )?;
        let rows = stmt.query_map(params![start, max_depth, relation], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Replace `old` with `new`: link them and archive `old`.
    pub fn supersede(&self, old: &str, new: &str) -> Result<()> {
        if old == new {
            return Err(OpenkbError::MemoryBlock(
                "a block cannot supersede itself".into(),
            ));
        }
        let old_block = self
            .get_block(old)?
            .ok_or_else(|| OpenkbError::NotFound(old.to_string()))?;
        if old_block.read_only {
            return Err(OpenkbError::ReadOnly(old.to_string()));
        }
        if self.get_block(new)?.is_none() {
            return Err(OpenkbError::NotFound(new.to_string()));
        }
        self.add_edge(old, new, REL_SUPERSEDED_BY)?;
        self.archive_block(old)
    }

    /// Link recent active blocks to the blocks whose label they name, and drop
    /// mention edges the content no longer supports. Returns the number of new
    /// edges. Idempotent.
    pub(crate) fn link_mentions(&self) -> Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(MENTION_WINDOW_DAYS)).to_rfc3339();
        let active = self.list_blocks(&ListFilters {
            scope: Some("all".to_string()),
            ..Default::default()
        })?;
        let targets: Vec<(&str, String)> = active
            .iter()
            .filter(|b| label_weight(&b.label) >= MENTION_MIN_LABEL)
            .map(|b| (b.label.as_str(), b.label.to_lowercase()))
            .collect();
        let mut recent: Vec<&MemoryBlock> = active
            .iter()
            .filter(|b| {
                b.updated_at
                    .as_deref()
                    .is_some_and(|u| u >= cutoff.as_str())
            })
            .collect();
        recent.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        recent.truncate(MENTION_MAX_RECENT);

        let active_labels: std::collections::HashSet<&str> =
            active.iter().map(|b| b.label.as_str()).collect();
        let mut added = 0;
        for b in recent {
            let content = b.content.to_lowercase();
            let mentioned: std::collections::HashSet<&str> = targets
                .iter()
                .filter(|(label, lower)| *label != b.label && mentions_label(&content, lower))
                .map(|(label, _)| *label)
                .collect();

            let mut stmt = self
                .conn
                .prepare("SELECT dst FROM memory_edges WHERE src = ?1 AND relation = ?2")?;
            let existing: Vec<String> = stmt
                .query_map(params![b.label, REL_MENTIONS], |r| r.get(0))?
                .filter_map(|r| r.ok())
                .collect();
            for dst in &existing {
                if !mentioned.contains(dst.as_str()) && active_labels.contains(dst.as_str()) {
                    self.conn.execute(
                        "DELETE FROM memory_edges WHERE src = ?1 AND dst = ?2 AND relation = ?3",
                        params![b.label, dst, REL_MENTIONS],
                    )?;
                }
            }
            for dst in mentioned {
                if !existing.iter().any(|e| e == dst) && !self.is_linked(&b.label, dst)? {
                    self.add_edge(&b.label, dst, REL_MENTIONS)?;
                    added += 1;
                }
            }
        }
        Ok(added)
    }

    fn is_linked(&self, src: &str, dst: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_links WHERE src = ?1 AND dst = ?2)",
            params![src, dst],
            |r| r.get(0),
        )?;
        Ok(n != 0)
    }

    /// Pairs `(newer, existing)` waiting for a human decision.
    pub fn review_queue(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.src, e.dst FROM memory_edges e \
             JOIN memory_blocks a ON a.label = e.src AND a.archived = 0 \
             JOIN memory_blocks b ON b.label = e.dst AND b.archived = 0 \
             WHERE e.relation = ?1 ORDER BY e.created_at, e.src",
        )?;
        let rows = stmt.query_map(params![REL_POSSIBLE_DUPLICATE], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Mark a review pair as "not duplicates". Returns an error if the pair was
    /// not in the queue.
    pub fn dismiss_duplicate(&self, a: &str, b: &str) -> Result<()> {
        let removed = self.conn.execute(
            "DELETE FROM memory_edges WHERE relation = ?1 \
             AND ((src = ?2 AND dst = ?3) OR (src = ?3 AND dst = ?2))",
            params![REL_POSSIBLE_DUPLICATE, a, b],
        )?;
        if removed == 0 {
            return Err(OpenkbError::NotFound(format!("review pair '{a}' / '{b}'")));
        }
        self.add_edge(a, b, REL_NOT_DUPLICATE)
    }

    pub(crate) fn dismissed_pairs(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT src, dst FROM memory_edges WHERE relation = ?1")?;
        let rows = stmt.query_map(params![REL_NOT_DUPLICATE], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Drop system edges and the cached embedding of `label` (block deleted/purged).
    pub(crate) fn forget_label(&self, label: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM memory_edges WHERE src = ?1 OR dst = ?1",
            params![label],
        )?;
        self.conn.execute(
            "DELETE FROM memory_embeddings WHERE label = ?1",
            params![label],
        )?;
        self.conn.execute(
            "DELETE FROM doc_edges WHERE src = ?1 OR dst = ?1",
            params![label],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::types::MemoryBlock;

    fn put(s: &MemoryBlockStore, label: &str, related: &[(&str, &str)]) {
        s.set_block(&MemoryBlock {
            label: label.into(),
            content: format!("content of {label}"),
            related_to: related
                .iter()
                .map(|(l, r)| serde_json::json!({"label": l, "relation": r}))
                .collect(),
            ..Default::default()
        })
        .unwrap();
    }

    #[test]
    fn backlinks_count_distinct_sources_without_like_escaping() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "it's_a", &[]);
        put(&s, "b", &[("it's_a", "related")]);
        put(&s, "c", &[("it's_a", "related")]);
        s.add_edge("c", "it's_a", "extra").unwrap();
        assert_eq!(s.backlink_count("it's_a").unwrap(), 2);
    }

    #[test]
    fn malformed_related_items_do_not_break_the_view() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "target", &[]);
        s.set_block(&MemoryBlock {
            label: "messy".into(),
            content: "x".into(),
            related_to: vec![
                serde_json::json!("target"),
                serde_json::json!({"label": "target", "relation": "related"}),
            ],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.backlink_count("target").unwrap(), 1);
        assert_eq!(
            s.traverse("messy", 2, None).unwrap(),
            vec![("target".to_string(), 1)]
        );
    }

    #[test]
    fn traverse_is_depth_limited_and_cycle_safe() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "a", &[("b", "x")]);
        put(&s, "b", &[("c", "x")]);
        put(&s, "c", &[("a", "x")]);
        assert_eq!(
            s.traverse("a", 1, None).unwrap(),
            vec![("b".to_string(), 1)]
        );
        let all = s.traverse("a", 5, None).unwrap();
        assert_eq!(all, vec![("b".to_string(), 1), ("c".to_string(), 2)]);
        assert!(s.traverse("a", 5, Some("nope")).unwrap().is_empty());
    }

    #[test]
    fn consolidate_links_recent_blocks_that_name_others() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "Deployment_Runbook_v2", &[]);
        s.set_block(&MemoryBlock {
            label: "deploy_plan".into(),
            content: "Follow Deployment_Runbook_v2 before release".into(),
            ..Default::default()
        })
        .unwrap();
        let r = s.consolidate(0.1, 0.99, false).unwrap();
        assert_eq!(r.links_added, 1);
        assert!(s
            .traverse("deploy_plan", 1, Some(REL_MENTIONS))
            .unwrap()
            .iter()
            .any(|(l, _)| l == "Deployment_Runbook_v2"));
        assert_eq!(s.link_mentions().unwrap(), 0);
    }

    #[test]
    fn mentions_are_whole_token_case_insensitive_and_refreshed() {
        assert!(mentions_label(
            "see deployment_runbook_v2.",
            "deployment_runbook_v2"
        ));
        assert!(!mentions_label(
            "see deployment_runbook_v2",
            "deployment_runbook"
        ));
        assert!(!mentions_label(
            "x-deployment_runbook",
            "deployment_runbook"
        ));
        // Korean particle after the label still counts; a version dot does not.
        assert!(mentions_label(
            "deployment_runbook_v2를 따라",
            "deployment_runbook_v2"
        ));
        assert!(mentions_label(
            "see release_notes_v1. next",
            "release_notes_v1"
        ));
        assert!(!mentions_label(
            "see release_notes_v1.2 next",
            "release_notes_v1"
        ));
        assert_eq!(label_weight("배포가이드"), 10);

        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "Deployment_Runbook", &[]);
        put(&s, "Deployment_Runbook_v2", &[]);
        let write = |content: &str| {
            s.set_block(&MemoryBlock {
                label: "release_plan".into(),
                content: content.into(),
                ..Default::default()
            })
            .unwrap()
        };
        write("follow deployment_runbook_v2, then ship");
        s.link_mentions().unwrap();
        let hits: Vec<_> = s.traverse("release_plan", 1, Some(REL_MENTIONS)).unwrap();
        assert_eq!(hits, vec![("Deployment_Runbook_v2".to_string(), 1)]);

        // Content no longer names it: the edge goes away.
        write("nothing relevant any more");
        s.link_mentions().unwrap();
        assert!(s
            .traverse("release_plan", 1, Some(REL_MENTIONS))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn consolidate_commits_and_leaves_no_open_transaction() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "Deployment_Runbook_v2", &[]);
        s.consolidate(0.1, 0.99, false).unwrap();
        assert!(s.conn.is_autocommit());
    }

    #[test]
    fn supersede_refuses_read_only_old_block() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&MemoryBlock {
            label: "locked_one".into(),
            content: "x".into(),
            read_only: true,
            ..Default::default()
        })
        .unwrap();
        put(&s, "new_one", &[]);
        assert!(s.supersede("locked_one", "new_one").is_err());
        assert!(!s.get_block("locked_one").unwrap().unwrap().archived);
    }

    #[test]
    fn supersede_archives_old_and_links() {
        let s = MemoryBlockStore::in_memory().unwrap();
        put(&s, "old", &[]);
        put(&s, "new", &[]);
        s.supersede("old", "new").unwrap();
        assert!(s.get_block("old").unwrap().unwrap().archived);
        assert_eq!(
            s.traverse("old", 1, Some(REL_SUPERSEDED_BY)).unwrap(),
            vec![("new".to_string(), 1)]
        );
        // visible through `related`, which reads the same view
        let rel = s.get_related("old").unwrap();
        assert!(rel.iter().any(|r| r.label == "new"
            && r.relation == REL_SUPERSEDED_BY
            && r.direction == "outgoing"));
        assert!(s.supersede("old", "old").is_err());
        assert!(s.supersede("old", "ghost").is_err());
    }
}
