"""Entry point for `python -m remem`."""

import argparse


def main():
    parser = argparse.ArgumentParser(description="Remem Server")
    parser.add_argument(
        "--search-root",
        type=str,
        default=None,
        help="Root directory for file indexing. Priority: CLI arg > SEARCH_ROOT env > cwd",
    )
    parser.add_argument(
        "--embedding-model",
        type=str,
        default=None,
        help="Embedding model name. Priority: CLI arg > EMBEDDING_MODEL env > bge-m3:latest",
    )
    args = parser.parse_args()

    from remem import server

    if args.search_root:
        server._cli_search_root = args.search_root
    if args.embedding_model:
        server._cli_embedding_model = args.embedding_model
    server.mcp.run(transport="stdio")


if __name__ == "__main__":
    main()
