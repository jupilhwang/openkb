# src/remem/onboarding.py
"""Project onboarding: detect type, scan structure, generate memory content."""

import json, os, re  # noqa: E401
from collections import Counter
from pathlib import Path

_PROJECT_INDICATORS = [
    ("pyproject.toml", "python"),
    ("setup.py", "python"),
    ("package.json", "nodejs"),
    ("go.mod", "go"),
    ("Cargo.toml", "rust"),
    ("pom.xml", "java"),
    ("build.gradle", "java"),
]
_KEY_DIRS = (
    "src lib pkg cmd internal tests test spec docs doc scripts bin tools".split()
)
_CONFIG_FILES = (
    "pyproject.toml setup.py setup.cfg package.json tsconfig.json go.mod Cargo.toml "
    "pom.xml build.gradle Makefile CMakeLists.txt .eslintrc .eslintrc.json .eslintrc.js "
    ".prettierrc .prettierrc.json ruff.toml .flake8 .pylintrc biome.json deno.json"
).split()
_SKIP = {"node_modules", ".git", "__pycache__", ".venv", "dist"}


def detect_project_type(root: str) -> str:
    """Detect project type from config files in priority order."""
    for filename, ptype in _PROJECT_INDICATORS:
        if os.path.isfile(os.path.join(root, filename)):
            return ptype
    return "unknown"


def scan_project_structure(root: str) -> dict:
    """Scan project root and return structured metadata dict."""
    return {
        "type": detect_project_type(root),
        "key_dirs": [n for n in _KEY_DIRS if os.path.isdir(os.path.join(root, n))],
        "file_counts": _count_files(root),
        "readme_summary": _read_readme(root),
        "build_commands": _extract_build_commands(root),
        "config_files": [
            n for n in _CONFIG_FILES if os.path.isfile(os.path.join(root, n))
        ],
    }


def generate_overview_content(info: dict) -> str:
    """Format project info into a markdown overview."""
    lines = ["# Project Overview", "", f"**Type:** {info['type']}"]
    if info.get("key_dirs"):
        lines.append(
            f"**Key directories:** {', '.join(f'`{d}`' for d in info['key_dirs'])}"
        )
    if info.get("file_counts"):
        lines += ["", "## File Distribution"]
        for ext, cnt in sorted(info["file_counts"].items(), key=lambda x: -x[1]):
            lines.append(f"- `{ext}`: {cnt} files")
    if info.get("readme_summary"):
        lines += ["", "## README Summary", info["readme_summary"]]
    return "\n".join(lines)


def generate_conventions_content(info: dict) -> str:
    """Format project info into a markdown conventions block."""
    lines = ["# Project Conventions"]
    if info.get("build_commands"):
        lines += ["", "## Build/Test Commands"]
        for name, cmd in info["build_commands"].items():
            lines.append(f"- **{name}:** `{cmd}`")
    if info.get("config_files"):
        lines += ["", "## Config Files Detected"]
        lines += [f"- `{cf}`" for cf in info["config_files"]]
    if not info.get("build_commands") and not info.get("config_files"):
        lines += ["", "No build commands or config files detected."]
    return "\n".join(lines)


def _count_files(root: str) -> dict[str, int]:
    counter: Counter[str] = Counter()
    for _, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in _SKIP]
        for f in filenames:
            ext = os.path.splitext(f)[1]
            if ext:
                counter[ext] += 1
    return dict(counter.most_common(5))


def _read_readme(root: str) -> str:
    path = os.path.join(root, "README.md")
    if not os.path.isfile(path):
        return ""
    try:
        with open(path, encoding="utf-8") as f:
            return f.read(500)
    except (OSError, UnicodeDecodeError):
        return ""


def _read_file(root: str, name: str) -> str | None:
    p = os.path.join(root, name)
    if not os.path.isfile(p):
        return None
    try:
        return Path(p).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return None


def _extract_build_commands(root: str) -> dict[str, str]:
    cmds: dict[str, str] = {}
    c = _read_file(root, "pyproject.toml")
    if c:
        if "[tool.pytest" in c:
            cmds["test"] = "pytest"
        if re.search(r"\[tool\.ruff", c):
            cmds["lint"] = "ruff check ."
    c = _read_file(root, "package.json")
    if c:
        try:
            cmds.update(json.loads(c).get("scripts", {}))
        except (json.JSONDecodeError, TypeError):
            pass
    c = _read_file(root, "Makefile")
    if c:
        for m in re.finditer(r"^([a-zA-Z_][a-zA-Z0-9_-]*):", c, re.MULTILINE):
            cmds[m.group(1)] = f"make {m.group(1)}"
    return cmds
