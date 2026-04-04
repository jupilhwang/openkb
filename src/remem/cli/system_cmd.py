"""System sub-command handler for CLI."""

from __future__ import annotations

import argparse
import os
from collections.abc import Callable

from remem.cli.common import init_memory_store, output, output_data


_SERVER_MODE_MSG = (
    "This action requires MCP server mode. Run `remem serve` to start the server."
)

SYSTEM_ACTIONS = ["status", "check-onboarding", "maintenance", "onboarding", "index"]


def _handle_status(store, args: argparse.Namespace, json_mode: bool) -> int:
    cache_dir = os.environ.get(
        "REMEM_CACHE_DIR",
        os.path.expanduser("~/.cache/opencode-remem"),
    )
    stats = store.get_stats(project=getattr(args, "project", None))
    if json_mode:
        data = {
            "cache_dir": cache_dir,
            "memory_blocks": stats["active"],
            "total_blocks": stats["total"],
            "project": getattr(args, "project", None),
        }
        output_data(data, json_mode=True)
    else:
        lines = [
            f"Cache dir: {cache_dir}",
            f"Memory blocks (active): {stats['active']}",
            f"Memory blocks (total): {stats['total']}",
            f"Project: {getattr(args, 'project', None) or '(all)'}",
        ]
        output("\n".join(lines), json_mode=False)
    return 0


def _handle_check_onboarding(store, args: argparse.Namespace, json_mode: bool) -> int:
    block = store.get_block("project-overview")
    if block is not None:
        output(
            f"Project overview found: {len(block.content)} chars",
            json_mode=json_mode,
        )
    else:
        output(
            "Project overview not found. Run onboarding via MCP server.",
            json_mode=json_mode,
        )
    return 0


def _handle_server_only(_store, args: argparse.Namespace, json_mode: bool) -> int:
    action = args.action
    output(
        f"Error: '{action}' {_SERVER_MODE_MSG}",
        json_mode=json_mode,
        is_error=True,
    )
    return 1


_ACTIONS: dict[str, Callable[..., int]] = {
    "status": _handle_status,
    "check-onboarding": _handle_check_onboarding,
    "maintenance": _handle_server_only,
    "onboarding": _handle_server_only,
    "index": _handle_server_only,
}


def register_parser(subparsers) -> None:
    """Register the 'system' sub-command parser with its arguments."""
    system_parser = subparsers.add_parser("system", help="System operations")
    system_parser.add_argument("action", choices=SYSTEM_ACTIONS, help="System action")
    system_parser.add_argument("--path", type=str, default=None)
    system_parser.add_argument("--project", type=str, default=None)
    system_parser.add_argument(
        "--json", action="store_true", default=False, help="JSON output"
    )


def run_system(args: argparse.Namespace) -> int:
    """Execute system sub-command. Returns exit code."""
    action = args.action
    json_mode = getattr(args, "json", False)

    handler = _ACTIONS.get(action)
    if handler is None:
        output(
            f"Error: unknown system action '{action}'",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    # Server-only actions don't need a store
    if action in {"maintenance", "onboarding", "index"}:
        return handler(None, args, json_mode)

    store = init_memory_store()
    try:
        return handler(store, args, json_mode)
    finally:
        store.close()
