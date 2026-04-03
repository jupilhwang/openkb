# tests/test_onboarding.py
import os
import json
import pytest
import tempfile

from remem.onboarding import (
    detect_project_type,
    scan_project_structure,
    generate_overview_content,
    generate_conventions_content,
)


# --- detect_project_type tests ---


class TestDetectProjectType:
    def test_detects_python_from_pyproject_toml(self, tmp_path):
        (tmp_path / "pyproject.toml").write_text("[project]\nname='x'")
        assert detect_project_type(str(tmp_path)) == "python"

    def test_detects_python_from_setup_py(self, tmp_path):
        (tmp_path / "setup.py").write_text("from setuptools import setup")
        assert detect_project_type(str(tmp_path)) == "python"

    def test_detects_nodejs_from_package_json(self, tmp_path):
        (tmp_path / "package.json").write_text('{"name": "app"}')
        assert detect_project_type(str(tmp_path)) == "nodejs"

    def test_detects_go_from_go_mod(self, tmp_path):
        (tmp_path / "go.mod").write_text("module example.com/app")
        assert detect_project_type(str(tmp_path)) == "go"

    def test_detects_rust_from_cargo_toml(self, tmp_path):
        (tmp_path / "Cargo.toml").write_text("[package]\nname='x'")
        assert detect_project_type(str(tmp_path)) == "rust"

    def test_detects_java_from_pom_xml(self, tmp_path):
        (tmp_path / "pom.xml").write_text("<project></project>")
        assert detect_project_type(str(tmp_path)) == "java"

    def test_detects_java_from_build_gradle(self, tmp_path):
        (tmp_path / "build.gradle").write_text("apply plugin: 'java'")
        assert detect_project_type(str(tmp_path)) == "java"

    def test_returns_unknown_for_empty_dir(self, tmp_path):
        assert detect_project_type(str(tmp_path)) == "unknown"

    def test_priority_python_over_nodejs(self, tmp_path):
        """When both pyproject.toml and package.json exist, Python wins."""
        (tmp_path / "pyproject.toml").write_text("[project]")
        (tmp_path / "package.json").write_text("{}")
        assert detect_project_type(str(tmp_path)) == "python"


# --- scan_project_structure tests ---


class TestScanProjectStructure:
    def test_returns_project_type(self, tmp_path):
        (tmp_path / "pyproject.toml").write_text("[project]")
        info = scan_project_structure(str(tmp_path))
        assert info["type"] == "python"

    def test_detects_key_directories(self, tmp_path):
        (tmp_path / "src").mkdir()
        (tmp_path / "tests").mkdir()
        (tmp_path / "docs").mkdir()
        info = scan_project_structure(str(tmp_path))
        assert "src" in info["key_dirs"]
        assert "tests" in info["key_dirs"]
        assert "docs" in info["key_dirs"]

    def test_omits_nonexistent_directories(self, tmp_path):
        (tmp_path / "src").mkdir()
        info = scan_project_structure(str(tmp_path))
        assert "tests" not in info["key_dirs"]

    def test_counts_files_by_extension(self, tmp_path):
        (tmp_path / "a.py").write_text("pass")
        (tmp_path / "b.py").write_text("pass")
        (tmp_path / "c.md").write_text("# doc")
        info = scan_project_structure(str(tmp_path))
        assert info["file_counts"][".py"] == 2
        assert info["file_counts"][".md"] == 1

    def test_file_counts_top_5_only(self, tmp_path):
        """Only top 5 extensions by count should be returned."""
        for ext_idx in range(7):
            ext = f".e{ext_idx}"
            for i in range(ext_idx + 1):
                (tmp_path / f"f{ext_idx}_{i}{ext}").write_text("x")
        info = scan_project_structure(str(tmp_path))
        assert len(info["file_counts"]) <= 5

    def test_readme_summary(self, tmp_path):
        readme_text = "A" * 600
        (tmp_path / "README.md").write_text(readme_text)
        info = scan_project_structure(str(tmp_path))
        assert len(info["readme_summary"]) == 500

    def test_readme_summary_missing(self, tmp_path):
        info = scan_project_structure(str(tmp_path))
        assert info["readme_summary"] == ""

    def test_detects_config_files(self, tmp_path):
        (tmp_path / "pyproject.toml").write_text("[project]")
        (tmp_path / "ruff.toml").write_text("[lint]")
        info = scan_project_structure(str(tmp_path))
        assert "pyproject.toml" in info["config_files"]
        assert "ruff.toml" in info["config_files"]

    def test_extracts_build_commands_from_pyproject(self, tmp_path):
        toml_content = (
            '[project]\nname = "x"\n\n'
            "[tool.pytest.ini_options]\ntestpaths = ['tests']\n"
        )
        (tmp_path / "pyproject.toml").write_text(toml_content)
        info = scan_project_structure(str(tmp_path))
        assert "test" in info["build_commands"]

    def test_extracts_build_commands_from_package_json(self, tmp_path):
        pkg = {"name": "app", "scripts": {"test": "jest", "build": "tsc"}}
        (tmp_path / "package.json").write_text(json.dumps(pkg))
        info = scan_project_structure(str(tmp_path))
        assert info["build_commands"]["test"] == "jest"
        assert info["build_commands"]["build"] == "tsc"

    def test_extracts_makefile_targets(self, tmp_path):
        makefile = "build:\n\tgo build\n\ntest:\n\tgo test ./...\n"
        (tmp_path / "Makefile").write_text(makefile)
        info = scan_project_structure(str(tmp_path))
        assert "build" in info["build_commands"]
        assert "test" in info["build_commands"]


# --- generate_overview_content tests ---


class TestGenerateOverviewContent:
    def test_includes_project_type(self):
        info = {
            "type": "python",
            "key_dirs": ["src"],
            "file_counts": {".py": 10},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        result = generate_overview_content(info)
        assert "python" in result.lower()

    def test_includes_key_dirs(self):
        info = {
            "type": "nodejs",
            "key_dirs": ["src", "tests", "docs"],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        result = generate_overview_content(info)
        assert "src" in result
        assert "tests" in result

    def test_includes_file_counts(self):
        info = {
            "type": "go",
            "key_dirs": [],
            "file_counts": {".go": 50, ".md": 3},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        result = generate_overview_content(info)
        assert ".go" in result
        assert "50" in result

    def test_includes_readme_summary(self):
        info = {
            "type": "rust",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "This project does amazing things.",
            "build_commands": {},
            "config_files": [],
        }
        result = generate_overview_content(info)
        assert "This project does amazing things." in result

    def test_returns_string(self):
        info = {
            "type": "unknown",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        assert isinstance(generate_overview_content(info), str)


# --- generate_conventions_content tests ---


class TestGenerateConventionsContent:
    def test_includes_build_commands(self):
        info = {
            "type": "python",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {"test": "pytest", "lint": "ruff check ."},
            "config_files": [],
        }
        result = generate_conventions_content(info)
        assert "pytest" in result
        assert "ruff check" in result

    def test_includes_config_files(self):
        info = {
            "type": "nodejs",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [".eslintrc.json", ".prettierrc"],
        }
        result = generate_conventions_content(info)
        assert ".eslintrc.json" in result
        assert ".prettierrc" in result

    def test_returns_string(self):
        info = {
            "type": "unknown",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        assert isinstance(generate_conventions_content(info), str)

    def test_handles_empty_commands(self):
        info = {
            "type": "unknown",
            "key_dirs": [],
            "file_counts": {},
            "readme_summary": "",
            "build_commands": {},
            "config_files": [],
        }
        result = generate_conventions_content(info)
        assert isinstance(result, str)
        assert len(result) > 0
