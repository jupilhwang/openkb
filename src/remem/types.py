# src/remem/types.py
from dataclasses import dataclass, field

# Memory taxonomy: formal types for dual-purpose memory system
MEMORY_TYPES: frozenset[str] = frozenset(
    {
        "error-pattern",
        "reflexion",
        "session-snapshot",
        "user-preference",
        "analysis",
        "handoff",
        "event-log",
        "general",
    }
)

# Durability levels: transient < candidate < durable
DURABILITY_LEVELS: frozenset[str] = frozenset(
    {
        "transient",
        "candidate",
        "durable",
    }
)

INDEXED_EXTENSIONS = frozenset(
    {
        # Existing
        ".md",
        ".ts",
        ".tsx",
        ".js",
        ".json",
        ".py",
        # Systems languages
        ".go",
        ".rs",
        ".c",
        ".cpp",
        ".h",
        ".hpp",
        # JVM languages
        ".java",
        ".kt",
        ".scala",
        # Web
        ".html",
        ".css",
        ".scss",
        ".less",
        ".graphql",
        ".vue",
        ".svelte",
        # Config/Data
        ".yaml",
        ".yml",
        ".toml",
        ".xml",
        ".ini",
        ".cfg",
        # Scripting
        ".sh",
        ".bash",
        ".zsh",
        ".fish",
        ".rb",
        ".php",
        ".lua",
        ".r",
        ".pl",
        # Swift/Dart
        ".swift",
        ".dart",
        # Infrastructure
        ".tf",
        ".hcl",
        ".dockerfile",
        # Protocol/Schema
        ".proto",
        ".sql",
        # Docs
        ".rst",
        ".txt",
        ".csv",
        # Makefile variants (no extension but commonly named)
        ".mk",
        ".makefile",
    }
)
SEARCH_EXCLUDED_PATH_PATTERNS: tuple[str, ...] = (
    "/skills/",
    "/agents/",
)

EXCLUDED_DIRS = frozenset(
    {"node_modules", "dist", "build", "coverage", ".git", "__pycache__", ".venv"}
)


@dataclass
class Document:
    id: str
    content: str
    path: str = ""
    modified_at: int = 0
    indexed_at: int = 0
    freshness_bucket: str = ""
    retention_signal: str = ""
    parent_id: str = ""  # empty means this IS the parent/root document
    content_type: str = ""  # "code", "prose", or ""


@dataclass
class SearchResult:
    id: str
    score: float
    content: str = ""
    path: str = ""


@dataclass
class HybridResult(SearchResult):
    bm25_score: float = 0.0
    fts5_score: float = 0.0
    semantic_score: float = 0.0
    rerank_score: float = 0.0
    snippet: str | None = None
