"""Entry point for `python -m remem`."""

from __future__ import annotations

import argparse
import sys


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="remem",
        description="Remem — Memory & Knowledge Engine",
    )
    subparsers = parser.add_subparsers(dest="command")

    # --- serve (MCP server, default) ---
    serve_parser = subparsers.add_parser("serve", help="Start MCP server (stdio)")
    serve_parser.add_argument(
        "--search-root",
        type=str,
        default=None,
        help="Root directory for file indexing",
    )
    serve_parser.add_argument(
        "--embedding-model",
        type=str,
        default=None,
        help="Embedding model name",
    )

    # --- memory ---
    from remem.cli.memory_cmd import MEMORY_ACTIONS

    memory_parser = subparsers.add_parser("memory", help="Memory block operations")
    memory_parser.add_argument("action", choices=MEMORY_ACTIONS, help="Memory action")
    memory_parser.add_argument("--label", type=str, default=None)
    memory_parser.add_argument("--content", type=str, default=None)
    memory_parser.add_argument("--description", type=str, default=None)
    memory_parser.add_argument("--scope", type=str, default="all")
    memory_parser.add_argument("--project", type=str, default=None)
    memory_parser.add_argument("--tags", type=str, default=None, help="JSON array")
    memory_parser.add_argument("--limit", type=int, default=None)
    memory_parser.add_argument("--importance", type=float, default=None)
    memory_parser.add_argument(
        "--related-to", dest="related_to", type=str, default=None, help="JSON array"
    )
    memory_parser.add_argument(
        "--memory-type", dest="memory_type", type=str, default=None
    )
    memory_parser.add_argument("--durability", type=str, default=None)
    memory_parser.add_argument("--old-str", dest="old_str", type=str, default=None)
    memory_parser.add_argument("--new-str", dest="new_str", type=str, default=None)
    memory_parser.add_argument("--trigger", type=str, default=None)
    memory_parser.add_argument("--query", type=str, default=None)
    memory_parser.add_argument(
        "--decay-aware", dest="decay_aware", action="store_true", default=False
    )
    memory_parser.add_argument(
        "--min-importance", dest="min_importance", type=float, default=None
    )
    memory_parser.add_argument(
        "--include-archived",
        dest="include_archived",
        action="store_true",
        default=False,
    )
    memory_parser.add_argument(
        "--include-event-logs",
        dest="include_event_logs",
        action="store_true",
        default=False,
    )
    memory_parser.add_argument(
        "--clear-project", dest="clear_project", action="store_true", default=False
    )
    memory_parser.add_argument(
        "--json", action="store_true", default=False, help="JSON output"
    )

    # --- search ---
    search_parser = subparsers.add_parser("search", help="Search documents and memory")
    search_parser.add_argument("--query", type=str, default=None, help="Search query")
    search_parser.add_argument(
        "--collection",
        type=str,
        default="memory",
        choices=["memory", "documents", "all"],
    )
    search_parser.add_argument("--limit", type=int, default=5)
    search_parser.add_argument(
        "--mode", type=str, default="hybrid", choices=["hybrid", "bm25", "semantic"]
    )
    search_parser.add_argument("--doc-id", dest="doc_id", type=str, default=None)
    search_parser.add_argument("--scope", type=str, default="all")
    search_parser.add_argument("--project", type=str, default=None)
    search_parser.add_argument("--tags", type=str, default=None, help="JSON array")
    search_parser.add_argument(
        "--min-importance", dest="min_importance", type=float, default=None
    )
    search_parser.add_argument(
        "--decay-aware", dest="decay_aware", action="store_true", default=False
    )
    search_parser.add_argument(
        "--max-age-days", dest="max_age_days", type=int, default=None
    )
    search_parser.add_argument(
        "--path-excludes", dest="path_excludes", type=str, default=None
    )
    search_parser.add_argument(
        "--include-event-logs",
        dest="include_event_logs",
        action="store_true",
        default=False,
    )
    search_parser.add_argument(
        "--json", action="store_true", default=False, help="JSON output"
    )

    # --- system ---
    from remem.cli.system_cmd import SYSTEM_ACTIONS

    system_parser = subparsers.add_parser("system", help="System operations")
    system_parser.add_argument("action", choices=SYSTEM_ACTIONS, help="System action")
    system_parser.add_argument("--path", type=str, default=None)
    system_parser.add_argument("--project", type=str, default=None)
    system_parser.add_argument(
        "--json", action="store_true", default=False, help="JSON output"
    )

    return parser


def _run_serve(args: argparse.Namespace) -> None:
    from remem import server

    search_root = getattr(args, "search_root", None)
    embedding_model = getattr(args, "embedding_model", None)
    if search_root:
        server._cli_search_root = search_root
    if embedding_model:
        server._cli_embedding_model = embedding_model
    server.mcp.run(transport="stdio")


def main() -> None:
    parser = _build_parser()
    args = parser.parse_args()

    if args.command is None or args.command == "serve":
        _run_serve(args)
    elif args.command == "memory":
        from remem.cli.memory_cmd import run_memory

        sys.exit(run_memory(args))
    elif args.command == "search":
        from remem.cli.search_cmd import run_search

        sys.exit(run_search(args))
    elif args.command == "system":
        from remem.cli.system_cmd import run_system

        sys.exit(run_system(args))


if __name__ == "__main__":
    main()
