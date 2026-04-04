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

    # Each module registers its own parser
    from remem.cli.memory_cmd import register_parser as register_memory
    from remem.cli.search_cmd import register_parser as register_search
    from remem.cli.system_cmd import register_parser as register_system

    register_memory(subparsers)
    register_search(subparsers)
    register_system(subparsers)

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
