/// Project type detection and structure scanning.
///
/// Ported from Python `onboarding.py`. Detects project type from marker
/// files and scans directory structure for key directories and config files.
use std::path::Path;

/// Detected project metadata.
#[derive(Debug, Clone)]
pub struct ProjectInfo {
    /// Detected project type (e.g., "python", "nodejs", "rust", "unknown").
    pub project_type: String,
    /// Project name derived from the root directory.
    pub name: String,
    /// Key directories found in the project root.
    pub key_dirs: Vec<String>,
    /// Config files found in the project root.
    pub config_files: Vec<String>,
}

/// Marker files checked in priority order for project type detection.
const PROJECT_INDICATORS: &[(&str, &str)] = &[
    ("pyproject.toml", "python"),
    ("setup.py", "python"),
    ("package.json", "nodejs"),
    ("go.mod", "go"),
    ("Cargo.toml", "rust"),
    ("pom.xml", "java"),
    ("build.gradle", "java"),
];

/// Well-known project directories to scan for.
const KEY_DIRS: &[&str] = &[
    "src", "lib", "pkg", "cmd", "internal", "tests", "test", "spec", "docs", "doc", "scripts",
    "bin", "tools",
];

/// Config files to detect.
const CONFIG_FILES: &[&str] = &[
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "package.json",
    "tsconfig.json",
    "go.mod",
    "Cargo.toml",
    "pom.xml",
    "build.gradle",
    "Makefile",
    "CMakeLists.txt",
    ".eslintrc",
    ".eslintrc.json",
    ".eslintrc.js",
    ".prettierrc",
    ".prettierrc.json",
    "ruff.toml",
    ".flake8",
    ".pylintrc",
    "biome.json",
    "deno.json",
];

/// Detect project type from marker files in priority order.
///
/// Returns the first matching type, or "unknown" if no markers found.
pub fn detect_project_type(root: &Path) -> String {
    for (filename, ptype) in PROJECT_INDICATORS {
        if root.join(filename).is_file() {
            return ptype.to_string();
        }
    }
    "unknown".to_string()
}

/// Scan project root and return structured metadata.
pub fn scan_project_structure(root: &Path) -> ProjectInfo {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".to_string());

    let key_dirs = KEY_DIRS
        .iter()
        .filter(|d| root.join(d).is_dir())
        .map(|d| d.to_string())
        .collect();

    let config_files = CONFIG_FILES
        .iter()
        .filter(|f| root.join(f).is_file())
        .map(|f| f.to_string())
        .collect();

    ProjectInfo {
        project_type: detect_project_type(root),
        name,
        key_dirs,
        config_files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn detect_python_from_pyproject() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("pyproject.toml"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "python");
    }

    #[test]
    fn detect_python_from_setup_py() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("setup.py"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "python");
    }

    #[test]
    fn detect_nodejs_from_package_json() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(detect_project_type(dir.path()), "nodejs");
    }

    #[test]
    fn detect_go_from_go_mod() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("go.mod"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "go");
    }

    #[test]
    fn detect_rust_from_cargo_toml() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "rust");
    }

    #[test]
    fn detect_java_from_pom_xml() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("pom.xml"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "java");
    }

    #[test]
    fn detect_java_from_build_gradle() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("build.gradle"), "").unwrap();
        assert_eq!(detect_project_type(dir.path()), "java");
    }

    #[test]
    fn detect_unknown_when_no_markers() {
        let dir = TempDir::new().unwrap();
        assert_eq!(detect_project_type(dir.path()), "unknown");
    }

    #[test]
    fn priority_order_pyproject_over_package_json() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("pyproject.toml"), "").unwrap();
        fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(detect_project_type(dir.path()), "python");
    }

    #[test]
    fn scan_finds_key_dirs() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::create_dir(dir.path().join("tests")).unwrap();
        fs::create_dir(dir.path().join("docs")).unwrap();
        let info = scan_project_structure(dir.path());
        assert!(info.key_dirs.contains(&"src".to_string()));
        assert!(info.key_dirs.contains(&"tests".to_string()));
        assert!(info.key_dirs.contains(&"docs".to_string()));
    }

    #[test]
    fn scan_finds_config_files() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        fs::write(dir.path().join("Makefile"), "").unwrap();
        let info = scan_project_structure(dir.path());
        assert!(info.config_files.contains(&"Cargo.toml".to_string()));
        assert!(info.config_files.contains(&"Makefile".to_string()));
    }

    #[test]
    fn scan_derives_project_name() {
        let dir = TempDir::new().unwrap();
        let info = scan_project_structure(dir.path());
        assert!(!info.name.is_empty());
    }
}
