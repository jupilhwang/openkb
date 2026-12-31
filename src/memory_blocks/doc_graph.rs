//! Document graph integrated into `memory_links`.
//!
//! Documents are graph nodes (`doc_nodes`) and their extracted relations live in
//! `doc_edges`, which the shared `memory_links` view unions with memory links.
//! Document and memory nodes therefore share backlink/traverse queries and can
//! reference each other.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use chrono::Utc;
use regex::Regex;
use rusqlite::params;

use crate::error::Result;
use crate::types::Document;

use super::graph::{REL_LINKS_TO, REL_MENTIONS};
use super::helpers::extract_wiki_links;
use super::MemoryBlockStore;

const MENTION_MIN_LABEL: usize = 12;

fn label_weight(label: &str) -> usize {
    label
        .chars()
        .map(|c| if c.is_ascii() { 1 } else { 2 })
        .sum()
}

fn doc_title(doc: &Document) -> String {
    doc.path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| doc.id.clone())
}

fn normalize_path(path: &str) -> String {
    let absolute = path.starts_with('/');
    let normalized = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

fn markdown_targets(content: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\]\(\s*<?([^)\s>]+)>?(?:\s+[^)]*)?\)").unwrap());
    re.captures_iter(content)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .collect()
}

/// Lowercased token candidates for mention matching. Scanning tokens keeps
/// graph sync O(content) instead of O(documents × labels/titles).
fn mention_tokens(content: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"[\p{L}\p{N}_./-]+").unwrap());
    re.find_iter(content)
        .map(|m| m.as_str().trim_end_matches('.').to_lowercase())
        .filter(|t| !t.is_empty() && label_weight(t) >= MENTION_MIN_LABEL)
        .collect()
}

fn pending_target(raw: &str) -> Option<String> {
    let mut target = raw.trim().trim_matches(|c| c == '<' || c == '>');
    if let Some((before, _)) = target.split_once('#') {
        target = before;
    }
    if target.is_empty()
        || target.starts_with('#')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tg:")
    {
        return None;
    }
    let normalized = normalize_path(target);
    (!normalized.is_empty()).then_some(normalized)
}

fn resolve_doc_target(
    raw: &str,
    src_path: &str,
    by_path: &HashMap<String, String>,
    by_suffix: &HashMap<String, Vec<String>>,
    by_name: &HashMap<String, Vec<String>>,
) -> Option<String> {
    let mut target = raw.trim().trim_matches(|c| c == '<' || c == '>');
    if let Some((before, _)) = target.split_once('#') {
        target = before;
    }
    if target.is_empty()
        || target.starts_with('#')
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tg:")
    {
        return None;
    }
    if target.starts_with('/') {
        if let Some(id) = by_path.get(&normalize_path(target)) {
            return Some(id.clone());
        }
    } else {
        let parent = src_path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        if !parent.is_empty() {
            let joined = normalize_path(&format!("{parent}/{target}"));
            if let Some(id) = by_path.get(&joined) {
                return Some(id.clone());
            }
        }
        if let Some(id) = by_path.get(&normalize_path(target)) {
            return Some(id.clone());
        }
        let suffix = format!("/{}", normalize_path(target));
        if let Some(matches) = by_suffix.get(&suffix) {
            if matches.len() == 1 {
                return Some(matches[0].clone());
            }
        }
    }
    let name = normalize_path(target)
        .rsplit('/')
        .next()
        .unwrap_or(target)
        .to_lowercase();
    if let Some(ids) = by_name.get(&name) {
        if ids.len() == 1 {
            return Some(ids[0].clone());
        }
    }
    None
}

impl MemoryBlockStore {
    /// True when `doc_id` is a known document graph node.
    pub fn doc_node_exists(&self, doc_id: &str) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM doc_nodes WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Remove documents and all incident edges after they leave an index scope.
    pub fn remove_document_graph_nodes(&self, doc_ids: &[String]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in doc_ids {
            tx.execute(
                "DELETE FROM doc_edges WHERE src = ?1 OR dst = ?1",
                params![id],
            )?;
            tx.execute("DELETE FROM doc_nodes WHERE doc_id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Upsert document nodes and extract document↔document / document↔memory
    /// edges (`links_to`, `references`, `mentions`). `prune_missing` removes
    /// doc nodes and edges for documents no longer in the provided full set.
    pub fn sync_document_graph(&self, docs: &[Document], prune_missing: bool) -> Result<usize> {
        self.sync_document_graph_inner(docs, docs, prune_missing)
    }

    /// Incrementally update graph nodes/edges for changed documents only.
    pub fn sync_document_graph_changed(&self, changed: &[Document]) -> Result<usize> {
        self.sync_document_graph_inner(changed, changed, false)
    }

    fn sync_document_graph_inner(
        &self,
        upsert_docs: &[Document],
        edge_docs: &[Document],
        prune_missing: bool,
    ) -> Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let now = Utc::now().to_rfc3339();

        for doc in upsert_docs {
            let title = doc_title(doc);
            tx.execute(
                "INSERT INTO doc_nodes (doc_id, path, title, content_type, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(doc_id) DO UPDATE SET path = excluded.path, \
                 title = excluded.title, content_type = excluded.content_type, \
                 updated_at = excluded.updated_at",
                params![doc.id, doc.path, title, doc.content_type, now],
            )?;
        }

        if prune_missing {
            let keep: HashSet<&str> = upsert_docs.iter().map(|d| d.id.as_str()).collect();
            let existing: Vec<String> = {
                let mut stmt = tx.prepare("SELECT doc_id FROM doc_nodes")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rows.filter_map(|r| r.ok()).collect()
            };
            for id in existing {
                if !keep.contains(id.as_str()) {
                    tx.execute(
                        "DELETE FROM doc_edges WHERE src = ?1 OR dst = ?1",
                        params![id],
                    )?;
                    tx.execute("DELETE FROM doc_nodes WHERE doc_id = ?1", params![id])?;
                }
            }
        }

        let doc_rows: Vec<(String, String, String)> = {
            let mut stmt = tx.prepare("SELECT doc_id, path, title FROM doc_nodes")?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let memory: Vec<(String, String)> = {
            let mut stmt =
                tx.prepare("SELECT label, content FROM memory_blocks WHERE archived = 0")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };

        let mut by_path: HashMap<String, String> = HashMap::new();
        let mut by_suffix: HashMap<String, Vec<String>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut mention_targets: HashMap<String, String> = HashMap::new();
        let mut mention_ambiguous: HashSet<String> = HashSet::new();
        for (id, path, title) in &doc_rows {
            if !path.is_empty() {
                let normalized = normalize_path(path);
                by_path.insert(normalized.clone(), id.clone());
                let rooted = format!("/{}", normalized.trim_start_matches('/'));
                for (offset, _) in rooted.match_indices('/') {
                    by_suffix
                        .entry(rooted[offset..].to_string())
                        .or_default()
                        .push(id.clone());
                }
            }
            if !title.is_empty() {
                by_name
                    .entry(title.to_lowercase())
                    .or_default()
                    .push(id.clone());
            }
            for candidate in [title.as_str(), path.as_str()] {
                let lowered = candidate.to_lowercase();
                if label_weight(&lowered) < MENTION_MIN_LABEL {
                    continue;
                }
                if mention_ambiguous.contains(&lowered) {
                    continue;
                }
                if let Some(existing) = mention_targets.get(&lowered) {
                    if existing != id {
                        mention_targets.remove(&lowered);
                        mention_ambiguous.insert(lowered);
                    }
                } else {
                    mention_targets.insert(lowered, id.clone());
                }
            }
        }
        let memory_labels: HashSet<&str> = memory.iter().map(|(l, _)| l.as_str()).collect();
        let mut memory_mentions: HashMap<String, String> = HashMap::new();
        for (label, _) in &memory {
            if label_weight(label) >= MENTION_MIN_LABEL {
                memory_mentions.insert(label.to_lowercase(), label.clone());
            }
        }

        for doc in edge_docs {
            tx.execute("DELETE FROM doc_edges WHERE src = ?1", params![doc.id])?;
        }
        tx.execute(
            "DELETE FROM doc_edges WHERE src NOT IN (SELECT doc_id FROM doc_nodes)",
            [],
        )?;

        let mut inserted = 0usize;
        let mut add_edge = |src: &str, dst: &str, relation: &str| -> Result<()> {
            if src == dst || src.is_empty() || dst.is_empty() {
                return Ok(());
            }
            inserted += tx.execute(
                "INSERT OR IGNORE INTO doc_edges (src, dst, relation, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![src, dst, relation, now],
            )?;
            Ok(())
        };

        for doc in edge_docs {
            // Explicit markdown links to other documents.
            for target in markdown_targets(&doc.content) {
                if let Some(dst) =
                    resolve_doc_target(&target, &doc.path, &by_path, &by_suffix, &by_name)
                {
                    add_edge(&doc.id, &dst, REL_LINKS_TO)?;
                } else if let Some(dst) = pending_target(&target) {
                    add_edge(&doc.id, &dst, "pending_reference")?;
                }
            }
            // Wiki links: memory block first, then document title.
            for (label, _relation) in extract_wiki_links(&doc.content) {
                if memory_labels.contains(label.as_str()) {
                    add_edge(&doc.id, &label, "references")?;
                    continue;
                }
                let short = label.strip_prefix("Wiki/").unwrap_or(&label);
                let mut found = false;
                if let Some(ids) = by_name.get(&short.to_lowercase()) {
                    if ids.len() == 1 {
                        add_edge(&doc.id, &ids[0], "references")?;
                        found = true;
                    }
                }
                if !found {
                    add_edge(&doc.id, &label, "pending_reference")?;
                }
            }
            // Mention tokens: memory labels and long document titles/paths.
            let mut seen_tokens: HashSet<String> = HashSet::new();
            for token in mention_tokens(&doc.content) {
                if !seen_tokens.insert(token.clone()) {
                    continue;
                }
                if let Some(label) = memory_mentions.get(&token) {
                    add_edge(&doc.id, label, REL_MENTIONS)?;
                }
                if let Some(dst) = mention_targets.get(&token) {
                    add_edge(&doc.id, dst, REL_MENTIONS)?;
                }
            }
        }

        // Memory blocks naming documents by title/path.
        for (label, content) in &memory {
            let mut seen_tokens: HashSet<String> = HashSet::new();
            for token in mention_tokens(content) {
                if !seen_tokens.insert(token.clone()) {
                    continue;
                }
                if let Some(doc_id) = mention_targets.get(&token) {
                    add_edge(label, doc_id, REL_MENTIONS)?;
                }
            }
        }

        tx.commit()?;
        Ok(inserted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_blocks::MemoryBlock;

    fn doc(id: &str, path: &str, content: &str) -> Document {
        Document {
            id: id.to_string(),
            content: content.to_string(),
            path: path.to_string(),
            modified_at: 0,
            indexed_at: 0,
            freshness_bucket: String::new(),
            retention_signal: String::new(),
            parent_id: None,
            content_type: "prose".to_string(),
        }
    }

    #[test]
    fn document_graph_links_docs_memory_and_prunes() {
        let s = MemoryBlockStore::in_memory().unwrap();
        s.set_block(&MemoryBlock {
            label: "deploy_guideline_v2".into(),
            content: "Follow deployment_guide_v2.md before release".into(),
            ..Default::default()
        })
        .unwrap();
        let readme = doc(
            "d1",
            "/docs/readme.md",
            "See [guide](deployment_guide_v2.md), [[deploy_guideline_v2]] and [future](future_note.md)",
        );
        let guide = doc("d2", "/docs/deployment_guide_v2.md", "guide body");
        s.sync_document_graph(&[readme, guide], true).unwrap();

        assert!(s.doc_node_exists("d1").unwrap());
        assert!(s
            .traverse("d1", 1, Some(REL_LINKS_TO))
            .unwrap()
            .iter()
            .any(|(l, _)| l == "d2"));
        assert!(s
            .traverse("d1", 1, None)
            .unwrap()
            .iter()
            .any(|(l, _)| l == "deploy_guideline_v2"));
        assert!(s
            .traverse("deploy_guideline_v2", 1, Some(REL_MENTIONS))
            .unwrap()
            .iter()
            .any(|(l, _)| l == "d2"));
        assert!(s.get_related("d1").unwrap().iter().any(|r| r.label == "d2"));
        assert!(s
            .traverse("d1", 1, Some("pending_reference"))
            .unwrap()
            .iter()
            .any(|(l, _)| l == "future_note.md"));

        let guide = doc("d2", "/docs/deployment_guide_v2.md", "guide body");
        s.sync_document_graph(&[guide], true).unwrap();
        assert!(!s.doc_node_exists("d1").unwrap());
    }
}
