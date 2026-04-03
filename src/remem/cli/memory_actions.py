"""Advanced memory action handlers (recall, handoff, distill, promote, etc.)."""

from __future__ import annotations

import argparse
import json

from remem.cli.formatter import format_output
from remem.memory_blocks import MemoryBlockStore, _UNSET


def _output(text: str, *, json_mode: bool, is_error: bool = False) -> None:
    print(format_output(text, json_mode=json_mode, is_error=is_error))


def handle_update(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'update'", json_mode=args.json, is_error=True
        )
        return 1
    try:
        if args.content:
            existing = store.get_block(args.label)
            if existing is None:
                _output(
                    f"Error: memory block not found: '{args.label}'",
                    json_mode=args.json,
                    is_error=True,
                )
                return 1
            new_content = existing.content + args.content
            store.set_block(
                label=args.label,
                content=new_content,
                scope=existing.scope,
                project=args.project if args.project is not None else _UNSET,
                description=args.description or existing.description,
                limit=args.limit if args.limit is not None else existing.limit,
                tags=json.loads(args.tags) if args.tags else _UNSET,
            )
        else:
            kw: dict = {"label": args.label}
            if args.scope and args.scope != "all":
                kw["scope"] = args.scope
            if args.description:
                kw["description"] = args.description
            if args.limit is not None:
                kw["limit"] = args.limit
            if args.tags:
                kw["tags"] = json.loads(args.tags)
            if args.clear_project:
                kw["project"] = None
            elif args.project:
                kw["project"] = args.project
            store.update_block_meta(**kw)
        _output(f"Updated: memory block '{args.label}'", json_mode=args.json)
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def handle_replace(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'replace'", json_mode=args.json, is_error=True
        )
        return 1
    if not args.old_str or not args.new_str:
        _output(
            "Error: old-str and new-str are required for 'replace'",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    try:
        block = store.replace_in_block(args.label, args.old_str, args.new_str)
        _output(f"Updated: memory block '{block.label}'", json_mode=args.json)
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def handle_recall(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    trigger = args.trigger or args.query
    valid_triggers = {"session_start", "before_task", "before_delegate", "on_failure"}
    if not trigger or trigger not in valid_triggers:
        _output(
            f"Error: invalid trigger. Use: {', '.join(sorted(valid_triggers))}",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    result = store.recall_pack(trigger, project=args.project)
    lines = [f"Recall Pack: trigger={trigger}"]
    for section, blocks in result.items():
        if blocks:
            lines.append(f"\n## {section} ({len(blocks)})")
            for b in blocks[:5]:
                preview = b.content[:100] + "..." if len(b.content) > 100 else b.content
                lines.append(f"- {b.label} (imp={b.importance:.2f}): {preview}")
    if all(len(blocks) == 0 for blocks in result.values()):
        lines.append("No memory blocks found for this trigger.")
    _output("\n".join(lines), json_mode=args.json)
    return 0


def handle_handoff(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label or not args.content:
        _output(
            "Error: label and content required for 'handoff'",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    try:
        tags = json.loads(args.tags) if args.tags else ["handoff"]
        related_to = json.loads(args.related_to) if args.related_to else _UNSET
        block = store.set_block(
            args.label,
            args.content,
            scope="global",
            project=args.project if args.project else _UNSET,
            tags=tags,
            importance=args.importance or 0.6,
            related_to=related_to,
            memory_type="handoff",
            durability="transient",
        )
        _output(
            f"Handoff saved: '{block.label}' ({len(block.content)} chars)",
            json_mode=args.json,
        )
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def handle_distill(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label or not args.content:
        _output(
            "Error: label and content required for 'distill'",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    try:
        tags = json.loads(args.tags) if args.tags else ["analysis"]
        related_to = json.loads(args.related_to) if args.related_to else _UNSET
        block = store.set_block(
            args.label,
            args.content,
            scope="global",
            project=args.project if args.project else _UNSET,
            tags=tags,
            importance=args.importance or 0.7,
            related_to=related_to,
            memory_type="analysis",
            durability="candidate",
        )
        _output(
            f"Distilled: '{block.label}' ({len(block.content)} chars)",
            json_mode=args.json,
        )
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def handle_promote(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'promote'", json_mode=args.json, is_error=True
        )
        return 1
    durability = args.durability or "durable"
    try:
        block = store.promote_block(args.label, durability)
        _output(
            f"Promoted: '{block.label}' → durability={block.durability}",
            json_mode=args.json,
        )
        return 0
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1


def handle_consolidate(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    stats = store.consolidate()
    lines = [
        "Consolidation complete",
        f"Evaluated: {stats['total_evaluated']} blocks",
        f"Archived: {stats['archived_count']} blocks",
        f"Dedup archived: {stats['dedup_archived_count']} blocks",
        f"Merged: {stats.get('merge_count', 0)} blocks",
        f"Purged: {stats['purged_count']} blocks",
    ]
    _output("\n".join(lines), json_mode=args.json)
    return 0


def handle_related(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'related'", json_mode=args.json, is_error=True
        )
        return 1
    try:
        related = store.get_related(args.label)
    except ValueError as e:
        _output(f"Error: {e}", json_mode=args.json, is_error=True)
        return 1
    if not related:
        _output(f"No related blocks for '{args.label}'", json_mode=args.json)
        return 0
    lines = [f"Related to '{args.label}' ({len(related)} connections):"]
    for r in related:
        direction = "→" if r["direction"] == "outgoing" else "←"
        lines.append(f"  {direction} {r['label']} ({r['relation']})")
    _output("\n".join(lines), json_mode=args.json)
    return 0


def handle_unarchive(store: MemoryBlockStore, args: argparse.Namespace) -> int:
    if not args.label:
        _output(
            "Error: label is required for 'unarchive'",
            json_mode=args.json,
            is_error=True,
        )
        return 1
    block = store.unarchive_block(args.label)
    if block is None:
        existing = store.get_block(args.label)
        if existing is None:
            _output(
                f"Error: memory block not found: '{args.label}'",
                json_mode=args.json,
                is_error=True,
            )
        else:
            _output(
                f"Block '{args.label}' is not archived",
                json_mode=args.json,
                is_error=True,
            )
        return 1
    _output(f"Unarchived: memory block '{block.label}'", json_mode=args.json)
    return 0
