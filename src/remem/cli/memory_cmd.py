"""Memory sub-command handler for CLI."""

from __future__ import annotations

import argparse
import json
from collections.abc import Callable

from remem.cli.common import (
    init_memory_store,
    output,
    output_data,
    parse_tags,
    preview,
    search_memory_blocks,
)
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
from remem.memory_blocks import _UNSET


# --- Basic CRUD action handlers ---


def _handle_get(store, args: argparse.Namespace) -> int:
    if not args.label:
        output("Error: label is required for 'get'", json_mode=args.json, is_error=True)
        return 1
    block = store.get_block(args.label)
    if block is None:
        output(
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
    output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_set(store, args: argparse.Namespace) -> int:
    if not args.label:
        output("Error: label is required for 'set'", json_mode=args.json, is_error=True)
        return 1
    if not args.content:
        output(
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
        output(
            f"Saved: memory block '{block.label}' ({len(block.content)}/{block.limit} chars)",
            json_mode=args.json,
        )
        return 0
    except ValueError as e:
        output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def _handle_delete(store, args: argparse.Namespace) -> int:
    if not args.label:
        output(
            "Error: label is required for 'delete'", json_mode=args.json, is_error=True
        )
        return 1
    try:
        store.delete_block(args.label)
        output(f"Deleted: memory block '{args.label}'", json_mode=args.json)
        return 0
    except ValueError as e:
        output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def _handle_list(store, args: argparse.Namespace) -> int:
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
        output("No memory blocks found.", json_mode=args.json)
        return 0
    lines = []
    for b in blocks:
        lines.append(
            f"- {b.label} [{b.scope}] ({len(b.content or '')} chars): {preview(b.content)}"
        )
    output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_search(store, args: argparse.Namespace) -> int:
    if not args.query:
        output(
            "Error: query is required for 'search'", json_mode=args.json, is_error=True
        )
        return 1
    limit = args.limit if args.limit is not None else 10
    matched = search_memory_blocks(
        store,
        args.query,
        limit=limit,
        tags=json.loads(args.tags) if args.tags else None,
        scope=args.scope or "all",
        project=args.project,
        include_event_logs=args.include_event_logs,
    )
    if not matched:
        output(f"No memory blocks matching '{args.query}'", json_mode=args.json)
        return 0
    lines = []
    for b in matched:
        lines.append(f"- {b.label}: {preview(b.content)}")
    output("\n".join(lines), json_mode=args.json)
    return 0


def _handle_stats(store, args: argparse.Namespace) -> int:
    stats = store.get_stats(scope=args.scope or "all", project=args.project)
    if args.json:
        output_data(stats, json_mode=True)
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
        output("\n".join(lines), json_mode=False)
    return 0


# --- Action dispatch table ---

_ACTIONS: dict[str, Callable[..., int]] = {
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


def register_parser(subparsers) -> None:
    """Register the 'memory' sub-command parser with its arguments."""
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


def run_memory(args: argparse.Namespace) -> int:
    """Execute memory sub-command. Returns exit code."""
    action = args.action
    handler = _ACTIONS.get(action)
    if handler is None:
        output(
            f"Error: unknown action '{action}'",
            json_mode=getattr(args, "json", False),
            is_error=True,
        )
        return 1
    store = init_memory_store()
    try:
        return handler(store, args)
    except Exception as e:
        output(f"Error: {e}", json_mode=getattr(args, "json", False), is_error=True)
        return 2
    finally:
        store.close()
