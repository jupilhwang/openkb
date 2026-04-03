"""Memory sub-command handler for CLI."""

from __future__ import annotations

import argparse
import json
import os
import sys

from remem.cli.formatter import format_output
from remem.cli.memory_actions import (
    handle_consolidate,
    handle_distill,
    handle_handoff,
    handle_promote,
    handle_recall,
    handle_related,
    handle_replace,
    handle_unarchive,
    handle_update,
)
from remem.memory_blocks import MemoryBlockStore, _UNSET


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


# --- Basic CRUD action handlers ---


def _handle_get(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'get'", json_mode=args.json, is_error=True
        )
        return 1
    block = store.get_block(args.label)
    if block is None:
        _output(
            f"Error: memory block not found: '{args.label}'",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    store.increment_frequency(args.label)
    lines = [f"### {block.label} [{block.scope}]"]
    if block.description:
        lines.append(f"Description: {block.description}")
    if block.tags:
        lines.append(f"Tags: {', '.join(block.tags)}")
    lines.append(f"Size: {len(block.content)}/{block.limit} chars")
    lines.append("")
    lines.append(block.content or "(empty)")
    _output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_set(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'set'", json_mode=args.json, is_error=True
        )
        return 1
    if not args.content:
        _output(
            "Error: content is required for 'set'", json_mode=args.json, is_error=True
        )
        return 1
    scope = "global" if args.scope == "all" else (args.scope or "global")
    tags = json.loads(args.tags) if args.tags else _UNSET
    related_to = json.loads(args.related_to) if args.related_to else _UNSET
    try:
        block = store.set_block(
            args.label,
            args.content,
            scope=scope,
            project=args.project if args.project is not None else _UNSET,
            description=args.description or "",
            limit=args.limit,
            tags=tags,
            importance=args.importance,
            related_to=related_to,
            memory_type=args.memory_type if args.memory_type else _UNSET,
            durability=args.durability if args.durability else _UNSET,
        )
        _output(
            f"Saved: memory block '{block.label}' ({len(block.content)}/{block.limit} chars)",
            json_mode=args.json,
        )
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def _handle_delete(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'delete'", json_mode=args.json, is_error=True
        )
        return 1
    try:
        store.delete_block(args.label)
        _output(f"Deleted: memory block '{args.label}'", json_mode=args.json)
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def _handle_list(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    tags = json.loads(args.tags) if args.tags else None
    use_decay = args.decay_aware or args.min_importance is not None
    project = args.project
    if use_decay:
        blocks = store.list_with_decay(
            scope=args.scope or "all",
            project=project,
            min_importance=args.min_importance,
            include_archived=args.include_archived,
            tags=tags,
            include_event_logs=args.include_event_logs,
            include_global=project is not None,
        )
    else:
        blocks = store.list_blocks(
            scope=args.scope or "all",
            project=project,
            tags=tags,
            include_event_logs=args.include_event_logs,
            include_global=project is not None,
        )
    if not blocks:
        _output("No memory blocks found.", json_mode=args.json)
        return 0
    lines = []
    for b in blocks:
        preview = b.content[:100] + "..." if len(b.content) > 100 else b.content
        lines.append(f"- {b.label} [{b.scope}] ({len(b.content)} chars): {preview}")
    _output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_search(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.query:
        _output(
            "Error: query is required for 'search'", json_mode=args.json, is_error=True
        )
        return 1
    query_lower = args.query.lower()
    tags = json.loads(args.tags) if args.tags else None
    blocks = store.list_blocks(
        scope=args.scope or "all",
        project=args.project,
        tags=tags,
        include_event_logs=args.include_event_logs,
        include_global=args.project is not None,
    )
    matched = [
        b
        for b in blocks
        if query_lower in b.content.lower() or query_lower in b.label.lower()
    ]
    limit = args.limit or 10
    matched = matched[:limit]
    if not matched:
        _output(f"No memory blocks matching '{args.query}'", json_mode=args.json)
        return 0
    lines = []
    for b in matched:
        preview = b.content[:100] + "..." if len(b.content) > 100 else b.content
        lines.append(f"- {b.label}: {preview}")
    _output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_stats(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    stats = store.get_stats(scope=args.scope or "all", project=args.project)
    if args.json:
        _output_data(stats, json_mode=True)
    else:
        lines = [
            f"Total: {stats['total']} blocks",
            f"Active: {stats['active']} blocks",
            f"Archived: {stats['archived']} blocks",
            f"Avg importance: {stats['avg_importance']}",
            f"Avg age: {stats['avg_age_days']} days",
            f"Capacity entries: {stats['capacity_entries_used']}/{stats['capacity_entries_max']}",
            f"Capacity bytes: {stats['capacity_bytes_used']}/{stats['capacity_bytes_max']}",
        ]
        _output("\n".join(lines), json_mode=False)
    return 0


# --- Action dispatch table ---

_ACTIONS: dict[str, callable] = {
    "get": _handle_get,
    "set": _handle_set,
    "delete": _handle_delete,
    "list": _handle_list,
    "search": _handle_search,
    "update": handle_update,
    "replace": handle_replace,
    "recall": handle_recall,
    "handoff": handle_handoff,
    "distill": handle_distill,
    "promote": handle_promote,
    "consolidate": handle_consolidate,
    "stats": _handle_stats,
    "related": handle_related,
    "unarchive": handle_unarchive,
}

MEMORY_ACTIONS = list(_ACTIONS.keys())


def run_memory(args: argparse.Namespace) -> int:
    """Execute memory sub-command. Returns exit code."""
    action = args.action
    handler = _ACTIONS.get(action)
    if handler is None:
        _output(
            f"Error: unknown action '{action}'",
            json_mode=getattr(args, "json", False),
            is_error=True,
        )
        return 1
    store = _init_memory_store()
    try:
        return handler(store, args)
    except Exception as e:
        _output(f"Error: {e}", json_mode=getattr(args, "json", False), is_error=True)
        return 2
    finally:
        store.close()
