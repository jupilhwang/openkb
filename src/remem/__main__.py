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
        nargs="*",
        default=None,
        help="Root directory for file indexing (accepts multiple paths)",
    )
    serve_parser.add_argument(
        "--embedding-model",
        type=str,
        default=None,
        help="Embedding model name",
    )
    serve_parser.add_argument(
        "--transport",
        type=str,
        choices=["stdio", "sse", "streamable-http"],
        default="stdio",
        help="Transport protocol (default: stdio)",
    )
    serve_parser.add_argument(
        "--host",
        type=str,
        default="127.0.0.1",
        help="Host to bind HTTP transport (default: 127.0.0.1)",
    )
    serve_parser.add_argument(
        "--port",
        type=int,
        default=3927,
        help="Port for HTTP transport (default: 3927)",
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

    search_roots = getattr(args, "search_root", None)
    embedding_model = getattr(args, "embedding_model", None)
    transport = getattr(args, "transport", "stdio")
    host = getattr(args, "host", "127.0.0.1")
    port = getattr(args, "port", 3927)

    if search_roots:
        if isinstance(search_roots, list):
            server._cli_search_root = search_roots[0]
            if len(search_roots) > 1:
                server._cli_additional_roots = search_roots[1:]
        else:
            server._cli_search_root = search_roots
    if embedding_model:
        server._cli_embedding_model = embedding_model

    server._cli_transport = transport
    server._cli_host = host
    server._cli_port = port

    kwargs: dict = {}
    if transport != "stdio":
        kwargs["host"] = host
        kwargs["port"] = port
    server.mcp.run(transport=transport, **kwargs)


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
