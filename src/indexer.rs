/// File system indexer for document discovery and ID generation.
///
/// Ported from Python `indexer.py`. Walks a directory tree, filters by
/// extension, generates stable document IDs, and classifies content types.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;

use crate::types::{Document, EXCLUDED_DIRS, INDEXED_EXTENSIONS};

/// Code file extensions for content type classification.
const CODE_EXTENSIONS: &[&str] = &[
    ".py", ".ts", ".tsx", ".js", ".jsx", ".go", ".rs", ".java", ".c", ".cpp", ".h", ".sh", ".sql",
    ".tf", ".yaml", ".yml", ".toml", ".json",
];

/// Prose file extensions for content type classification.
const PROSE_EXTENSIONS: &[&str] = &[".md", ".txt", ".rst", ".html", ".css", ".xml"];

const DAY_SECONDS: i64 = 86400;

/// File system indexer that discovers and catalogs documents.
pub struct FileIndexer {
    root: PathBuf,
}

impl FileIndexer {
    /// Create a new indexer rooted at the given directory.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// Walk the directory tree and return all indexable documents.
    pub fn index(&self) -> Vec<Document> {
        let paths = self.walk_directory();
        let mut documents = Vec::new();
        for path in paths {
            if let Some(doc) = self.build_document(&path) {
                documents.push(doc);
            }
        }
        documents
    }

    /// Walk the directory tree and return all indexable file paths.
    fn walk_directory(&self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let excluded: HashSet<&str> = EXCLUDED_DIRS.iter().copied().collect();
        self.walk_recursive(&self.root, &excluded, &mut paths);
        paths
    }

    /// Recursive directory walker that respects exclusion rules.
    fn walk_recursive(&self, dir: &Path, excluded: &HashSet<&str>, paths: &mut Vec<PathBuf>) {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };

            if path.is_dir() {
                if excluded.contains(file_name.as_str()) || file_name.starts_with('.') {
                    continue;
                }
                self.walk_recursive(&path, excluded, paths);
            } else if self.should_index(&path) {
                paths.push(path);
            }
        }
    }

    /// Check if a file should be indexed based on its extension.
    fn should_index(&self, path: &Path) -> bool {
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => format!(".{e}"),
            None => {
                // Check for extensionless files like "Makefile", "Dockerfile"
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let lower = name.to_lowercase();
                if lower == "makefile" || lower == "dockerfile" {
                    return true;
                }
                return false;
            }
        };
        INDEXED_EXTENSIONS.contains(&ext.as_str())
    }

    /// Build a Document from a file path.
    fn build_document(&self, path: &Path) -> Option<Document> {
        let content = std::fs::read_to_string(path).ok()?;
        let modified_at = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let indexed_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let doc_id = make_doc_id(path, &self.root);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let content_type = classify_content_type(&ext);
        let (freshness_bucket, retention_signal) = freshness_bucket(modified_at, indexed_at);

        Some(Document {
            id: doc_id,
            content,
            path: path.to_string_lossy().into_owned(),
            modified_at,
            indexed_at,
            freshness_bucket,
            retention_signal,
            parent_id: None,
            content_type: content_type.to_string(),
        })
    }
}

/// Index text documents stored under `{vfs_root}/resources`.
pub fn index_vfs_resources(vfs_root: &Path) -> Vec<Document> {
    let resources = vfs_root.join("resources");
    if !resources.is_dir() {
        return Vec::new();
    }
    let idx = FileIndexer::new(resources);
    let paths = idx.walk_directory();
    let mut docs = Vec::new();
    for path in paths {
        if let Some(mut doc) = idx.build_document(&path) {
            doc.id = make_doc_id(&path, vfs_root);
            docs.push(doc);
        }
    }
    docs
}



/// Metadata for a VFS resource file without reading file contents.
#[derive(Clone, Debug)]
pub struct VfsDocMeta {
    pub id: String,
    pub path: String,
    pub modified_at: i64,
    pub content_type: String,
}

/// Walk VFS resource files using only directory metadata (no content reads).
pub fn scan_vfs_resource_metadata(vfs_root: &Path) -> Vec<VfsDocMeta> {
    let resources = vfs_root.join("resources");
    if !resources.is_dir() {
        return Vec::new();
    }
    let idx = FileIndexer::new(resources);
    let paths = idx.walk_directory();
    let mut out = Vec::new();
    for path in paths {
        let modified_at = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        out.push(VfsDocMeta {
            id: make_doc_id(&path, vfs_root),
            path: path.to_string_lossy().into_owned(),
            modified_at,
            content_type: classify_content_type(&ext).to_string(),
        });
    }
    out
}

/// Read and build a full Document for a metadata entry.
pub fn load_vfs_resource_document(meta: &VfsDocMeta) -> Option<Document> {
    let path = Path::new(&meta.path);
    let content = std::fs::read_to_string(path).ok()?;
    let indexed_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (freshness_bucket, retention_signal) = freshness_bucket(meta.modified_at, indexed_at);
    Some(Document {
        id: meta.id.clone(),
        content,
        path: meta.path.clone(),
        modified_at: meta.modified_at,
        indexed_at,
        freshness_bucket,
        retention_signal,
        parent_id: None,
        content_type: meta.content_type.clone(),
    })
}

/// Generate a stable document ID from a file path relative to root.
///
/// Uses base64 URL-safe encoding of the relative path, with trailing
/// '=' padding stripped.
pub fn make_doc_id(path: &Path, root: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rel.as_bytes())
}

/// Classify content type based on file extension.
///
/// Returns "code", "prose", or "" (empty string for unclassified).
pub fn classify_content_type(ext: &str) -> &str {
    if CODE_EXTENSIONS.contains(&ext) {
        "code"
    } else if PROSE_EXTENSIONS.contains(&ext) {
        "prose"
    } else {
        ""
    }
}

/// Compute freshness bucket and retention signal from document age.
///
/// Returns (freshness_bucket, retention_signal) strings.
pub fn freshness_bucket(modified_at: i64, indexed_at: i64) -> (String, String) {
    if modified_at <= 0 {
        return ("recent".to_string(), "review".to_string());
    }
    let age_seconds = (indexed_at - modified_at).max(0);
    let age_days = age_seconds as f64 / DAY_SECONDS as f64;

    if age_days <= 1.0 {
        ("fresh".to_string(), "active".to_string())
    } else if age_days <= 7.0 {
        ("recent".to_string(), "active".to_string())
    } else if age_days <= 30.0 {
        ("aging".to_string(), "review".to_string())
    } else {
        ("stale".to_string(), "archive-candidate".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn make_doc_id_generates_base64_urlsafe() {
        let root = Path::new("/project");
        let path = Path::new("/project/src/main.rs");
        let id = make_doc_id(path, root);
        // "src/main.rs" → base64 URL-safe no padding
        let expected = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"src/main.rs");
        assert_eq!(id, expected);
    }

    #[test]
    fn make_doc_id_strips_padding() {
        let root = Path::new("/project");
        let path = Path::new("/project/a.rs");
        let id = make_doc_id(path, root);
        assert!(!id.contains('='));
    }

    #[test]
    fn classify_code_extensions() {
        assert_eq!(classify_content_type(".py"), "code");
        assert_eq!(classify_content_type(".rs"), "code");
        assert_eq!(classify_content_type(".ts"), "code");
        assert_eq!(classify_content_type(".go"), "code");
        assert_eq!(classify_content_type(".json"), "code");
    }

    #[test]
    fn classify_prose_extensions() {
        assert_eq!(classify_content_type(".md"), "prose");
        assert_eq!(classify_content_type(".txt"), "prose");
        assert_eq!(classify_content_type(".html"), "prose");
    }

    #[test]
    fn classify_unknown_extension() {
        assert_eq!(classify_content_type(".exe"), "");
        assert_eq!(classify_content_type(".zip"), "");
    }

    #[test]
    fn freshness_fresh_within_one_day() {
        let now = 1000000;
        let modified = now - 3600; // 1 hour ago
        let (bucket, signal) = freshness_bucket(modified, now);
        assert_eq!(bucket, "fresh");
        assert_eq!(signal, "active");
    }

    #[test]
    fn freshness_recent_within_one_week() {
        let now = 1000000;
        let modified = now - 3 * DAY_SECONDS; // 3 days ago
        let (bucket, signal) = freshness_bucket(modified, now);
        assert_eq!(bucket, "recent");
        assert_eq!(signal, "active");
    }

    #[test]
    fn freshness_aging_within_one_month() {
        let now = 10_000_000;
        let modified = now - 15 * DAY_SECONDS; // 15 days ago
        let (bucket, signal) = freshness_bucket(modified, now);
        assert_eq!(bucket, "aging");
        assert_eq!(signal, "review");
    }

    #[test]
    fn freshness_stale_over_one_month() {
        let now = 10_000_000;
        let modified = now - 60 * DAY_SECONDS; // 60 days ago
        let (bucket, signal) = freshness_bucket(modified, now);
        assert_eq!(bucket, "stale");
        assert_eq!(signal, "archive-candidate");
    }

    #[test]
    fn freshness_zero_modified_returns_review() {
        let (bucket, signal) = freshness_bucket(0, 1000000);
        assert_eq!(bucket, "recent");
        assert_eq!(signal, "review");
    }

    #[test]
    fn indexer_filters_by_extension() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("test.rs"), "fn main() {}").unwrap();
        fs::write(dir.path().join("test.exe"), "binary").unwrap();
        fs::write(dir.path().join("test.md"), "# Hello").unwrap();

        let indexer = FileIndexer::new(dir.path().to_path_buf());
        let docs = indexer.index();

        let paths: Vec<String> = docs.iter().map(|d| d.path.clone()).collect();
        assert!(paths.iter().any(|p| p.ends_with("test.rs")));
        assert!(paths.iter().any(|p| p.ends_with("test.md")));
        assert!(!paths.iter().any(|p| p.ends_with("test.exe")));
    }

    #[test]
    fn indexer_excludes_directories() {
        let dir = TempDir::new().unwrap();
        let node_modules = dir.path().join("node_modules");
        fs::create_dir(&node_modules).unwrap();
        fs::write(node_modules.join("test.js"), "var x = 1;").unwrap();
        fs::write(dir.path().join("app.js"), "var y = 2;").unwrap();

        let indexer = FileIndexer::new(dir.path().to_path_buf());
        let docs = indexer.index();

        assert_eq!(docs.len(), 1);
        assert!(docs[0].path.ends_with("app.js"));
    }

    #[test]
    fn indexer_excludes_dot_directories() {
        let dir = TempDir::new().unwrap();
        let hidden = dir.path().join(".hidden");
        fs::create_dir(&hidden).unwrap();
        fs::write(hidden.join("secret.md"), "# Secret").unwrap();
        fs::write(dir.path().join("visible.md"), "# Visible").unwrap();

        let indexer = FileIndexer::new(dir.path().to_path_buf());
        let docs = indexer.index();

        assert_eq!(docs.len(), 1);
        assert!(docs[0].path.ends_with("visible.md"));
    }

    #[test]
    fn indexer_sets_content_type() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("code.py"), "print('hi')").unwrap();
        fs::write(dir.path().join("doc.md"), "# Doc").unwrap();

        let indexer = FileIndexer::new(dir.path().to_path_buf());
        let docs = indexer.index();

        let py_doc = docs.iter().find(|d| d.path.ends_with("code.py")).unwrap();
        assert_eq!(py_doc.content_type, "code");

        let md_doc = docs.iter().find(|d| d.path.ends_with("doc.md")).unwrap();
        assert_eq!(md_doc.content_type, "prose");
    }

    #[test]
    fn indexer_generates_unique_ids() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("a.rs"), "fn a() {}").unwrap();
        fs::write(dir.path().join("b.rs"), "fn b() {}").unwrap();

        let indexer = FileIndexer::new(dir.path().to_path_buf());
        let docs = indexer.index();

        let ids: Vec<&str> = docs.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }
}
