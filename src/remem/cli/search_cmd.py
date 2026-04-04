"""Search sub-command handler for CLI."""

from __future__ import annotations

import argparse

from remem.cli.common import (
    init_memory_store,
    output,
    preview,
    search_memory_blocks,
)


_SERVER_MODE_MSG = (
    "Document search requires MCP server mode. "
    "Run `remem serve` to start the server, then use search via MCP client."
)


def register_parser(subparsers) -> None:
    """Register the 'search' sub-command parser with its arguments."""
    search_parser = subparsers.add_parser("search", help="Search documents and memory")
    search_parser.add_argument("--query", type=str, default=None, help="Search query")
    search_parser.add_argument(
        "--collection",
        type=str,
        default="memory",
        choices=["memory", "documents", "all"],
    )
    search_parser.add_argument("--limit", type=int, default=5)
    search_parser.add_argument("--doc-id", dest="doc_id", type=str, default=None)
    search_parser.add_argument("--scope", type=str, default="all")
    search_parser.add_argument("--project", type=str, default=None)
    search_parser.add_argument("--tags", type=str, default=None, help="JSON array")
    search_parser.add_argument(
        "--include-event-logs",
        dest="include_event_logs",
        action="store_true",
        default=False,
    )
    search_parser.add_argument(
        "--json", action="store_true", default=False, help="JSON output"
    )


def run_search(args: argparse.Namespace) -> int:
    """Execute search sub-command. Returns exit code."""
    json_mode = getattr(args, "json", False)

    if getattr(args, "doc_id", None):
        output(
            f"Error: --doc-id retrieval requires server mode. {_SERVER_MODE_MSG}",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    collection = getattr(args, "collection", "memory")

    if collection in ("documents", "all"):
        output(
            f"Error: --collection {collection} requires server mode. {_SERVER_MODE_MSG}",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    query = getattr(args, "query", None)
    if not query:
        output(
            "Error: --query is required for search", json_mode=json_mode, is_error=True
        )
        return 1

    return _search_memory(args, query, json_mode)


def _search_memory(args: argparse.Namespace, query: str, json_mode: bool) -> int:
    store = init_memory_store()
    try:
        tags_raw = getattr(args, "tags", None)
        tags = None
        if tags_raw:
            import json

            tags = json.loads(tags_raw)

        limit = getattr(args, "limit", 5)
        if limit is None:
            limit = 5

        matched = search_memory_blocks(
            store,
            query,
            limit=limit,
            tags=tags,
            scope=getattr(args, "scope", "all") or "all",
            project=getattr(args, "project", None),
            include_event_logs=getattr(args, "include_event_logs", False),
        )
        if not matched:
            output(f"No memory blocks matching '{query}'", json_mode=json_mode)
            return 0
        lines = []
        for b in matched:
            lines.append(f"- {b.label}: {preview(b.content)}")
        output("\n".join(lines), json_mode=json_mode)
        return 0
    except Exception as e:
        output(f"Error: {e}", json_mode=json_mode, is_error=True)
        return 2
    finally:
        store.close()
