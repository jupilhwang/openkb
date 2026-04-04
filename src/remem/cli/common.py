"""Shared CLI utilities — single source of truth for init, output, and parsing."""

from __future__ import annotations

import json
import os

from remem.cli.formatter import format_output
from remem.memory_blocks import MemoryBlockStore


def init_memory_store() -> MemoryBlockStore:
    """Initialize MemoryBlockStore with standard cache path."""
    cache_dir = os.path.realpath(
        os.environ.get(
            "REMEM_CACHE_DIR",
            os.path.expanduser("~/.cache/opencode-remem"),
        )
    )
    os.makedirs(cache_dir, exist_ok=True)
    return MemoryBlockStore(db_path=os.path.join(cache_dir, "memory.sqlite"))


def output(text: str, *, json_mode: bool, is_error: bool = False) -> None:
    """Print formatted output (text or JSON)."""
    print(format_output(text, json_mode=json_mode, is_error=is_error))


def output_data(data: str | dict | list, *, json_mode: bool) -> None:
    """Print data as formatted text or JSON."""
    print(format_output(data, json_mode=json_mode))


def preview(text: str | None, max_len: int = 100) -> str:
    """Truncate text for display, handling None safely."""
    if not text:
        return "(empty)"
    return text[:max_len] + "..." if len(text) > max_len else text


def parse_tags(raw: str | None) -> list[str] | None:
    """Parse --tags JSON array with shape validation."""
    if not raw:
        return None
    parsed = json.loads(raw)
    if not isinstance(parsed, list):
        raise ValueError(f"--tags must be a JSON array, got {type(parsed).__name__}")
    return [str(t) for t in parsed]


def parse_related_to(raw: str | None) -> list[dict] | None:
    """Parse --related-to JSON array with shape validation."""
    if not raw:
        return None
    parsed = json.loads(raw)
    if not isinstance(parsed, list):
        raise ValueError(
            f"--related-to must be a JSON array, got {type(parsed).__name__}"
        )
    return parsed


def search_memory_blocks(
    store: MemoryBlockStore,
    query: str,
    *,
    limit: int = 10,
    tags: list[str] | None = None,
    scope: str = "all",
    project: str | None = None,
    include_event_logs: bool = False,
) -> list:
    """Search memory blocks by substring match. Returns matching blocks."""
    blocks = store.list_blocks(
        scope=scope,
        project=project,
        tags=tags,
        include_event_logs=include_event_logs,
        include_global=project is not None,
    )
    query_lower = query.lower()
    matched = [
        b
        for b in blocks
        if query_lower in (b.content or "").lower() or query_lower in b.label.lower()
    ]
    return matched[:limit]
