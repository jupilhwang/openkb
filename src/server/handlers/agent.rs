//! Agent-facing JSON tool handlers: openkb_search/query/get/add/list/memory.

use serde_json::{json, Value};

use crate::chunker::{chunk_text_structured, STRUCTURED_TARGET_TOKENS};
use crate::memory_blocks::ListFilters;
use crate::memory_search::SearchMode;
use crate::resources::ResourceStore;
use crate::vfs::VirtualFs;

use super::super::params::{
    AgentAddParams, AgentGetParams, AgentListParams, AgentQueryParams, AgentSearchParams,
    MemoryParams, WorkspaceParams,
};
use super::super::McpServer;
use super::search::MemorySearchParams;
use super::search::{memory_block_to_hit, SearchHit};

impl McpServer {
    pub async fn handle_agent_search(&self, params: AgentSearchParams) -> String {
        let query = params.query.clone().unwrap_or_default();
        if query.trim().is_empty() {
            return err_json("query is required");
        }
        let collection = params
            .collection
            .clone()
            .unwrap_or_else(|| "all".to_string())
            .to_lowercase();
        if !matches!(collection.as_str(), "all" | "documents" | "memory") {
            return err_json(&format!("invalid collection '{collection}'"));
        }
        let mode_raw = params.mode.clone().unwrap_or_else(|| "hybrid".to_string());
        let mode = match SearchMode::parse(&mode_raw) {
            Some(m) => m,
            None => return err_json(&format!("invalid mode '{mode_raw}'")),
        };
        let limit = params.top_k.or(params.limit).unwrap_or(5).clamp(1, 100) as usize;
        let expand = params.expand.unwrap_or(matches!(mode, SearchMode::Hybrid));
        let collect_limit = if params.kind.is_some() || params.tags.is_some() {
            (limit.saturating_mul(10)).clamp(50, 500)
        } else {
            limit
        };
        let mut hits = Vec::new();
        let mut errors = Vec::new();

        if collection == "documents" || collection == "all" {
            match self
                .collect_document_hits(
                    &query,
                    collect_limit,
                    params.path_excludes.as_deref(),
                    mode,
                    expand,
                    2.0,
                )
                .await
            {
                Ok(h) => hits.extend(h),
                Err(e) => {
                    if collection == "documents" {
                        errors.push(e);
                    }
                }
            }
        }
        if collection == "memory" || collection == "all" {
            let mp = MemorySearchParams {
                tags: params.tags.as_deref(),
                min_importance: params.min_importance,
                max_age_days: params.max_age_days,
                decay_aware: params.decay_aware.unwrap_or(false),
                project: params.project.as_deref(),
            };
            match self
                .collect_memory_hits(&query, collect_limit, mode, &mp)
                .await
            {
                Ok(h) => hits.extend(h),
                Err(e) => errors.push(e),
            }
        }
        if hits.is_empty() && !errors.is_empty() && collection != "all" {
            return err_json(&errors.join("; "));
        }
        self.annotate_resources(&mut hits).await;
        if let Some(kind) = params.kind.as_deref() {
            apply_kind_filter(&mut hits, kind);
        }
        if let Some(tags) = params.tags.as_deref() {
            apply_tag_filter(&mut hits, tags);
        }
        hit_sort(&mut hits);
        hits.truncate(limit);
        ok_json(
            &self.state.config.vfs_root,
            &hits,
            if errors.is_empty() {
                None
            } else {
                Some(errors.join("; "))
            },
            &query,
        )
    }

    pub async fn handle_agent_query(&self, params: AgentQueryParams) -> String {
        if params.query.trim().is_empty() {
            return err_json("query is required");
        }
        let query = params.query.clone();
        let collection = params
            .collection
            .clone()
            .unwrap_or_else(|| "all".to_string())
            .to_lowercase();
        if !matches!(collection.as_str(), "all" | "documents" | "memory") {
            return err_json(&format!("invalid collection '{collection}'"));
        }
        let limit = params.top_k.unwrap_or(5).clamp(1, 100) as usize;
        let expand = params.expand.unwrap_or(true);
        let weight = params.query_weight.unwrap_or(2.0).clamp(0.1, 10.0);
        let mut hits = Vec::new();
        let mut errors = Vec::new();

        if collection == "documents" || collection == "all" {
            match self
                .collect_document_hits(&query, limit, None, SearchMode::Hybrid, expand, weight)
                .await
            {
                Ok(h) => hits.extend(h),
                Err(e) => {
                    if collection == "documents" {
                        errors.push(e);
                    }
                }
            }
        }
        if collection == "memory" || collection == "all" {
            let mp = MemorySearchParams {
                tags: params.tags.as_deref(),
                min_importance: params.min_importance,
                max_age_days: params.max_age_days,
                decay_aware: false,
                project: params.project.as_deref(),
            };
            match self
                .collect_memory_hits(&query, limit, SearchMode::Hybrid, &mp)
                .await
            {
                Ok(h) => hits.extend(h),
                Err(e) => errors.push(e),
            }
        }
        if hits.is_empty() && !errors.is_empty() && collection != "all" {
            return err_json(&errors.join("; "));
        }
        self.annotate_resources(&mut hits).await;
        hit_sort(&mut hits);
        hits.truncate(limit);
        let mut value = response_json(
            &hits,
            if errors.is_empty() {
                None
            } else {
                Some(errors.join("; "))
            },
        );
        value["query"] = json!(query);
        value["query_weight"] = json!(weight);
        value["expand"] = json!(expand);
        value.to_string()
    }

    pub async fn handle_agent_get(&self, params: AgentGetParams) -> String {
        let explicit_label = params.label.clone().or_else(|| {
            params
                .target
                .as_deref()
                .and_then(|t| t.strip_prefix("memory://").map(String::from))
        });
        if let Some(label) = explicit_label {
            return self.agent_get_memory(&label).await;
        }
        let raw_target = params
            .target
            .clone()
            .or(params.uri.clone())
            .or(params.id.clone())
            .unwrap_or_default();
        if raw_target.trim().is_empty() {
            return err_json("target is required");
        }
        let target = normalize_get_target(&raw_target);
        let lines = match params.lines.as_deref() {
            Some(raw) => match parse_line_range(raw) {
                Ok(r) => Some(r),
                Err(e) => return err_json(&e),
            },
            None => None,
        };

        if let Some(doc) = self.find_document_by_id(&target).await {
            return self.build_doc_get_json(&doc, lines, params.chunk).await;
        }
        if let Some(result) = self
            .agent_get_path(&target, params.lines.as_deref(), lines, params.chunk)
            .await
        {
            return result;
        }
        let mem = self.agent_get_memory(&target).await;
        if !mem.contains("\"status\":\"error\"") {
            return mem;
        }
        err_json(&format!("not found: {target}"))
    }

    async fn agent_get_memory(&self, label: &str) -> String {
        let store = self.state.memory_store.lock().await;
        match store.get_block(label) {
            Ok(Some(block)) => {
                let mut hit = memory_block_to_hit(&block, 0.0);
                hit.snippet = block.content.clone();
                ok_json_single(&hit)
            }
            _ => err_json(&format!("memory block not found: {label}")),
        }
    }

    async fn find_document_by_id(&self, target: &str) -> Option<crate::types::Document> {
        let docs = self.state.documents.lock().await;
        docs.get(target).cloned()
    }

    async fn find_document_by_path(&self, target: &str) -> Option<crate::types::Document> {
        let docs = self.state.documents.lock().await;
        if let Some(exact) = docs.values().find(|d| d.path == target) {
            return Some(exact.clone());
        }
        let mut matches = docs.values().filter(|d| d.path.ends_with(target));
        let first = matches.next()?.clone();
        if matches.next().is_some() {
            return None;
        }
        Some(first)
    }

    async fn agent_get_path(
        &self,
        target: &str,
        lines_raw: Option<&str>,
        lines: Option<(usize, usize)>,
        chunk: Option<usize>,
    ) -> Option<String> {
        let vfs = VirtualFs::new(self.state.config.vfs_root.clone());
        let read_uri = if target.starts_with("viking://") {
            Some(target.to_string())
        } else {
            vfs.read(target).ok().map(|_| target.to_string())
        };
        if let Some(uri) = read_uri {
            let Ok(content) = vfs.read(&uri) else {
                return None;
            };
            let meta = self.resource_metadata(&uri).await;
            let title = heading_title(&content)
                .unwrap_or_else(|| uri.rsplit('/').next().unwrap_or(&uri).to_string());
            return Some(build_get_json(
                &uri,
                Some(uri.clone()),
                None,
                &title,
                &content,
                meta,
                lines,
                chunk,
            ));
        }
        if let Some(doc) = self.find_document_by_path(target).await {
            return Some(self.build_doc_get_json(&doc, lines, chunk).await);
        }
        if std::path::Path::new(target).is_file() {
            let Ok(content) = std::fs::read_to_string(target) else {
                return None;
            };
            let title = heading_title(&content)
                .unwrap_or_else(|| target.rsplit('/').next().unwrap_or(target).to_string());
            let meta = json!({"source": "file", "path": target});
            return Some(build_get_json(
                target,
                Some(target.to_string()),
                Some(target.to_string()),
                &title,
                &content,
                meta,
                lines,
                chunk,
            ));
        }
        let _ = lines_raw;
        None
    }

    async fn build_doc_get_json(
        &self,
        doc: &crate::types::Document,
        lines: Option<(usize, usize)>,
        chunk: Option<usize>,
    ) -> String {
        let title = heading_title(&doc.content).unwrap_or_else(|| {
            doc.path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| doc.id.clone())
        });
        let mut meta = json!({
            "source": "document",
            "content_type": doc.content_type,
            "modified_at": doc.modified_at,
            "indexed_at": doc.indexed_at,
            "parent_id": doc.parent_id,
            "title": title,
        });
        if !doc.path.is_empty() {
            if let Ok(rel) =
                std::path::Path::new(&doc.path).strip_prefix(&self.state.config.vfs_root)
            {
                let uri = format!("viking://{}", rel.to_string_lossy());
                let resource = self.resource_metadata(&uri).await;
                if let Some(obj) = resource.as_object() {
                    for (k, v) in obj {
                        meta[k] = v.clone();
                    }
                }
            }
        }
        build_get_json(
            &doc.id,
            None,
            if doc.path.is_empty() {
                None
            } else {
                Some(doc.path.clone())
            },
            &title,
            &doc.content,
            meta,
            lines,
            chunk,
        )
    }

    async fn resource_metadata(&self, uri: &str) -> Value {
        let store = ResourceStore::new(&self.state.config.vfs_root);
        let target_rel = uri
            .strip_prefix("viking://")
            .unwrap_or(uri)
            .trim_matches('/')
            .to_string();
        let Ok(records) = store.list() else {
            return json!({});
        };
        let mut best: Option<(usize, Value)> = None;
        for record in records {
            let rec_rel = record
                .uri
                .strip_prefix("viking://")
                .unwrap_or(&record.uri)
                .trim_matches('/')
                .to_string();
            let matches = target_rel == rec_rel
                || target_rel.starts_with(&format!("{rec_rel}/"))
                || rec_rel.starts_with(&format!("{target_rel}/"));
            if matches {
                let len = rec_rel.len();
                if best.as_ref().map(|(l, _)| len > *l).unwrap_or(true) {
                    best = Some((
                        len,
                        json!({
                            "resource_uri": record.uri,
                            "description": record.description,
                            "tags": record.tags,
                            "kind": record.kind,
                            "source": record.source,
                            "updated_at": record.last_refreshed,
                            "canonical": record.canonical,
                        }),
                    ));
                }
            }
        }
        best.map(|(_, v)| v).unwrap_or_else(|| json!({}))
    }

    pub async fn handle_agent_add(&self, p: AgentAddParams) -> String {
        let ws = WorkspaceParams {
            action: "ingest".to_string(),
            uri: None,
            path: p.path.clone(),
            content: None,
            pattern: None,
            query: p.query.clone(),
            source: p.source.clone(),
            to: p.to.clone(),
            description: p.description.clone(),
            tags: p.tags.clone(),
            site: p.site,
            watch_interval: p.watch_interval,
            max_depth: None,
            limit: None,
            name: None,
            peer_id: None,
            namespace: None,
            depth: p.depth,
            max_pages: p.max_pages,
            delay_ms: p.delay_ms,
            same_prefix: p.same_prefix.clone(),
            sitemap: p.sitemap,
            table: p.table.clone(),
            url_env: p.url_env.clone(),
            db_url: p.db_url.clone(),
            exclude: p.exclude.clone(),
            connector: p.connector.clone(),
            params: p.params.clone(),
        };
        match super::workspace::ingest_from_params(&self.state.config, &ws).await {
            Ok(record) => {
                let _ = crate::server::sync_vfs_index(&self.state.config).await;
                self.reload_vfs_docs().await;
                let hit = SearchHit {
                    id: record.uri.clone(),
                    uri: Some(record.uri.clone()),
                    path: None,
                    title: Some(record.kind.clone()),
                    snippet: record.description.clone(),
                    score: 0.0,
                    metadata: json!({
                        "source": "resource",
                        "kind": record.kind,
                        "source_uri": record.source,
                        "description": record.description,
                        "tags": record.tags,
                        "watch_interval": record.watch_interval,
                    }),
                };
                ok_json_single(&hit)
            }
            Err(e) => err_json(&e),
        }
    }

    pub async fn handle_agent_list(&self, params: AgentListParams) -> String {
        let kind = params
            .kind
            .or(params.collection)
            .unwrap_or_else(|| "resources".to_string())
            .to_lowercase();
        if !matches!(
            kind.as_str(),
            "resources" | "docs" | "documents" | "memory" | "all"
        ) {
            return err_json(&format!("invalid kind '{kind}'"));
        }
        let limit = params.limit.unwrap_or(20).clamp(1, 500) as usize;
        let mut hits: Vec<SearchHit> = Vec::new();

        if kind == "resources" || kind == "all" {
            let store = ResourceStore::new(&self.state.config.vfs_root);
            if let Ok(records) = store.list() {
                for r in records {
                    hits.push(SearchHit {
                        id: r.uri.clone(),
                        uri: Some(r.uri.clone()),
                        path: None,
                        title: Some(r.kind.clone()),
                        snippet: r.description.clone(),
                        score: 0.0,
                        metadata: json!({
                            "source": "resource",
                            "kind": r.kind,
                            "source_uri": r.source,
                            "description": r.description,
                            "tags": r.tags,
                            "watch_interval": r.watch_interval,
                            "updated_at": r.last_refreshed,
                            "canonical": r.canonical,
                        }),
                    });
                }
            }
        }
        if kind == "docs" || kind == "documents" || kind == "all" {
            let docs = self.state.documents.lock().await;
            for d in docs.values() {
                hits.push(SearchHit {
                    id: d.id.clone(),
                    uri: None,
                    path: Some(d.path.clone()),
                    title: Some(d.path.rsplit('/').next().unwrap_or(&d.id).to_string()),
                    snippet: crate::server::preview(&d.content, 200),
                    score: 0.0,
                    metadata: json!({
                        "source": "document",
                        "content_type": d.content_type,
                        "modified_at": d.modified_at,
                        "indexed_at": d.indexed_at,
                    }),
                });
            }
        }
        if kind == "memory" || kind == "all" {
            let store = self.state.memory_store.lock().await;
            let filters = ListFilters {
                scope: Some("all".to_string()),
                project: params.project.clone(),
                include_global: params.project.is_some(),
                tags: params.tags.clone(),
                include_event_logs: false,
                ..Default::default()
            };
            if let Ok(blocks) = store.list_blocks(&filters) {
                for b in blocks {
                    hits.push(memory_block_to_hit(&b, 0.0));
                }
            }
        }
        if params.tags.is_some() && !matches!(kind.as_str(), "memory" | "all") {
            apply_tag_filter(&mut hits, params.tags.as_deref().unwrap_or(&[]));
        }
        hits.truncate(limit);
        let mut value = response_json(&hits, None);
        value["kind"] = json!(kind);
        value.to_string()
    }

    pub async fn handle_agent_memory(&self, mut params: MemoryParams) -> String {
        if params.action == "remember" {
            params.action = "set".to_string();
        }
        let text = self.handle_memory(params).await;
        if text.starts_with('❌') {
            json!({"status": "error", "error": text, "results": []}).to_string()
        } else {
            json!({"status": "ok", "result": text, "results": []}).to_string()
        }
    }

    async fn annotate_resources(&self, hits: &mut [SearchHit]) {
        let store = ResourceStore::new(&self.state.config.vfs_root);
        let Ok(records) = store.list() else {
            return;
        };
        if records.is_empty() {
            return;
        }
        for hit in hits.iter_mut() {
            let Some(path) = hit.path.as_deref() else {
                continue;
            };
            let Ok(rel) = std::path::Path::new(path).strip_prefix(&self.state.config.vfs_root)
            else {
                continue;
            };
            let target_rel = rel.to_string_lossy().replace('\\', "/");
            let mut best: Option<(usize, &crate::resources::ResourceRecord)> = None;
            for record in &records {
                let rec_rel = record
                    .uri
                    .strip_prefix("viking://")
                    .unwrap_or(&record.uri)
                    .trim_matches('/');
                if target_rel == rec_rel || target_rel.starts_with(&format!("{rec_rel}/")) {
                    if best
                        .as_ref()
                        .map(|(l, _)| rec_rel.len() > *l)
                        .unwrap_or(true)
                    {
                        best = Some((rec_rel.len(), record));
                    }
                }
            }
            if let Some((_, record)) = best {
                if let Some(obj) = hit.metadata.as_object_mut() {
                    obj.insert("resource_uri".into(), json!(record.uri));
                    obj.insert("description".into(), json!(record.description));
                    obj.insert("tags".into(), json!(record.tags));
                    obj.insert("kind".into(), json!(record.kind));
                }
            }
        }
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn expand_tilde_with_home(raw: &str, home: &std::path::Path) -> String {
    if raw == "~" {
        return home.to_string_lossy().into_owned();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest).to_string_lossy().into_owned();
    }
    raw.to_string()
}

fn normalize_get_target(raw: &str) -> String {
    let home = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("."));
    normalize_get_target_with_home(raw, &home)
}

fn normalize_get_target_with_home(raw: &str, home: &std::path::Path) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path = if rest == "localhost" || rest.is_empty() {
            String::new()
        } else if let Some(after) = rest.strip_prefix("localhost/") {
            format!("/{after}")
        } else {
            rest.to_string()
        };
        return expand_tilde_with_home(&percent_decode(&path), home);
    }
    expand_tilde_with_home(trimmed, home)
}

fn ok_json(
    vfs_root: &std::path::Path,
    hits: &[SearchHit],
    warning: Option<String>,
    query: &str,
) -> String {
    let mut value = response_json(hits, warning);
    value["query"] = json!(query);
    let _ = vfs_root;
    value.to_string()
}

fn response_json(hits: &[SearchHit], warning: Option<String>) -> Value {
    let mut value = json!({
        "status": "ok",
        "count": hits.len(),
        "results": hits,
    });
    if let Some(w) = warning {
        value["warning"] = json!(w);
    }
    value
}

fn ok_json_single(hit: &SearchHit) -> String {
    json!({"status": "ok", "count": 1, "results": [hit]}).to_string()
}

fn err_json(message: &str) -> String {
    json!({"status": "error", "error": message, "results": []}).to_string()
}

fn hit_sort(hits: &mut [SearchHit]) {
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
}

fn apply_kind_filter(hits: &mut Vec<SearchHit>, kind: &str) {
    let k = kind.to_lowercase();
    hits.retain(|h| {
        let src = h.metadata["source"].as_str().unwrap_or("").to_lowercase();
        if src == k
            || src == format!("{k}s")
            || src == "document" && matches!(k.as_str(), "documents" | "doc")
        {
            return true;
        }
        if let Some(mt) = h.metadata["memory_type"].as_str() {
            if mt.to_lowercase() == k {
                return true;
            }
        }
        if let Some(rt) = h.metadata["kind"].as_str() {
            if rt.to_lowercase() == k {
                return true;
            }
        }
        if let Some(ct) = h.metadata["content_type"].as_str() {
            if ct.to_lowercase() == k {
                return true;
            }
        }
        if let Some(p) = &h.path {
            if p.to_lowercase().ends_with(&format!(".{k}")) {
                return true;
            }
        }
        false
    });
}

fn apply_tag_filter(hits: &mut Vec<SearchHit>, wanted: &[String]) {
    if wanted.is_empty() {
        return;
    }
    hits.retain(|h| {
        let Some(tags) = h.metadata.get("tags").and_then(|t| t.as_array()) else {
            return false;
        };
        wanted.iter().all(|w| {
            tags.iter()
                .any(|t| t.as_str().map(|s| s == w).unwrap_or(false))
        })
    });
}

fn parse_line_range(raw: &str) -> Result<(usize, usize), String> {
    let (a, b) = raw
        .split_once(':')
        .ok_or_else(|| "lines must be A:B (1-based inclusive)".to_string())?;
    let start: usize = a
        .trim()
        .parse()
        .map_err(|_| "invalid line start".to_string())?;
    let end: usize = b
        .trim()
        .parse()
        .map_err(|_| "invalid line end".to_string())?;
    if start == 0 || end < start {
        return Err("line range must be 1-based and start <= end".to_string());
    }
    Ok((start, end))
}

fn apply_line_range(content: &str, range: (usize, usize)) -> (String, usize) {
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let start = range.0.saturating_sub(1).min(total);
    let end = range.1.min(total);
    let text = if start >= end {
        String::new()
    } else {
        lines[start..end].join("\n")
    };
    (text, total)
}

fn heading_title(content: &str) -> Option<String> {
    content.lines().find_map(|line| {
        let t = line.trim();
        t.strip_prefix("# ").map(|s| s.trim().to_string())
    })
}

fn build_get_json(
    id: &str,
    uri: Option<String>,
    path: Option<String>,
    title: &str,
    content: &str,
    mut metadata: Value,
    lines: Option<(usize, usize)>,
    chunk: Option<usize>,
) -> String {
    let mut snippet = content.to_string();
    if let Some(idx) = chunk {
        let chunks = chunk_text_structured(content, STRUCTURED_TARGET_TOKENS);
        if idx >= chunks.len() {
            return err_json(&format!(
                "chunk index {idx} out of range ({} chunks)",
                chunks.len()
            ));
        }
        if let Some(obj) = metadata.as_object_mut() {
            obj.insert("chunk_index".into(), json!(idx));
            obj.insert("chunk_count".into(), json!(chunks.len()));
            let prev = chunks
                .get(idx.wrapping_sub(1))
                .filter(|_| idx > 0)
                .map(|c| c.text.clone());
            let next = chunks.get(idx + 1).map(|c| c.text.clone());
            obj.insert("chunk_context".into(), json!({"prev": prev, "next": next}));
        }
        snippet = chunks[idx].text.clone();
    }
    if let Some(range) = lines {
        let (slice, total) = apply_line_range(&snippet, range);
        snippet = slice;
        if let Some(obj) = metadata.as_object_mut() {
            obj.insert("line_start".into(), json!(range.0));
            obj.insert("line_end".into(), json!(range.1));
            obj.insert("total_lines".into(), json!(total));
        }
    }
    let hit = SearchHit {
        id: id.to_string(),
        uri,
        path,
        title: Some(title.to_string()),
        snippet,
        score: 0.0,
        metadata,
    };
    ok_json_single(&hit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::memory_blocks::{MemoryBlock, MemoryBlockStore};
    use crate::server::state::AppState;
    use crate::server::{McpServer, SearchParams};
    use crate::tokenizer::tokenize;
    use crate::types::Document;
    use std::sync::Arc;

    async fn test_server() -> (tempfile::TempDir, McpServer) {
        let dir = tempfile::TempDir::new().unwrap();
        let config = Config {
            search_root: dir.path().to_path_buf(),
            db_path: dir.path().join("index.sqlite"),
            cache_dir: dir.path().to_path_buf(),
            vfs_root: dir.path().join("vfs"),
            embedding_model: "m".to_string(),
            embedding_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_base_url: "http://127.0.0.1:1/v1".to_string(),
            rerank_model: "r".to_string(),
            query_expansion_base_url: "http://127.0.0.1:1/v1".to_string(),
            query_expansion_model: "e".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        };
        let store = MemoryBlockStore::in_memory().unwrap();
        store
            .set_block(&MemoryBlock {
                label: "ErrorPattern_login".into(),
                content: "login retry timeout error pattern".into(),
                description: "login errors".into(),
                tags: vec!["error-pattern".into()],
                ..Default::default()
            })
            .unwrap();
        let conn = crate::server::open_doc_db(&config.db_path, &config.embedding_model).unwrap();
        let server = McpServer::new(Arc::new(AppState::new(config, store).with_doc_db(conn)));
        let docs = vec![
            Document {
                id: "docs/a.md".into(),
                content: "# Alpha\nline one\nline two hybrid search\nline three\nline four".into(),
                path: dir
                    .path()
                    .join("vfs/resources/docs/a.md")
                    .to_string_lossy()
                    .into_owned(),
                modified_at: 0,
                indexed_at: 0,
                freshness_bucket: String::new(),
                retention_signal: String::new(),
                parent_id: None,
                content_type: "prose".into(),
            },
            Document {
                id: "beta".into(),
                content: "beta unrelated content".into(),
                path: "/tmp/beta.md".into(),
                modified_at: 0,
                indexed_at: 0,
                freshness_bucket: String::new(),
                retention_signal: String::new(),
                parent_id: None,
                content_type: "prose".into(),
            },
        ];
        {
            let mut map = server.state.documents.lock().await;
            let mut bm25 = server.state.bm25_index.lock().await;
            for d in &docs {
                bm25.add_document(&d.id, &tokenize(&d.content));
                map.insert(d.id.clone(), d.clone());
            }
        }
        let resource_dir = dir.path().join("vfs/resources/docs");
        std::fs::create_dir_all(&resource_dir).unwrap();
        std::fs::write(resource_dir.join("a.md"), &docs[0].content).unwrap();
        let store = crate::resources::ResourceStore::new(&dir.path().join("vfs"));
        store
            .upsert(crate::resources::ResourceRecord {
                uri: "viking://resources/docs".into(),
                source: "/tmp/source".into(),
                kind: "dir".into(),
                description: "documentation".into(),
                tags: vec!["docs".into()],
                watch_interval: 0.0,
                last_refreshed: 123,
                canonical: None,
                etag: None,
                last_modified: None,
                content_hash: None,
                options: None,
                connector: None,
                state: None,
            })
            .unwrap();
        server
            .state
            .indexing_complete
            .store(true, std::sync::atomic::Ordering::Relaxed);
        server
            .state
            .bm25_ready
            .store(true, std::sync::atomic::Ordering::Relaxed);
        (dir, server)
    }

    #[tokio::test]
    async fn agent_search_returns_structured_results() {
        let (_dir, server) = test_server().await;
        let out = server
            .handle_agent_search(AgentSearchParams {
                query: Some("hybrid".into()),
                collection: Some("all".into()),
                kind: None,
                tags: None,
                project: None,
                mode: Some("bm25".into()),
                top_k: Some(5),
                limit: None,
                expand: Some(false),
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["status"], "ok");
        assert!(v["results"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "docs/a.md"));
        let r = v["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "docs/a.md")
            .unwrap();
        assert!(r["path"].is_string());
        assert!(r["snippet"].is_string());
        assert!(r["score"].is_number());
        assert_eq!(r["metadata"]["description"], "documentation");
        assert_eq!(r["metadata"]["tags"][0], "docs");
    }

    #[tokio::test]
    async fn agent_search_filters_tags_and_kind() {
        let (_dir, server) = test_server().await;
        let out = server
            .handle_agent_search(AgentSearchParams {
                query: Some("error".into()),
                collection: Some("memory".into()),
                kind: Some("memory".into()),
                tags: Some(vec!["error-pattern".into()]),
                project: None,
                mode: Some("bm25".into()),
                top_k: Some(5),
                limit: None,
                expand: Some(false),
                min_importance: None,
                max_age_days: None,
                decay_aware: None,
                path_excludes: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["results"][0]["id"], "ErrorPattern_login");
        assert_eq!(v["results"][0]["uri"], "memory://ErrorPattern_login");
    }

    #[tokio::test]
    async fn agent_get_by_uri_lines_chunk_and_memory() {
        let (_dir, server) = test_server().await;
        let out = server
            .handle_agent_get(AgentGetParams {
                target: Some("viking://resources/docs/a.md".into()),
                uri: None,
                id: None,
                label: None,
                lines: Some("2:3".into()),
                chunk: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["status"], "ok");
        assert_eq!(
            v["results"][0]["snippet"],
            "line one\nline two hybrid search"
        );
        assert_eq!(v["results"][0]["metadata"]["description"], "documentation");
        assert_eq!(v["results"][0]["metadata"]["tags"][0], "docs");
        assert_eq!(v["results"][0]["metadata"]["updated_at"], 123);

        let out = server
            .handle_agent_get(AgentGetParams {
                target: Some("docs/a.md".into()),
                uri: None,
                id: None,
                label: None,
                lines: None,
                chunk: Some(0),
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["results"][0]["metadata"]["chunk_index"], 0);
        assert!(v["results"][0]["metadata"]["chunk_count"].as_u64().unwrap() >= 1);

        let out = server
            .handle_agent_get(AgentGetParams {
                target: None,
                uri: None,
                id: None,
                label: Some("ErrorPattern_login".into()),
                lines: None,
                chunk: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert!(v["results"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("login retry"));
    }

    #[tokio::test]
    async fn agent_list_and_memory_remember() {
        let (dir, server) = test_server().await;
        let out = server
            .handle_agent_list(AgentListParams {
                kind: Some("resources".into()),
                collection: None,
                limit: Some(10),
                project: None,
                tags: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["results"][0]["uri"], "viking://resources/docs");

        let out = server
            .handle_agent_memory(MemoryParams {
                action: "remember".into(),
                label: Some("AgentPref_x".into()),
                content: Some("prefer concise answers".into()),
                scope: None,
                project: None,
                description: None,
                limit: None,
                tags: None,
                query: None,
                old_str: None,
                new_str: None,
                clear_project: None,
                importance: None,
                decay_aware: None,
                min_importance: None,
                include_archived: None,
                related_to: None,
                memory_type: None,
                durability: None,
                prediction: None,
                verify_by: None,
                outcome: None,
                include_event_logs: None,
                trigger: None,
                title: None,
                body: None,
                k: None,
                since: None,
                dry_run: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["status"], "ok");
        let _ = dir;
        let _ = SearchParams {
            query: None,
            collection: None,
            mode: None,
            expand: None,
            limit: None,
            doc_id: None,
            tags: None,
            min_importance: None,
            max_age_days: None,
            decay_aware: None,
            path_excludes: None,
            project: None,
        };
    }

    #[tokio::test]
    async fn agent_add_ingests_file() {
        let (dir, server) = test_server().await;
        let src = dir.path().join("added.md");
        std::fs::write(&src, "added content searchable").unwrap();
        let out = server
            .handle_agent_add(AgentAddParams {
                source: Some(src.to_string_lossy().into_owned()),
                path: None,
                to: None,
                description: Some("added doc".into()),
                tags: Some(vec!["new".into()]),
                watch_interval: None,
                site: None,
                depth: None,
                max_pages: None,
                delay_ms: None,
                same_prefix: None,
                sitemap: None,
                query: None,
                table: None,
                url_env: None,
                db_url: None,
                exclude: None,
                connector: None,
                params: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["status"], "ok");
        assert!(v["results"][0]["uri"]
            .as_str()
            .unwrap()
            .contains("added.md"));
    }

    #[test]
    fn normalize_get_target_expands_tilde_and_file_uri() {
        let home = std::path::Path::new("/home/tester");
        assert_eq!(
            normalize_get_target_with_home("~/Documents/guide.md", home),
            "/home/tester/Documents/guide.md"
        );
        assert_eq!(normalize_get_target_with_home("~", home), "/home/tester");
        assert_eq!(
            normalize_get_target_with_home("file:///tmp/my%20note.md", home),
            "/tmp/my note.md"
        );
        assert_eq!(
            normalize_get_target_with_home("file://localhost/tmp/a.md", home),
            "/tmp/a.md"
        );
        assert_eq!(
            normalize_get_target_with_home("file://~/docs/a.md", home),
            "/home/tester/docs/a.md"
        );
        assert_eq!(normalize_get_target_with_home("plain/id", home), "plain/id");
    }

    #[tokio::test]
    async fn agent_get_supports_file_uri_and_tilde_paths() {
        let dir = tempfile::TempDir::new().unwrap();
        let (_td, server) = test_server().await;
        let file = dir.path().join("my guide.md");
        std::fs::write(&file, "line one\nline two\nline three").unwrap();
        let uri = format!("file://{}", file.to_string_lossy().replace(' ', "%20"));
        let out = server
            .handle_agent_get(AgentGetParams {
                target: Some(uri),
                uri: None,
                id: None,
                label: None,
                lines: Some("2:3".into()),
                chunk: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["status"], "ok", "out: {out}");
        assert_eq!(v["results"][0]["snippet"], "line two\nline three");
        assert_eq!(v["results"][0]["metadata"]["source"], "file");

        let out = server
            .handle_agent_get(AgentGetParams {
                target: Some(file.to_string_lossy().into_owned()),
                uri: None,
                id: None,
                label: None,
                lines: Some("1:1".into()),
                chunk: None,
            })
            .await;
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["results"][0]["snippet"], "line one");
    }
}
