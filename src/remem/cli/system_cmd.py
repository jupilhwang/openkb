"""System sub-command handler for CLI."""

from __future__ import annotations

import argparse
import os

from remem.cli.formatter import format_output
from remem.memory_blocks import MemoryBlockStore


_SERVER_MODE_MSG = (
    "This action requires MCP server mode. Run `remem serve` to start the server."
)

SYSTEM_ACTIONS = ["status", "check-onboarding", "maintenance", "onboarding", "index"]

_SERVER_ONLY_ACTIONS = frozenset({"maintenance", "onboarding", "index"})


def _init_memory_store() -> MemoryBlockStore:
    cache_dir = os.environ.get(
        "REMEM_CACHE_DIR",
        os.path.expanduser("~/.cache/opencode-remem"),
    )
    os.makedirs(cache_dir, exist_ok=True)
    return MemoryBlockStore(db_path=os.path.join(cache_dir, "memory.sqlite"))


def _output(text: str, *, json_mode: bool, is_error: bool = False) -> None:
    print(format_output(text, json_mode=json_mode, is_error=is_error))


def _output_data(data: str | dict | list, *, json_mode: bool) -> None:
    print(format_output(data, json_mode=json_mode))


def run_system(args: argparse.Namespace) -> int:
    """Execute system sub-command. Returns exit code."""
    action = args.action
    json_mode = getattr(args, "json", False)

    if action in _SERVER_ONLY_ACTIONS:
        _output(
            f"Error: '{action}' {_SERVER_MODE_MSG}",
            json_mode=json_mode,
            is_error=True,
        )
        return 1

    if action == "status":
        return _handle_status(args, json_mode)
    if action == "check-onboarding":
        return _handle_check_onboarding(args, json_mode)

    _output(
        f"Error: unknown system action '{action}'", json_mode=json_mode, is_error=True
    )
    return 1


def _handle_status(args: argparse.Namespace, json_mode: bool) -> int:
    cache_dir = os.environ.get(
        "REMEM_CACHE_DIR",
        os.path.expanduser("~/.cache/opencode-remem"),
    )
    store = _init_memory_store()
    try:
        stats = store.get_stats(project=getattr(args, "project", None))
        if json_mode:
            data = {
                "cache_dir": cache_dir,
                "memory_blocks": stats["active"],
                "total_blocks": stats["total"],
                "project": getattr(args, "project", None),
            }
            _output_data(data, json_mode=True)
        else:
            lines = [
                f"Cache dir: {cache_dir}",
                f"Memory blocks (active): {stats['active']}",
                f"Memory blocks (total): {stats['total']}",
                f"Project: {getattr(args, 'project', None) or '(all)'}",
            ]
            _output("\n".join(lines), json_mode=False)
        return 0
    finally:
        store.close()


def _handle_check_onboarding(args: argparse.Namespace, json_mode: bool) -> int:
    store = _init_memory_store()
    try:
        block = store.get_block("project-overview")
        if block is not None:
            _output(
                f"Project overview found: {len(block.content)} chars",
                json_mode=json_mode,
            )
        else:
            _output(
                "Project overview not found. Run onboarding via MCP server.",
                json_mode=json_mode,
            )
        return 0
    finally:
        store.close()
