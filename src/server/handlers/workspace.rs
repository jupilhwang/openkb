//! Workspace tool handlers: virtual filesystem, resources, skills, and peers.

use crate::config::Config;
use crate::context_tree::ContextTree;
use crate::peers::{self, PeerRecord, PeerStore};
use crate::resources::{self, IngestOptions, ResourceStore};
use crate::skills::SkillStore;
use crate::vfs::VirtualFs;

use super::super::format::status;
use super::super::params::WorkspaceParams;
use super::super::McpServer;

impl McpServer {
    /// Handle the workspace tool.
    pub async fn handle_workspace(&self, params: WorkspaceParams) -> String {
        let result = run_workspace(&self.state.config, &params).await;
        if matches!(params.action.as_str(), "ingest" | "refresh") && !result.starts_with('❌') {
            self.reload_vfs_docs().await;
        }
        result
    }

    pub(crate) async fn reload_vfs_docs(&self) {
        // sync_vfs_index has already updated the graph; only refresh in-memory search.
        let docs = crate::indexer::index_vfs_resources(&self.state.config.vfs_root);
        let keep: std::collections::HashSet<&str> = docs.iter().map(|d| d.id.as_str()).collect();
        let resource_root = self.state.config.vfs_root.join("resources");
        let mut doc_map = self.state.documents.lock().await;
        let stale: Vec<String> = doc_map
            .values()
            .filter(|d| {
                std::path::Path::new(&d.path).starts_with(&resource_root)
                    && !keep.contains(d.id.as_str())
            })
            .map(|d| d.id.clone())
            .collect();
        let mut bm25 = self.state.bm25_index.lock().await;
        for id in stale {
            doc_map.remove(&id);
            bm25.remove_document(&id);
        }
        for doc in &docs {
            doc_map.insert(doc.id.clone(), doc.clone());
            let tokens = crate::tokenizer::tokenize(&doc.content);
            bm25.add_document(&doc.id, &tokens);
        }
    }
}

/// Execute a workspace action against the configured VFS root.
pub async fn run_workspace(config: &Config, params: &WorkspaceParams) -> String {
    let vfs = VirtualFs::new(config.vfs_root.clone());
    let store = ResourceStore::new(vfs.root());

    match params.action.as_str() {
        // Virtual filesystem
        "list" => vfs_list(&vfs, params.uri.as_deref().unwrap_or("")),
        "tree" => vfs_tree(
            &vfs,
            params.uri.as_deref().unwrap_or(""),
            params.max_depth.unwrap_or(3),
        ),
        "read" => vfs_read(&vfs, params),
        "write" => vfs_write(&vfs, params),
        "glob" => vfs_glob(&vfs, params),
        "grep" => vfs_grep(&vfs, params),
        "find" => vfs_find(&vfs, params),
        // Resources
        "ingest" => workspace_ingest(&vfs, &store, config, params).await,
        "resources" => resources_list(&store),
        "watches" => watches_list(&store),
        "cancel_watch" => cancel_watch(&store, params),
        "refresh" => refresh_due(&vfs, &store, config).await,
        // Skills
        "skills" => skills_list(&vfs),
        "skill" => skills_load(&vfs, params),
        "skill_search" => skills_search(&vfs, params),
        // Peers
        "peers" => peers_list(&vfs),
        "peer_get" => peers_get(&vfs, params),
        "peer_set" => peers_set(&vfs, params),
        "peer_delete" => peers_delete(&vfs, params),
        "peer_classify" => peers_classify(params),
        // Context metadata tree
        "context_add" => context_add(&vfs, params),
        "context_list" | "contexts" => context_list(&vfs),
        "context_remove" => context_remove(&vfs, params),
        other => status(
            "❌",
            "Error",
            &format!(
                "invalid action: '{other}'. Use 'list', 'tree', 'read', 'write', \
                     'glob', 'grep', 'find', 'ingest', 'resources', 'watches', \
                     'cancel_watch', 'refresh', 'skills', 'skill', 'skill_search', \
                     'peers', 'peer_get', 'peer_set', 'peer_delete', 'peer_classify', \
                     'context_add', 'context_list', or 'context_remove'"
            ),
        ),
    }
}

fn require<'a>(value: Option<&'a str>, name: &str) -> Result<&'a str, String> {
    value
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("'{name}' is required"))
}

fn vfs_list(vfs: &VirtualFs, uri: &str) -> String {
    match vfs.list(uri) {
        Ok(entries) if entries.is_empty() => status("ℹ️", "Empty", "no entries"),
        Ok(entries) => entries
            .iter()
            .map(|e| {
                if e.is_dir {
                    format!("d {}", e.path)
                } else {
                    format!("f {} ({})", e.path, e.size)
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_tree(vfs: &VirtualFs, uri: &str, max_depth: usize) -> String {
    match vfs.tree(uri, max_depth) {
        Ok(entries) if entries.is_empty() => status("ℹ️", "Empty", "no entries"),
        Ok(entries) => entries
            .iter()
            .map(|e| {
                if e.is_dir {
                    format!("d {}", e.path)
                } else {
                    format!("f {} ({})", e.path, e.size)
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_read(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let uri = match require(params.uri.as_deref().or(params.path.as_deref()), "uri") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match vfs.read(uri) {
        Ok(content) => content,
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_write(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let uri = match require(params.uri.as_deref().or(params.path.as_deref()), "uri") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    let content = params.content.as_deref().unwrap_or("");
    match vfs.write(uri, content) {
        Ok(()) => status(
            "✅",
            "Written",
            &format!("wrote {} bytes to {uri}", content.len()),
        ),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_glob(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let pattern = match require(params.pattern.as_deref(), "pattern") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match vfs.glob(pattern) {
        Ok(paths) if paths.is_empty() => status("ℹ️", "No matches", "no files matched"),
        Ok(paths) => paths.join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_grep(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let pattern = match require(params.pattern.as_deref(), "pattern") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    let uri = params.uri.as_deref().unwrap_or("");
    match vfs.grep(pattern, uri) {
        Ok(matches) if matches.is_empty() => status("ℹ️", "No matches", "no lines matched"),
        Ok(matches) => matches
            .iter()
            .map(|m| format!("{}:{}: {}", m.path, m.line, m.text))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn vfs_find(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let query = params
        .query
        .as_deref()
        .or(params.pattern.as_deref())
        .unwrap_or("");
    if query.is_empty() {
        return status("❌", "Error", "'query' is required");
    }
    let uri = params.uri.as_deref().unwrap_or("");
    match vfs.find(query, uri) {
        Ok(paths) if paths.is_empty() => status("ℹ️", "No matches", "no files matched"),
        Ok(paths) => paths.join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

pub(crate) async fn ingest_from_params(
    config: &Config,
    params: &WorkspaceParams,
) -> Result<crate::resources::ResourceRecord, String> {
    let vfs = VirtualFs::new(config.vfs_root.clone());
    let store = ResourceStore::new(vfs.root());
    let connector = params.connector.clone();
    let params_map: std::collections::BTreeMap<String, serde_json::Value> = match &params.params {
        Some(serde_json::Value::Object(map)) => {
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        }
        Some(_) => return Err("'params' must be a JSON object".to_string()),
        None => Default::default(),
    };
    let source = params
        .source
        .as_deref()
        .or(params.path.as_deref())
        .unwrap_or("");
    if source.is_empty()
        && params.db_url.is_none()
        && params.url_env.is_none()
        && connector.is_none()
    {
        return Err("'source' is required".to_string());
    }
    let opts = IngestOptions {
        to: params.to.clone(),
        description: params.description.clone().unwrap_or_default(),
        tags: params.tags.clone().unwrap_or_default(),
        site: params.site.unwrap_or(false),
        watch_interval: params.watch_interval.unwrap_or(0.0),
        depth: params.depth,
        max_pages: params.max_pages,
        delay_ms: params.delay_ms,
        same_prefix: params.same_prefix.clone(),
        sitemap: params.sitemap,
        query: params.query.clone(),
        table: params.table.clone(),
        url_env: params.url_env.clone(),
        db_url: params.db_url.clone(),
        exclude: params.exclude.clone().unwrap_or_default(),
        connector,
        params: params_map,
    };
    let record = resources::ingest(&vfs, source, &opts)
        .await
        .map_err(|e| e.to_string())?;
    store.upsert(record.clone()).map_err(|e| e.to_string())?;
    Ok(record)
}

async fn workspace_ingest(
    vfs: &VirtualFs,
    store: &ResourceStore,
    config: &Config,
    params: &WorkspaceParams,
) -> String {
    let _ = (vfs, store);
    match ingest_from_params(config, params).await {
        Ok(record) => {
            let _ = crate::server::sync_vfs_index(config).await;
            status(
                "✅",
                "Ingested",
                &format!("{} ({})", record.uri, record.kind),
            )
        }
        Err(e) => status("❌", "Error", &e),
    }
}

fn resources_list(store: &ResourceStore) -> String {
    match store.list() {
        Ok(records) if records.is_empty() => status("ℹ️", "No resources", "no resources ingested"),
        Ok(records) => records
            .iter()
            .map(|r| format!("{} [{}] {}", r.uri, r.kind, r.description))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn watches_list(store: &ResourceStore) -> String {
    match store.list_watches() {
        Ok(records) if records.is_empty() => status("ℹ️", "No watches", "no watched resources"),
        Ok(records) => records
            .iter()
            .map(|r| format!("{} (every {}m)", r.uri, r.watch_interval))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn cancel_watch(store: &ResourceStore, params: &WorkspaceParams) -> String {
    let uri = match require(params.uri.as_deref(), "uri") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match store.cancel_watch(uri) {
        Ok(true) => status("✅", "Cancelled", &format!("watch removed for {uri}")),
        Ok(false) => status("ℹ️", "Not found", &format!("no active watch for {uri}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

async fn refresh_due(vfs: &VirtualFs, store: &ResourceStore, config: &Config) -> String {
    let now = chrono::Utc::now().timestamp();
    match resources::refresh_due(vfs, store, now).await {
        Ok(refreshed) if refreshed.is_empty() => {
            status("ℹ️", "Nothing due", "no resources need refresh")
        }
        Ok(refreshed) => {
            let _ = crate::server::sync_vfs_index(config).await;
            let lines: Vec<String> = refreshed.iter().map(|r| r.uri.clone()).collect();
            status("✅", "Refreshed", &lines.join("\n"))
        }
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn skill_store(vfs: &VirtualFs) -> SkillStore {
    let root = if let Ok(dir) = std::env::var("OPENKB_SKILLS_DIR") {
        std::path::PathBuf::from(dir)
    } else if let Ok(home) = std::env::var("HOME") {
        std::path::PathBuf::from(home)
            .join(".agents")
            .join("skills")
    } else {
        vfs.root().join("skills")
    };
    SkillStore::new(root)
}

fn skills_list(vfs: &VirtualFs) -> String {
    let skills = skill_store(vfs);
    match skills.list() {
        Ok(list) if list.is_empty() => status("ℹ️", "No skills", "no skills installed"),
        Ok(list) => list
            .iter()
            .map(|s| format!("{}: {}", s.name, s.description))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn skills_load(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let name = match require(params.name.as_deref().or(params.query.as_deref()), "name") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    let skills = skill_store(vfs);
    match skills.load(name) {
        Ok(skill) => format!(
            "# {}\n\n{}\n\n{}",
            skill.name, skill.description, skill.content
        ),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn skills_search(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let query = params.query.as_deref().unwrap_or("");
    let limit = params.limit.unwrap_or(10);
    let skills = skill_store(vfs);
    match skills.search(query, limit) {
        Ok(list) if list.is_empty() => status("ℹ️", "No matches", "no skills matched"),
        Ok(list) => list
            .iter()
            .map(|s| format!("{}: {}", s.name, s.description))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn peer_store(vfs: &VirtualFs) -> PeerStore {
    PeerStore::new(vfs.root().join(".meta").join("peers.json"))
}

fn peers_list(vfs: &VirtualFs) -> String {
    match peer_store(vfs).list() {
        Ok(list) if list.is_empty() => status("ℹ️", "No peers", "no peers registered"),
        Ok(list) => list
            .iter()
            .map(|p| format!("{} [{}] {}", p.peer_id, p.namespace, p.description))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn peers_get(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let peer_id = match require(
        params.peer_id.as_deref().or(params.name.as_deref()),
        "peer_id",
    ) {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match peer_store(vfs).get(peer_id) {
        Ok(Some(p)) => format!("{} [{}] {}", p.peer_id, p.namespace, p.description),
        Ok(None) => status("❌", "Error", &format!("peer not found: {peer_id}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn peers_set(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let peer_id = match require(
        params.peer_id.as_deref().or(params.name.as_deref()),
        "peer_id",
    ) {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    let record = PeerRecord {
        peer_id: peer_id.to_string(),
        namespace: params.namespace.clone().unwrap_or_default(),
        description: params.description.clone().unwrap_or_default(),
    };
    match peer_store(vfs).set(record) {
        Ok(()) => status("✅", "Saved", &format!("peer saved: {peer_id}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn peers_delete(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let peer_id = match require(
        params.peer_id.as_deref().or(params.name.as_deref()),
        "peer_id",
    ) {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match peer_store(vfs).delete(peer_id) {
        Ok(true) => status("✅", "Deleted", &format!("peer deleted: {peer_id}")),
        Ok(false) => status("❌", "Error", &format!("peer not found: {peer_id}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn peers_classify(params: &WorkspaceParams) -> String {
    let uri = match require(params.uri.as_deref(), "uri") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match peers::classify_uri(uri) {
        Ok(ns) => format!(
            "uri: {}\nscope: {}\nowner: {}\npeer: {}\ncontent_type: {}",
            ns.uri,
            ns.scope,
            ns.owner_user_id.as_deref().unwrap_or("-"),
            ns.peer_id.as_deref().unwrap_or("-"),
            ns.content_type
        ),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn context_tree(vfs: &VirtualFs) -> ContextTree {
    ContextTree::new(vfs.root().join(".meta").join("context.json"))
}

fn context_add(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let path = match require(params.path.as_deref().or(params.uri.as_deref()), "path") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    let description = match require(params.description.as_deref(), "description") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match context_tree(vfs).add(path, description) {
        Ok(()) => status("✅", "Saved", &format!("context saved for {path}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn context_list(vfs: &VirtualFs) -> String {
    match context_tree(vfs).list() {
        Ok(entries) if entries.is_empty() => status("ℹ️", "No context", "no context entries"),
        Ok(entries) => entries
            .iter()
            .map(|e| format!("{}: {}", e.path, e.description))
            .collect::<Vec<_>>()
            .join("\n"),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

fn context_remove(vfs: &VirtualFs, params: &WorkspaceParams) -> String {
    let path = match require(params.path.as_deref().or(params.uri.as_deref()), "path") {
        Ok(v) => v,
        Err(e) => return status("❌", "Error", &e),
    };
    match context_tree(vfs).remove(path) {
        Ok(true) => status("✅", "Removed", &format!("context removed for {path}")),
        Ok(false) => status("ℹ️", "Not found", &format!("no context for {path}")),
        Err(e) => status("❌", "Error", &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::config::Config;
    use crate::memory_blocks::MemoryBlockStore;
    use crate::server::state::AppState;
    use crate::server::{McpServer, WorkspaceParams};

    fn server_with_root(root: &std::path::Path) -> McpServer {
        let config = Config {
            search_root: root.to_path_buf(),
            db_path: root.join("index.sqlite"),
            cache_dir: root.to_path_buf(),
            vfs_root: root.join("vfs"),
            embedding_model: "test-model".to_string(),
            embedding_base_url: "http://localhost:11434/v1".to_string(),
            rerank_base_url: "http://localhost:11434/v1".to_string(),
            rerank_model: "test-rerank".to_string(),
            query_expansion_base_url: "http://localhost:11434/v1".to_string(),
            query_expansion_model: "test-expand".to_string(),
            query_expansion_enabled: false,
            use_reranker: false,
            memory_max_entries: 2000,
            memory_max_bytes: 10_485_760,
            memory_purge_grace_days: 30,
            maintenance_interval_minutes: 30,
            embedding_query_prefix: String::new(),
        };
        let store = MemoryBlockStore::in_memory().expect("in-memory store");
        McpServer::new(Arc::new(AppState::new(config, store)))
    }

    fn params(action: &str) -> WorkspaceParams {
        WorkspaceParams {
            action: action.to_string(),
            uri: None,
            path: None,
            content: None,
            pattern: None,
            query: None,
            source: None,
            to: None,
            description: None,
            tags: None,
            site: None,
            watch_interval: None,
            max_depth: None,
            limit: None,
            name: None,
            peer_id: None,
            namespace: None,
            depth: None,
            max_pages: None,
            delay_ms: None,
            same_prefix: None,
            sitemap: None,
            table: None,
            url_env: None,
            db_url: None,
            exclude: None,
            connector: None,
            params: None,
        }
    }

    #[tokio::test]
    async fn workspace_vfs_write_read_roundtrip() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());

        let mut write = params("write");
        write.uri = Some("notes/a.md".to_string());
        write.content = Some("# Hello\nbody".to_string());
        let out = server.handle_workspace(write).await;
        assert!(out.contains("✅"), "got: {out}");

        let mut read = params("read");
        read.uri = Some("notes/a.md".to_string());
        let out = server.handle_workspace(read).await;
        assert_eq!(out, "# Hello\nbody");

        let mut list = params("list");
        list.uri = Some("notes".to_string());
        let out = server.handle_workspace(list).await;
        assert!(out.contains("f notes/a.md"), "got: {out}");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn workspace_skills_list_and_load() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());
        let skill_dir = dir.path().join("vfs/skills/demo");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: demo\ndescription: demo skill\n---\n\n# Demo\nbody",
        )
        .unwrap();
        let skills_root = dir.path().join("vfs/skills");
        std::env::set_var("OPENKB_SKILLS_DIR", &skills_root);

        let out = server.handle_workspace(params("skills")).await;
        assert!(out.contains("demo: demo skill"), "got: {out}");

        let mut load = params("skill");
        load.name = Some("demo".to_string());
        let out = server.handle_workspace(load).await;
        assert!(out.contains("# Demo"), "got: {out}");
        std::env::remove_var("OPENKB_SKILLS_DIR");
    }

    #[tokio::test]
    async fn workspace_peers_set_get_list() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());

        let mut set = params("peer_set");
        set.peer_id = Some("peer-1".to_string());
        set.namespace = Some("resources".to_string());
        set.description = Some("worker".to_string());
        let out = server.handle_workspace(set).await;
        assert!(out.contains("✅"), "got: {out}");

        let mut get = params("peer_get");
        get.peer_id = Some("peer-1".to_string());
        let out = server.handle_workspace(get).await;
        assert!(out.contains("peer-1 [resources] worker"), "got: {out}");

        let out = server.handle_workspace(params("peers")).await;
        assert!(out.contains("peer-1"), "got: {out}");
    }

    #[tokio::test]
    async fn workspace_resources_ingest_local_and_list() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());
        let src = dir.path().join("source.txt");
        std::fs::write(&src, "hello resource").unwrap();

        let mut ingest = params("ingest");
        ingest.source = Some(src.to_string_lossy().into_owned());
        ingest.description = Some("local file".to_string());
        let out = server.handle_workspace(ingest).await;
        assert!(out.contains("✅"), "got: {out}");

        let out = server.handle_workspace(params("resources")).await;
        assert!(out.contains("local file"), "got: {out}");
    }

    #[tokio::test]
    async fn workspace_ingest_external_plugin_with_params() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());
        let script = dir.path().join("plugin.sh");
        std::fs::write(
            &script,
            r#"#!/bin/sh
input=$(cat)
case "$input" in *'"bucket":"b1"'*) ;; *) echo "missing bucket" >&2; exit 9;; esac
printf '%s\n' '{"type":"file","path":"hello.md","content":"hello plugin"}'
"#,
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let mut ingest = params("ingest");
        ingest.connector = Some(script.to_string_lossy().into_owned());
        ingest.params = Some(serde_json::json!({"bucket": "b1"}));
        ingest.to = Some("resources/plug".to_string());
        ingest.description = Some("plugin resource".to_string());
        let out = server.handle_workspace(ingest).await;
        assert!(out.contains("✅"), "got: {out}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("vfs/resources/plug/hello.md")).unwrap(),
            "hello plugin"
        );
    }

    #[tokio::test]
    async fn workspace_context_add_list_remove() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());

        let mut add = params("context_add");
        add.path = Some("/docs".to_string());
        add.description = Some("project docs".to_string());
        let out = server.handle_workspace(add).await;
        assert!(out.contains("✅"), "got: {out}");

        let out = server.handle_workspace(params("context_list")).await;
        assert!(out.contains("/docs: project docs"), "got: {out}");

        let mut remove = params("context_remove");
        remove.path = Some("/docs".to_string());
        let out = server.handle_workspace(remove).await;
        assert!(out.contains("✅"), "got: {out}");
    }

    #[tokio::test]
    async fn workspace_invalid_action() {
        let dir = tempfile::TempDir::new().unwrap();
        let server = server_with_root(dir.path());
        let out = server.handle_workspace(params("bogus")).await;
        assert!(out.contains("invalid action"), "got: {out}");
    }
}
