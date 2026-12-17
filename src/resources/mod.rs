//! Resource ingestion into the virtual filesystem.
//!
//! Supports local files/directories, HTTP(S) URLs, bounded same-host site
//! crawls, and shallow git clones. Records (including watch intervals) are
//! persisted in `{vfs_root}/.meta/resources.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::vfs::{VfsError, VirtualFs};

#[derive(Error, Debug)]
pub enum ResourceError {
    #[error("unsupported source: {0}")]
    UnsupportedSource(String),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("git error: {0}")]
    Git(String),
    #[error("VFS error: {0}")]
    Vfs(#[from] VfsError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid target: {0}")]
    InvalidTarget(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResourceRecord {
    pub uri: String,
    pub source: String,
    pub kind: String,
    pub description: String,
    pub tags: Vec<String>,
    pub watch_interval: f64,
    pub last_refreshed: i64,
}

#[derive(Debug, Clone, Default)]
pub struct IngestOptions {
    pub to: Option<String>,
    pub description: String,
    pub tags: Vec<String>,
    pub site: bool,
    pub watch_interval: f64,
}

pub struct ResourceStore {
    path: PathBuf,
}

impl ResourceStore {
    pub fn new(vfs_root: &Path) -> Self {
        Self {
            path: vfs_root.join(".meta").join("resources.json"),
        }
    }

    pub fn load(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let data = std::fs::read_to_string(&self.path)?;
        if data.trim().is_empty() {
            return Ok(Vec::new());
        }
        Ok(serde_json::from_str(&data)?)
    }

    fn save(&self, records: &[ResourceRecord]) -> Result<(), ResourceError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(records)?)?;
        Ok(())
    }

    pub fn upsert(&self, record: ResourceRecord) -> Result<(), ResourceError> {
        let mut records = self.load()?;
        records.retain(|r| r.uri != record.uri);
        records.push(record);
        records.sort_by(|a, b| a.uri.cmp(&b.uri));
        self.save(&records)
    }

    pub fn list(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        let mut records = self.load()?;
        records.sort_by(|a, b| a.uri.cmp(&b.uri));
        Ok(records)
    }

    pub fn list_watches(&self) -> Result<Vec<ResourceRecord>, ResourceError> {
        Ok(self
            .load()?
            .into_iter()
            .filter(|r| r.watch_interval > 0.0)
            .collect())
    }

    pub fn cancel_watch(&self, uri: &str) -> Result<bool, ResourceError> {
        let wanted = VirtualFs::normalize_uri(uri).unwrap_or_else(|_| uri.to_string());
        let mut records = self.load()?;
        let mut found = false;
        for record in &mut records {
            let current = VirtualFs::normalize_uri(&record.uri).unwrap_or_default();
            if record.uri == uri || current == wanted {
                if record.watch_interval > 0.0 {
                    record.watch_interval = 0.0;
                    found = true;
                }
            }
        }
        if found {
            self.save(&records)?;
        }
        Ok(found)
    }
}

fn ensure_resources_prefix(rel: String) -> String {
    if rel == "resources" || rel.starts_with("resources/") {
        rel
    } else if rel.is_empty() {
        "resources".to_string()
    } else {
        format!("resources/{rel}")
    }
}

fn copy_dir_into(vfs: &VirtualFs, src: &Path, target_rel: &str) -> Result<(), ResourceError> {
    std::fs::create_dir_all(vfs.resolve(target_rel)?)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let child_target = format!("{target_rel}/{name}");
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            copy_dir_into(vfs, &path, &child_target)?;
        } else if file_type.is_file() {
            let bytes = std::fs::read(&path)?;
            vfs.write_bytes(&child_target, &bytes)?;
        }
    }
    Ok(())
}

fn is_git_source(source: &str) -> bool {
    source.starts_with("git@")
        || source.starts_with("ssh://")
        || source.starts_with("git://")
        || source.ends_with(".git")
}

fn derive_repo_name(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next().unwrap_or("repo");
    let name = last.strip_suffix(".git").unwrap_or(last);
    if name.is_empty() {
        "repo".to_string()
    } else {
        name.to_string()
    }
}

pub async fn ingest(
    vfs: &VirtualFs,
    source: &str,
    opts: &IngestOptions,
) -> Result<ResourceRecord, ResourceError> {
    let trimmed = source.trim();
    let mut record = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        ingest_url(vfs, trimmed, opts.site, opts.to.as_deref(), &opts.description).await?
    } else if is_git_source(trimmed) {
        ingest_git(vfs, trimmed, opts.to.as_deref(), &opts.description)?
    } else if trimmed.contains("://") {
        return Err(ResourceError::UnsupportedSource(trimmed.to_string()));
    } else {
        ingest_local(vfs, Path::new(trimmed), opts.to.as_deref(), &opts.description)?
    };
    record.tags = opts.tags.clone();
    record.watch_interval = opts.watch_interval;
    Ok(record)
}

pub fn ingest_local(
    vfs: &VirtualFs,
    path: &Path,
    to: Option<&str>,
    description: &str,
) -> Result<ResourceRecord, ResourceError> {
    let src = std::fs::canonicalize(path)
        .map_err(|_| ResourceError::InvalidTarget(format!("path not found: {}", path.display())))?;
    let now = chrono::Utc::now().timestamp();
    if src.is_file() {
        let file_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| ResourceError::InvalidTarget("invalid file name".into()))?;
        let target_rel = match to {
            Some(t) if !t.trim().is_empty() => {
                let base = VirtualFs::normalize_uri(t)?;
                if t.ends_with('/') {
                    if base.is_empty() {
                        file_name.to_string()
                    } else {
                        format!("{base}/{file_name}")
                    }
                } else {
                    base
                }
            }
            _ => format!("resources/{file_name}"),
        };
        let target_rel = ensure_resources_prefix(target_rel);
        let bytes = std::fs::read(&src)?;
        vfs.write_bytes(&target_rel, &bytes)?;
        Ok(ResourceRecord {
            uri: format!("viking://{target_rel}"),
            source: src.to_string_lossy().into_owned(),
            kind: "file".into(),
            description: description.to_string(),
            tags: Vec::new(),
            watch_interval: 0.0,
            last_refreshed: now,
        })
    } else if src.is_dir() {
        let dir_name = src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("dir");
        let target_rel = match to {
            Some(t) if !t.trim().is_empty() => VirtualFs::normalize_uri(t)?,
            _ => format!("resources/{dir_name}"),
        };
        let target_rel = ensure_resources_prefix(target_rel);
        copy_dir_into(vfs, &src, &target_rel)?;
        Ok(ResourceRecord {
            uri: format!("viking://{target_rel}"),
            source: src.to_string_lossy().into_owned(),
            kind: "dir".into(),
            description: description.to_string(),
            tags: Vec::new(),
            watch_interval: 0.0,
            last_refreshed: now,
        })
    } else {
        Err(ResourceError::InvalidTarget(format!(
            "unsupported path: {}",
            path.display()
        )))
    }
}

pub fn ingest_git(
    vfs: &VirtualFs,
    url: &str,
    to: Option<&str>,
    description: &str,
) -> Result<ResourceRecord, ResourceError> {
    let tmp = std::env::temp_dir().join(format!("openkb-git-{}", ulid::Ulid::new()));
    let output = std::process::Command::new("git")
        .args(["clone", "--depth", "1", url])
        .arg(&tmp)
        .output()
        .map_err(|e| ResourceError::Git(format!("failed to run git: {e}")))?;
    if !output.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(ResourceError::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    let target_rel = match to {
        Some(t) if !t.trim().is_empty() => VirtualFs::normalize_uri(t)?,
        _ => format!("resources/{}", derive_repo_name(url)),
    };
    let target_rel = ensure_resources_prefix(target_rel);
    let copy_result = copy_dir_into(vfs, &tmp, &target_rel);
    let _ = std::fs::remove_dir_all(&tmp);
    copy_result?;
    Ok(ResourceRecord {
        uri: format!("viking://{target_rel}"),
        source: url.to_string(),
        kind: "git".into(),
        description: description.to_string(),
        tags: Vec::new(),
        watch_interval: 0.0,
        last_refreshed: chrono::Utc::now().timestamp(),
    })
}

fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn sanitize_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    if cleaned.is_empty() {
        "site".to_string()
    } else {
        cleaned
    }
}

fn sanitize_path(path: &str) -> String {
    path.split('/')
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(|s| sanitize_component(s))
        .collect::<Vec<_>>()
        .join("/")
}

fn page_rel_path(dir_rel: &str, url: &str, is_root: bool) -> String {
    if is_root {
        return format!("{dir_rel}/index.html");
    }
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    let path = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    let path = path.trim_matches('/');
    if path.is_empty() {
        return format!("{dir_rel}/index.html");
    }
    let mut safe = sanitize_path(path);
    if !safe.contains('.') {
        safe.push_str(".html");
    }
    format!("{dir_rel}/{safe}")
}

fn default_page_name(url: &str) -> String {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    let path = rest.split_once('/').map(|(_, p)| p).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("").trim_matches('/');
    if path.is_empty() {
        return "index.html".to_string();
    }
    let mut safe = sanitize_path(path);
    if !safe.contains('.') {
        safe.push_str(".html");
    }
    safe
}

fn resolve_link(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty()
        || href.starts_with('#')
        || href.starts_with("mailto:")
        || href.starts_with("javascript:")
        || href.starts_with("tel:")
    {
        return None;
    }
    let href = href.split('#').next().unwrap_or(href);
    if href.starts_with("http://") || href.starts_with("https://") {
        return Some(href.to_string());
    }
    let (scheme, rest) = base.split_once("://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if href.starts_with("//") {
        return Some(format!("{scheme}:{href}"));
    }
    if href.starts_with('/') {
        return Some(format!("{scheme}://{host}{href}"));
    }
    let base_path = format!("/{path}");
    let dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    Some(format!("{scheme}://{host}{dir}{href}"))
}

fn extract_links(base: &str, html: &str) -> Vec<String> {
    let re = regex::Regex::new(r#"(?i)href\s*=\s*["']([^"']+)["']"#).unwrap();
    re.captures_iter(html)
        .filter_map(|cap| cap.get(1))
        .filter_map(|m| resolve_link(base, m.as_str()))
        .collect()
}

fn normalize_url(url: &str) -> String {
    url.split('#').next().unwrap_or(url).to_string()
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String, ResourceError> {
    let resp = client
        .get(url)
        .header("User-Agent", "openkb/0.1")
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.text().await?)
}

pub async fn ingest_url(
    vfs: &VirtualFs,
    url: &str,
    site: bool,
    to: Option<&str>,
    description: &str,
) -> Result<ResourceRecord, ResourceError> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(ResourceError::UnsupportedSource(url.to_string()));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let host = host_of(url).ok_or_else(|| ResourceError::UnsupportedSource(url.to_string()))?;
    let host_slug = sanitize_component(&host);
    let now = chrono::Utc::now().timestamp();

    if site {
        let dir_rel = match to {
            Some(t) if !t.trim().is_empty() => {
                ensure_resources_prefix(VirtualFs::normalize_uri(t)?)
            }
            _ => format!("resources/{host_slug}"),
        };
        let root_body = fetch_text(&client, url).await?;
        let root_rel = page_rel_path(&dir_rel, url, true);
        vfs.write(&root_rel, &root_body)?;
        let mut visited = std::collections::HashSet::new();
        visited.insert(normalize_url(url));
        let links = extract_links(url, &root_body);
        for link in links {
            if host_of(&link).as_deref() != Some(host.as_str()) {
                continue;
            }
            if visited.len() >= 25 {
                break;
            }
            if !visited.insert(normalize_url(&link)) {
                continue;
            }
            if let Ok(body) = fetch_text(&client, &link).await {
                let rel = page_rel_path(&dir_rel, &link, false);
                vfs.write(&rel, &body)?;
            }
        }
        Ok(ResourceRecord {
            uri: format!("viking://{dir_rel}"),
            source: url.to_string(),
            kind: "site".into(),
            description: description.to_string(),
            tags: Vec::new(),
            watch_interval: 0.0,
            last_refreshed: now,
        })
    } else {
        let body = fetch_text(&client, url).await?;
        let target_rel = match to {
            Some(t) if !t.trim().is_empty() => {
                let base = VirtualFs::normalize_uri(t)?;
                if t.ends_with('/') || base.is_empty() {
                    format!("{base}/{}", default_page_name(url))
                } else {
                    base
                }
            }
            _ => format!("resources/{host_slug}/{}", default_page_name(url)),
        };
        let target_rel = ensure_resources_prefix(target_rel);
        vfs.write(&target_rel, &body)?;
        Ok(ResourceRecord {
            uri: format!("viking://{target_rel}"),
            source: url.to_string(),
            kind: "url".into(),
            description: description.to_string(),
            tags: Vec::new(),
            watch_interval: 0.0,
            last_refreshed: now,
        })
    }
}

pub async fn refresh_due(
    vfs: &VirtualFs,
    store: &ResourceStore,
    now: i64,
) -> Result<Vec<ResourceRecord>, ResourceError> {
    let mut refreshed = Vec::new();
    for record in store.list()? {
        if record.watch_interval <= 0.0 {
            continue;
        }
        let interval_secs = (record.watch_interval * 60.0) as i64;
        if record.last_refreshed + interval_secs > now {
            continue;
        }
        let mut updated = match record.kind.as_str() {
            "file" | "dir" => ingest_local(
                vfs,
                Path::new(&record.source),
                Some(&record.uri),
                &record.description,
            )?,
            "git" => ingest_git(vfs, &record.source, Some(&record.uri), &record.description)?,
            "url" | "site" => {
                ingest_url(
                    vfs,
                    &record.source,
                    record.kind == "site",
                    Some(&record.uri),
                    &record.description,
                )
                .await?
            }
            _ => continue,
        };
        updated.tags = record.tags.clone();
        updated.watch_interval = record.watch_interval;
        updated.last_refreshed = now;
        store.upsert(updated.clone())?;
        refreshed.push(updated);
    }
    Ok(refreshed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn vfs() -> (TempDir, VirtualFs) {
        let dir = TempDir::new().unwrap();
        let vfs = VirtualFs::new(dir.path().join("vfs"));
        (dir, vfs)
    }

    async fn serve(routes: Vec<(&'static str, &'static str)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    let body = routes
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map(|(_, b)| *b)
                        .unwrap_or("<html>not found</html>");
                    let status = if routes.iter().any(|(p, _)| *p == path) {
                        "200 OK"
                    } else {
                        "404 Not Found"
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        format!("http://{}", addr)
    }

    #[test]
    fn local_file_ingest_copies_and_records_uri() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("notes.md");
        fs::write(&src, "resource content").unwrap();
        let (_d, vfs) = vfs();

        let rec = ingest_local(&vfs, &src, None, "my notes").unwrap();
        assert_eq!(rec.uri, "viking://resources/notes.md");
        assert_eq!(rec.kind, "file");
        assert_eq!(rec.description, "my notes");
        assert_eq!(vfs.read(&rec.uri).unwrap(), "resource content");
    }

    #[test]
    fn local_dir_ingest_copies_tree() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("docs");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.md"), "a").unwrap();
        fs::write(src.join("sub/b.md"), "b").unwrap();
        let (_d, vfs) = vfs();

        let rec = ingest_local(&vfs, &src, None, "").unwrap();
        assert_eq!(rec.uri, "viking://resources/docs");
        assert_eq!(rec.kind, "dir");
        assert_eq!(vfs.read("viking://resources/docs/a.md").unwrap(), "a");
        assert_eq!(vfs.read("viking://resources/docs/sub/b.md").unwrap(), "b");
    }

    #[tokio::test]
    async fn url_ingest_fetches_and_stores() {
        let base = serve(vec![("/page", "<html><body>hello remote</body></html>")]).await;
        let (_d, vfs) = vfs();

        let rec = ingest_url(&vfs, &format!("{base}/page"), false, None, "test")
            .await
            .unwrap();
        assert_eq!(rec.kind, "url");
        assert!(rec.uri.starts_with("viking://resources/"));
        assert!(vfs.read(&rec.uri).unwrap().contains("hello remote"));
    }

    #[tokio::test]
    async fn site_ingest_follows_same_host_links_only() {
        let base = serve(vec![
            ("/", "<html><a href=\"/about\">About</a><a href=\"https://other.invalid/x\">Ext</a></html>"),
            ("/about", "<html>about page</html>"),
        ])
        .await;
        let (_d, vfs) = vfs();

        let rec = ingest_url(&vfs, &base, true, None, "").await.unwrap();
        assert_eq!(rec.kind, "site");
        let files = vfs.glob("resources/**").unwrap();
        assert_eq!(files.len(), 2, "files: {files:?}");
        assert!(files.iter().any(|f| f.ends_with("about.html")));
        let all: String = files
            .iter()
            .map(|f| vfs.read(f).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains("about page"));
    }

    #[test]
    fn git_ingest_clones_local_repo() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        fs::write(repo.join("README.md"), "# repo readme").unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(out.status.success(), "git failed: {:?}", out);
        };
        run(&["init", "-q"]);
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "init"]);

        let (_d, vfs) = vfs();
        let url = repo.to_string_lossy().to_string();
        let rec = ingest_git(&vfs, &url, None, "").unwrap();
        assert_eq!(rec.kind, "git");
        assert_eq!(
            vfs.read("viking://resources/repo/README.md").unwrap(),
            "# repo readme"
        );
        assert!(!vfs.glob("resources/repo/.git/**").unwrap().len() > 0);
    }

    #[test]
    fn resource_store_upsert_list_and_cancel_watch() {
        let (dir, vfs) = vfs();
        let store = ResourceStore::new(vfs.root());
        let rec = ResourceRecord {
            uri: "viking://resources/a.md".into(),
            source: dir.path().to_string_lossy().into_owned(),
            kind: "file".into(),
            description: String::new(),
            tags: vec![],
            watch_interval: 30.0,
            last_refreshed: 0,
        };
        store.upsert(rec.clone()).unwrap();
        store.upsert(rec.clone()).unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(store.list_watches().unwrap().len(), 1);
        assert!(store.cancel_watch(&rec.uri).unwrap());
        assert!(store.list_watches().unwrap().is_empty());
        assert_eq!(store.list().unwrap().len(), 1);
        assert!(!store.cancel_watch(&rec.uri).unwrap());
    }

    #[tokio::test]
    async fn refresh_due_reingests_only_due_watches() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("watch.md");
        fs::write(&src, "v1").unwrap();
        let (_d, vfs) = vfs();
        let store = ResourceStore::new(vfs.root());

        let mut rec = ingest_local(&vfs, &src, None, "").unwrap();
        rec.watch_interval = 10.0;
        rec.last_refreshed = 1_000;
        store.upsert(rec).unwrap();

        fs::write(&src, "v2").unwrap();
        let refreshed = refresh_due(&vfs, &store, 1_700).await.unwrap();
        assert_eq!(refreshed.len(), 1);
        assert_eq!(vfs.read("viking://resources/watch.md").unwrap(), "v2");

        let again = refresh_due(&vfs, &store, 1_700).await.unwrap();
        assert!(again.is_empty());
        assert_eq!(store.list().unwrap()[0].last_refreshed, 1_700);
    }

    #[tokio::test]
    async fn ingest_dispatches_by_source_and_rejects_unknown_scheme() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("x.md");
        fs::write(&src, "x").unwrap();
        let (_d, vfs) = vfs();

        let rec = ingest(
            &vfs,
            src.to_str().unwrap(),
            &IngestOptions {
                watch_interval: 5.0,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(rec.kind, "file");
        assert_eq!(rec.watch_interval, 5.0);

        let err = ingest(&vfs, "ftp://example.com/x", &IngestOptions::default())
            .await
            .unwrap_err();
        assert!(matches!(err, ResourceError::UnsupportedSource(_)));
    }
}
