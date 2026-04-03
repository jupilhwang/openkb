"""Search sub-command handler for CLI."""

from __future__ import annotations

import argparse
import json
import os

from remem.cli.formatter import format_output
from remem.memory_blocks import MemoryBlockStore


_SERVER_MODE_MSG = (
    "Document search requires MCP server mode. "
    "Run `remem serve` to start the server, then use search via MCP client."
)


def _init_memory_store() -> MemoryBlockStore:
    cache_dir = os.environ.get(
        "REMEM_CACHE_DIR",
        os.path.expanduser("~/.cache/opencode-remem"),
    )
    os.makedirs(cache_dir, exist_ok=True)
    return MemoryBlockStore(db_path=os.path.join(cache_dir, "memory.sqlite"))


def _output(text: str, *, json_mode: bool, is_error: bool = False) -> None:
    print(format_output(text, json_mode=json_mode, is_error=is_error))


def run_search(args: argparse.Namespace) -> int:
    """Execute search sub-command. Returns exit code."""
    json_mode = getattr(args, "json", False)

    # --doc-id requires server mode
    if getattr(args, "doc_id", None):
        _output(
            f"Error: --doc-id retrieval requires server mode. {_SERVER_MODE_MSG}",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    collection = getattr(args, "collection", "memory")

    # documents/all collection require server mode
    if collection in ("documents", "all"):
        _output(
            f"Error: --collection {collection} requires server mode. {_SERVER_MODE_MSG}",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    query = getattr(args, "query", None)
    if not query:
        _output(
            "Error: --query is required for search", json_mode=json_mode, is_error=True
        )
        return 1

    return _search_memory(args, query, json_mode)


def _search_memory(args: argparse.Namespace, query: str, json_mode: bool) -> int:
    store = _init_memory_store()
    try:
        query_lower = query.lower()
        tags = json.loads(args.tags) if getattr(args, "tags", None) else None
        blocks = store.list_blocks(
            scope=getattr(args, "scope", "all") or "all",
            project=getattr(args, "project", None),
            tags=tags,
            include_event_logs=getattr(args, "include_event_logs", False)
            if hasattr(args, "include_event_logs")
            else False,
            include_global=getattr(args, "project", None) is not None,
        )
        matched = [
            b
            for b in blocks
            if query_lower in b.content.lower() or query_lower in b.label.lower()
        ]
        limit = getattr(args, "limit", 5) or 5
        matched = matched[:limit]
        if not matched:
            _output(f"No memory blocks matching '{query}'", json_mode=json_mode)
            return 0
        lines = []
        for b in matched:
            preview = b.content[:100] + "..." if len(b.content) > 100 else b.content
            lines.append(f"- {b.label}: {preview}")
        _output("\n".join(lines), json_mode=json_mode)
        return 0
    finally:
        store.close()
