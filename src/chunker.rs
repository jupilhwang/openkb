/// Markdown-aware content chunker for splitting large documents.
///
/// Ported from Python `chunker.py`. Splits text using markdown headings,
/// paragraph boundaries, or hard character limits. Supports overlap
/// between adjacent chunks for context continuity.
use once_cell::sync::Lazy;
use regex::Regex;

use crate::types::{
    Document, CHUNKER_MAX_CHARS, CHUNKER_OVERLAP_CHARS, JSON_BATCH_SIZE, JSON_MAX_DEPTH,
};

/// Heading regex: lines starting with 1-6 `#` followed by a space.
static HEADING_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?m)^#{1,6}\s").expect("heading regex must compile"));

/// Keys used to extract identity from JSON objects.
const IDENTITY_KEYS: &[&str] = &["name", "id", "title", "label"];

/// A text chunk with its byte offset in the original content.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkResult {
    pub text: String,
    pub offset: usize,
}

/// A section: (offset, text).
type Section = (usize, String);

/// Split content at markdown heading boundaries.
fn split_at_headings(content: &str) -> Vec<Section> {
    let matches: Vec<_> = HEADING_RE.find_iter(content).collect();
    if matches.is_empty() {
        return Vec::new();
    }

    let mut sections = Vec::new();

    // Content before the first heading
    if matches[0].start() > 0 {
        let pre = content[..matches[0].start()].trim_end_matches('\n');
        if !pre.is_empty() {
            sections.push((0, pre.to_string()));
        }
    }

    for (i, m) in matches.iter().enumerate() {
        let end = if i + 1 < matches.len() {
            matches[i + 1].start()
        } else {
            content.len()
        };
        let sec = content[m.start()..end].trim_end_matches('\n');
        if !sec.is_empty() {
            sections.push((m.start(), sec.to_string()));
        }
    }

    sections
}

/// Split content at paragraph boundaries (double newlines).
fn split_at_paragraphs(content: &str, base: usize) -> Vec<Section> {
    let parts: Vec<&str> = content.split("\n\n").collect();
    let mut result = Vec::new();
    let mut pos = 0;

    for part in &parts {
        // Find the part in the original content starting from pos
        if let Some(idx) = content[pos..].find(part) {
            let abs_idx = pos + idx;
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                result.push((base + abs_idx, trimmed.to_string()));
            }
            pos = abs_idx + part.len();
        }
    }

    result
}

/// Hard-split text at fixed character boundaries.
fn hard_split(text: &str, max_chars: usize, base: usize) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let mut end = (i + max_chars).min(text.len());
        while end > i && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == i {
            end = text.floor_char_boundary((i + max_chars + 4).min(text.len())).max(i + 1);
            while end > i && !text.is_char_boundary(end) {
                end -= 1;
            }
        }
        let chunk = &text[i..end];
        if !chunk.trim().is_empty() {
            sections.push((base + i, chunk.to_string()));
        }
        i += max_chars;
    }
    sections
}

/// Merge small adjacent sections that fit within max_chars.
fn merge_sections(sections: Vec<Section>, max_chars: usize) -> Vec<Section> {
    if sections.is_empty() {
        return sections;
    }

    let mut out = vec![sections[0].clone()];

    for (off, txt) in sections.into_iter().skip(1) {
        let last = out.last_mut().expect("out is non-empty");
        let combined = format!("{}\n\n{}", last.1, txt);
        if combined.len() <= max_chars {
            last.1 = combined;
        } else {
            out.push((off, txt));
        }
    }

    out
}

/// Break sections that exceed max_chars into smaller pieces.
fn break_oversized(sections: Vec<Section>, max_chars: usize) -> Vec<Section> {
    let mut out = Vec::new();

    for (off, txt) in sections {
        if txt.len() <= max_chars {
            out.push((off, txt));
            continue;
        }

        let para_sections = merge_sections(split_at_paragraphs(&txt, off), max_chars);
        for (po, pt) in para_sections {
            if pt.len() <= max_chars {
                out.push((po, pt));
            } else {
                out.extend(hard_split(&pt, max_chars, po));
            }
        }
    }

    out
}

/// Split content into chunks using markdown headings, then paragraphs, then hard split.
///
/// Algorithm:
/// 1. If content <= max_chars, return single chunk
/// 2. Try split at markdown headings
/// 3. If no headings, split at paragraph boundaries
/// 4. If still single section, hard split
/// 5. Merge small adjacent sections
/// 6. Break oversized sections
/// 7. Add overlap from previous chunk
pub fn chunk_text(content: &str, max_chars: usize, overlap_chars: usize) -> Vec<ChunkResult> {
    if content.len() <= max_chars {
        return vec![ChunkResult {
            text: content.to_string(),
            offset: 0,
        }];
    }

    let mut sections = split_at_headings(content);
    if sections.is_empty() {
        sections = split_at_paragraphs(content, 0);
    }
    if sections.len() <= 1 {
        sections = hard_split(content, max_chars, 0);
        if sections.is_empty() {
            return vec![ChunkResult {
                text: content.to_string(),
                offset: 0,
            }];
        }
    }

    let sections = break_oversized(merge_sections(sections, max_chars), max_chars);

    let mut chunks = Vec::new();
    for (i, (off, txt)) in sections.iter().enumerate() {
        let final_text = if i > 0 && overlap_chars > 0 {
            let prev_text = &sections[i - 1].1;
            let overlap_start = prev_text.floor_char_boundary(prev_text.len().saturating_sub(overlap_chars));
            let overlap = &prev_text[overlap_start..];
            let combined = format!("{overlap}\n\n{txt}");
            if combined.len() > max_chars {
                let end = combined.floor_char_boundary(max_chars);
                combined[..end].to_string()
            } else {
                combined
            }
        } else {
            txt.clone()
        };

        chunks.push(ChunkResult {
            text: final_text,
            offset: *off,
        });
    }

    if chunks.is_empty() {
        vec![ChunkResult {
            text: content.to_string(),
            offset: 0,
        }]
    } else {
        chunks
    }
}

/// Convenience wrapper using default chunk parameters.
pub fn chunk_text_default(content: &str) -> Vec<ChunkResult> {
    chunk_text(content, CHUNKER_MAX_CHARS, CHUNKER_OVERLAP_CHARS)
}

/// Default token target for structure-aware markdown chunking.
pub const STRUCTURED_TARGET_TOKENS: usize = 900;

/// Rough token estimate (~4 characters per token).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

#[derive(Clone, Copy, Debug)]
struct Boundary {
    offset: usize,
    score: f64,
}

/// Collect candidate split offsets with markdown boundary scores.
///
/// Boundaries inside fenced code blocks are excluded (code block protection).
fn collect_boundaries(content: &str) -> Vec<Boundary> {
    let mut out = Vec::new();
    let mut in_code = false;
    let mut offset = 0usize;
    let mut prev_line = "";
    let mut prev_was_blank = false;

    for line in content.split_inclusive('\n') {
        let line_start = offset;
        let line_no_nl = line.trim_end_matches(['\n', '\r']);
        let trimmed = line_no_nl.trim();
        let is_fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
        let is_heading = !in_code && trimmed.starts_with('#');

        if line_start > 0 && !in_code {
            let score = if is_fence {
                0.9
            } else if is_heading {
                if prev_was_blank { 1.0 } else { 0.95 }
            } else if prev_was_blank {
                0.8
            } else {
                let sentence_end = prev_line
                    .trim_end()
                    .ends_with(['.', '!', '?', ':', ';', '。', '！', '？']);
                if sentence_end { 0.6 } else { 0.5 }
            };
            out.push(Boundary {
                offset: line_start,
                score,
            });
        }

        if is_fence {
            in_code = !in_code;
        }
        prev_was_blank = trimmed.is_empty();
        prev_line = line_no_nl;
        offset += line.len();
    }
    out.sort_by_key(|b| b.offset);
    out
}

fn skip_leading_whitespace(content: &str, mut pos: usize) -> usize {
    while pos < content.len() {
        let ch = content[pos..].chars().next().expect("char boundary");
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn hard_split_point(content: &str, start: usize, target_tokens: usize) -> usize {
    let max_bytes = (target_tokens * 4).max(1);
    let mut end = (start + max_bytes).min(content.len());
    while end > start && !content.is_char_boundary(end) {
        end -= 1;
    }
    if end >= content.len() {
        return content.len();
    }
    for (idx, ch) in content[start..end].char_indices().rev() {
        if ch.is_whitespace() {
            let abs = start + idx;
            if abs > start {
                return abs;
            }
        }
    }
    end.max(start + 1)
}

/// Structure-aware chunking targeting ~900 tokens per chunk.
///
/// Splits at markdown boundaries scored by boundary type and distance decay
/// from the token target. Never splits inside fenced code blocks unless a
/// single block exceeds the target.
pub fn chunk_text_structured(content: &str, target_tokens: usize) -> Vec<ChunkResult> {
    let target = target_tokens.max(1);
    if content.trim().is_empty() {
        return vec![ChunkResult {
            text: content.to_string(),
            offset: 0,
        }];
    }
    if estimate_tokens(content) <= target {
        return vec![ChunkResult {
            text: content.to_string(),
            offset: 0,
        }];
    }

    let boundaries = collect_boundaries(content);
    let cap_tokens = (target as f64 * 1.35) as usize;
    let scale = (target as f64 * 0.5).max(1.0);
    let mut chunks = Vec::new();
    let mut start = 0usize;

    while start < content.len() {
        let chunk_start = skip_leading_whitespace(content, start);
        if chunk_start >= content.len() {
            break;
        }
        let mut best: Option<(usize, f64)> = None;
        for b in &boundaries {
            if b.offset <= chunk_start {
                continue;
            }
            let tok = estimate_tokens(&content[chunk_start..b.offset]);
            if tok > cap_tokens {
                break;
            }
            let dist = (tok as f64 - target as f64).abs();
            let score = b.score * (-(dist / scale).min(10.0)).exp();
            if best.map(|(_, s)| score > s).unwrap_or(true) {
                best = Some((b.offset, score));
            }
        }
        let end = match best {
            Some((offset, _)) => offset,
            None => hard_split_point(content, chunk_start, target),
        };
        if end <= chunk_start {
            break;
        }
        let text = content[chunk_start..end].trim_end().to_string();
        if !text.is_empty() {
            chunks.push(ChunkResult {
                text,
                offset: chunk_start,
            });
        }
        start = end;
    }

    if chunks.is_empty() {
        vec![ChunkResult {
            text: content.to_string(),
            offset: 0,
        }]
    } else {
        chunks
    }
}

/// Return the path label, defaulting to "root" when empty.
fn path_or_root(path: &str) -> String {
    if path.is_empty() {
        "root".into()
    } else {
        path.into()
    }
}

/// Extract an identity string from a JSON object using well-known keys.
fn extract_identity(map: &serde_json::Map<String, serde_json::Value>) -> String {
    IDENTITY_KEYS
        .iter()
        .find_map(|&k| {
            map.get(k).and_then(|v| match v {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
        })
        .unwrap_or_default()
}

/// Build a display title from a path and identity string.
fn build_title(path: &str, identity: &str) -> String {
    if !identity.is_empty() && !path.is_empty() {
        format!("{path} ({identity})")
    } else if !identity.is_empty() {
        identity.to_string()
    } else {
        path.to_string()
    }
}

/// Build a child path by appending a key to the current path.
fn child_path(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_string()
    } else {
        format!("{path}.{key}")
    }
}

/// Walk a JSON object, emitting leaf values and recursing into nested structures.
fn walk_json_object(
    map: &serde_json::Map<String, serde_json::Value>,
    path: &str,
    results: &mut Vec<(String, String)>,
    max_depth: usize,
    depth: usize,
) {
    let identity = extract_identity(map);
    let title = build_title(path, &identity);

    let mut leaf_parts = Vec::new();
    for (key, value) in map {
        let cp = child_path(path, key);
        if value.is_object() || value.is_array() {
            walk_json(value, &cp, results, max_depth, depth + 1);
        } else {
            leaf_parts.push(format!("{key}: {value}"));
        }
    }

    if !leaf_parts.is_empty() {
        let final_title = if title.is_empty() {
            path_or_root(path)
        } else {
            title
        };
        results.push((final_title, leaf_parts.join("\n")));
    }
}

/// Walk a JSON array, batching scalars and recursing into nested structures.
fn walk_json_array(
    arr: &[serde_json::Value],
    path: &str,
    results: &mut Vec<(String, String)>,
    max_depth: usize,
    depth: usize,
) {
    let mut batch: Vec<String> = Vec::new();
    let mut batch_size: usize = 0;

    for (i, item) in arr.iter().enumerate() {
        if item.is_object() || item.is_array() {
            let item_str = serde_json::to_string(item).unwrap_or_default();
            if batch_size + item_str.len() > JSON_BATCH_SIZE && !batch.is_empty() {
                results.push((format!("{path}[batch]"), batch.join("\n")));
                batch.clear();
                batch_size = 0;
            }

            if let Some(obj) = item.as_object() {
                let identity = extract_identity(obj);
                let cp = if identity.is_empty() {
                    format!("{path}[{i}]")
                } else {
                    format!("{path}[{identity}]")
                };
                walk_json(item, &cp, results, max_depth, depth + 1);
            } else {
                batch.push(item_str.clone());
                batch_size += item_str.len();
            }
        } else {
            let s = item.to_string();
            batch_size += s.len();
            batch.push(s);
        }
    }

    if !batch.is_empty() {
        results.push((format!("{path}[batch]"), batch.join("\n")));
    }
}

/// Recursively walk a JSON tree, producing (title, content) pairs.
fn walk_json(
    data: &serde_json::Value,
    path: &str,
    results: &mut Vec<(String, String)>,
    max_depth: usize,
    depth: usize,
) {
    if depth > max_depth {
        let serialized = serde_json::to_string(data).unwrap_or_default();
        results.push((path_or_root(path), serialized));
        return;
    }

    match data {
        serde_json::Value::Object(map) => {
            walk_json_object(map, path, results, max_depth, depth);
        }
        serde_json::Value::Array(arr) => {
            walk_json_array(arr, path, results, max_depth, depth);
        }
        _ => {
            results.push((path_or_root(path), data.to_string()));
        }
    }
}

/// Split a JSON value into Document chunks for indexing.
pub fn chunk_json(data: &serde_json::Value, source_path: &str) -> Vec<Document> {
    if data.is_null() {
        return Vec::new();
    }

    let mut pairs: Vec<(String, String)> = Vec::new();
    walk_json(data, "", &mut pairs, JSON_MAX_DEPTH, 0);

    pairs
        .into_iter()
        .enumerate()
        .map(|(i, (title, content))| Document {
            id: format!("json_{i}"),
            content: format!("{title}\n{content}"),
            path: source_path.to_string(),
            content_type: "code".to_string(),
            modified_at: 0,
            indexed_at: 0,
            freshness_bucket: String::new(),
            retention_signal: String::new(),
            parent_id: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- chunk_text tests --

    #[test]
    fn short_content_returns_single_chunk() {
        let result = chunk_text("hello world", 2000, 200);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "hello world");
        assert_eq!(result[0].offset, 0);
    }

    #[test]
    fn markdown_headings_split_content() {
        let content = "# Title\n\nParagraph one.\n\n## Section\n\nParagraph two.";
        let result = chunk_text(content, 20, 0);
        assert!(
            result.len() >= 2,
            "expected >=2 chunks, got {}",
            result.len()
        );
    }

    #[test]
    fn paragraph_split_when_no_headings() {
        let content = "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.";
        let result = chunk_text(content, 25, 0);
        assert!(
            result.len() >= 2,
            "expected >=2 chunks, got {}",
            result.len()
        );
    }

    #[test]
    fn hard_split_for_long_text_without_structure() {
        let content = "a".repeat(100);
        let result = chunk_text(&content, 30, 0);
        assert!(
            result.len() >= 3,
            "expected >=3 chunks, got {}",
            result.len()
        );
        // Each chunk should be at most 30 chars (except possibly with overlap)
        for chunk in &result {
            assert!(
                chunk.text.len() <= 30,
                "chunk too long: {}",
                chunk.text.len()
            );
        }
    }

    #[test]
    fn overlap_adds_previous_chunk_tail() {
        let content = "a".repeat(100);
        let result = chunk_text(&content, 30, 10);
        assert!(result.len() >= 2);
        // First chunk has no overlap
        assert_eq!(result[0].text.len(), 30);
        // Second chunk should contain overlap from first
        if result.len() > 1 {
            // The second chunk starts with overlap from the first
            assert!(!result[1].text.is_empty());
        }
    }

    #[test]
    fn empty_content_returns_single_chunk() {
        let result = chunk_text("", 2000, 200);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "");
    }

    #[test]
    fn default_params_work() {
        let content = "short text";
        let result = chunk_text_default(content);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].text, "short text");
    }

    // -- split_at_headings tests --

    #[test]
    fn headings_split_correctly() {
        let content = "Preamble\n\n# H1\n\nBody1\n\n## H2\n\nBody2";
        let sections = split_at_headings(content);
        assert!(sections.len() >= 2);
        // First section should be preamble
        assert!(sections[0].1.contains("Preamble"));
    }

    #[test]
    fn no_headings_returns_empty() {
        let sections = split_at_headings("just plain text");
        assert!(sections.is_empty());
    }

    // -- split_at_paragraphs tests --

    #[test]
    fn paragraphs_split_at_double_newline() {
        let content = "Para one.\n\nPara two.\n\nPara three.";
        let sections = split_at_paragraphs(content, 0);
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].1, "Para one.");
        assert_eq!(sections[1].1, "Para two.");
        assert_eq!(sections[2].1, "Para three.");
    }

    // -- hard_split tests --

    #[test]
    fn hard_split_produces_correct_sizes() {
        let text = "abcdefghij"; // 10 chars
        let sections = hard_split(text, 3, 0);
        assert_eq!(sections.len(), 4); // 3+3+3+1
        assert_eq!(sections[0].1, "abc");
        assert_eq!(sections[1].1, "def");
        assert_eq!(sections[2].1, "ghi");
        assert_eq!(sections[3].1, "j");
    }

    // -- merge tests --

    #[test]
    fn merge_combines_small_sections() {
        let sections = vec![(0, "aaa".to_string()), (10, "bbb".to_string())];
        let merged = merge_sections(sections, 20);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].1.contains("aaa"));
        assert!(merged[0].1.contains("bbb"));
    }

    #[test]
    fn merge_keeps_large_sections_separate() {
        let sections = vec![(0, "a".repeat(15)), (20, "b".repeat(15))];
        let merged = merge_sections(sections, 20);
        assert_eq!(merged.len(), 2);
    }

    // -- chunk_json tests --

    #[test]
    fn chunk_json_empty_returns_empty() {
        let data = serde_json::Value::Null;
        let result = chunk_json(&data, "/test.json");
        assert!(result.is_empty());
    }

    #[test]
    fn chunk_json_simple_object() {
        let data: serde_json::Value = serde_json::json!({
            "name": "test",
            "value": 42
        });
        let result = chunk_json(&data, "/test.json");
        assert!(!result.is_empty());
        assert_eq!(result[0].path, "/test.json");
        assert_eq!(result[0].content_type, "code");
    }

    #[test]
    fn chunk_json_nested_object() {
        let data: serde_json::Value = serde_json::json!({
            "name": "root",
            "child": {
                "id": "c1",
                "data": "hello"
            }
        });
        let result = chunk_json(&data, "/nested.json");
        assert!(
            result.len() >= 2,
            "expected >=2 chunks, got {}",
            result.len()
        );
    }

    #[test]
    fn chunk_json_array_with_objects() {
        let data: serde_json::Value = serde_json::json!([
            {"name": "item1", "val": 1},
            {"name": "item2", "val": 2}
        ]);
        let result = chunk_json(&data, "/arr.json");
        assert!(!result.is_empty());
    }

    #[test]
    fn chunk_json_uses_identity_keys() {
        let data: serde_json::Value = serde_json::json!({
            "title": "My Doc",
            "body": "content here"
        });
        let result = chunk_json(&data, "/id.json");
        assert!(!result.is_empty());
        // The title should appear in the chunk content
        assert!(result[0].content.contains("My Doc"));
    }

    #[test]
    fn chunk_json_document_ids_are_sequential() {
        let data: serde_json::Value = serde_json::json!({
            "a": {"x": 1},
            "b": {"y": 2}
        });
        let result = chunk_json(&data, "/seq.json");
        for (i, doc) in result.iter().enumerate() {
            assert_eq!(doc.id, format!("json_{i}"));
        }
    }
}

#[cfg(test)]
mod structured_tests {
    use super::*;

    #[test]
    fn estimate_tokens_roughly_char_over_four() {
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens(&"a".repeat(400)), 100);
    }

    #[test]
    fn short_content_single_chunk() {
        let chunks = chunk_text_structured("# Title\n\nshort body", 900);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].offset, 0);
    }

    #[test]
    fn empty_content_single_chunk() {
        let chunks = chunk_text_structured("", 900);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "");
    }

    #[test]
    fn markdown_sections_split_near_headings() {
        let para = "word ".repeat(80);
        let content = format!("# One\n\n{para}\n\n## Two\n\n{para}\n\n## Three\n\n{para}\n");
        let chunks = chunk_text_structured(&content, 100);
        assert!(chunks.len() >= 3, "got {} chunks", chunks.len());
        for chunk in &chunks {
            assert!(chunk.text.len() <= 100 * 4 * 2, "too long: {}", chunk.text.len());
            assert!(content[chunk.offset..].starts_with(&chunk.text));
        }
        assert!(chunks.iter().any(|c| c.text.contains("## Two")));
    }

    #[test]
    fn code_block_is_not_split() {
        let intro = "intro text ".repeat(20);
        let code = "```rust\nfn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\n```";
        let tail = "tail text ".repeat(30);
        let content = format!("# Doc\n\n{intro}\n\n{code}\n\n{tail}");
        let chunks = chunk_text_structured(&content, 45);
        let code_chunks: Vec<_> = chunks
            .iter()
            .filter(|c| c.text.contains("```rust"))
            .collect();
        assert_eq!(code_chunks.len(), 1);
        assert!(code_chunks[0].text.contains("fn d() {}"));
        assert!(code_chunks[0].text.contains("```"));
    }

    #[test]
    fn boundaries_within_fence_are_excluded() {
        let content = "# H\n\n```\nline one\n\nline two\n```\n\nafter";
        let boundaries = collect_boundaries(content);
        let fence_end = content.find("after").unwrap();
        let boundary_offsets: Vec<usize> = boundaries.iter().map(|b| b.offset).collect();
        assert!(boundary_offsets.contains(&fence_end));
        let inside = content.find("line two").unwrap();
        assert!(!boundary_offsets.contains(&inside));
    }
}
