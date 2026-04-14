from __future__ import annotations

import json
import logging
import math
import os
import re
import sqlite3
from collections import defaultdict
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from difflib import SequenceMatcher
from pathlib import Path

from .types import DURABILITY_LEVELS, MEMORY_TYPES

logger = logging.getLogger(__name__)


def _load_capacity_config() -> dict:
    """Load capacity knobs from environment variables with design-doc defaults.

    Env vars: MEMORY_MAX_ENTRIES (default 2000), MEMORY_MAX_BYTES (default 10 MB),
              MEMORY_PURGE_GRACE_DAYS (default 30).
    """
    return {
        "max_entries": int(os.environ.get("MEMORY_MAX_ENTRIES", "2000")),
        "max_bytes": int(os.environ.get("MEMORY_MAX_BYTES", "10485760")),
        "purge_grace_days": int(os.environ.get("MEMORY_PURGE_GRACE_DAYS", "30")),
    }


# --- Capacity & Retention Constants (env-backed) ---
_capacity_cfg = _load_capacity_config()
MEMORY_MAX_ENTRIES: int = _capacity_cfg["max_entries"]
MEMORY_MAX_BYTES: int = _capacity_cfg["max_bytes"]
MEMORY_PURGE_GRACE_DAYS: int = _capacity_cfg["purge_grace_days"]
PROTECTED_TAGS: frozenset[str] = frozenset({"user-preference", "protected", "pinned"})

# Retention score tuning (approved formula: min(frequency / 20, 0.3))
_DECAY_LAMBDA: float = 0.03
_FREQ_DIVISOR: float = 20.0
_FREQ_BONUS_CAP: float = 0.3

_SCHEMA = """\
CREATE TABLE IF NOT EXISTS memory_blocks (
    label TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    description TEXT DEFAULT '',
    scope TEXT NOT NULL DEFAULT 'global',
    project TEXT,
    tags TEXT DEFAULT '[]',
    "limit" INTEGER DEFAULT 5000,
    read_only INTEGER DEFAULT 0,
    created_at TEXT,
    updated_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_memory_scope ON memory_blocks(scope);
CREATE INDEX IF NOT EXISTS idx_memory_project ON memory_blocks(project);
"""

# Migration columns added for self-improving memory system.
# Applied via _migrate_schema() — safe to run repeatedly.
_MIGRATION_COLUMNS = [
    ("importance", "REAL DEFAULT 0.5"),
    ("frequency", "INTEGER DEFAULT 0"),
    ("last_accessed", "TEXT"),
    ("archived", "INTEGER DEFAULT 0"),
    ("related_to", "TEXT"),
    ("archived_at", "TEXT"),
    ("memory_type", "TEXT DEFAULT 'general'"),
    ("durability", "TEXT DEFAULT 'transient'"),
]


class _Unset:
    """Sentinel for distinguishing 'not provided' from None."""

    __slots__ = ()

    def __repr__(self) -> str:
        return "<UNSET>"


_UNSET = _Unset()

# Regex: match label prefixes like "ErrorPattern", "Reflexion", "SessionSnapshot"
# before the first underscore-digit sequence (e.g., _2603281000).
_LABEL_PREFIX_RE = re.compile(r"^([A-Za-z][\w-]*?)_\d")

# Label prefix → memory_type mapping for inference
_LABEL_PREFIX_TO_TYPE: dict[str, str] = {
    "ErrorPattern": "error-pattern",
    "Reflexion": "reflexion",
    "SessionSnapshot": "session-snapshot",
    "UserPref": "user-preference",
    "UserPreference": "user-preference",
    "EventLog": "event-log",
}


def _infer_memory_type(label: str, tags: list[str] | None) -> str:
    """Infer memory_type from label prefix or tags.

    Priority: label prefix match > tag match > 'general'.
    """
    # Check label prefix patterns
    for prefix, mtype in _LABEL_PREFIX_TO_TYPE.items():
        if label.startswith(prefix + "_") or label == prefix:
            return mtype
    # Check tags for event-log
    if tags and "event-log" in tags:
        return "event-log"
    return "general"


def _extract_label_prefix(label: str) -> str | None:
    """Extract the semantic prefix from a timestamped label.

    Returns the prefix (e.g., 'ErrorPattern' from 'ErrorPattern_2603281000_login')
    or None if the label has no recognized prefix pattern.
    """
    m = _LABEL_PREFIX_RE.match(label)
    return m.group(1) if m else None


def _validate_label(label: str) -> None:
    """Validate label is safe for use."""
    if not label or not label.strip():
        raise ValueError("Label cannot be empty")
    if re.search(r"[/\\]|\.\.", label):
        raise ValueError(f"Label '{label}' contains invalid characters (/, \\, or ..)")
    if label.startswith("."):
        raise ValueError(f"Label '{label}' cannot start with a dot")


def _resolve_block_params(
    existing: "MemoryBlock | None",
    description: str,
    limit: int | None,
    read_only: bool | None,
    project: "str | None | _Unset",
    tags: "list[str] | None | _Unset",
) -> tuple[str, int, bool, "str | None", list[str]]:
    """Resolve block parameters based on existing block or defaults.

    Returns (description, limit, read_only, project, tags).
    """
    if existing:
        resolved_desc = description or existing.description
        resolved_limit = limit if limit is not None else existing.limit
        resolved_ro = read_only if read_only is not None else existing.read_only
        resolved_project: str | None = (
            project if not isinstance(project, _Unset) else existing.project
        )
        resolved_tags: list[str] = (
            tags if not isinstance(tags, _Unset) else existing.tags
        ) or []
    else:
        resolved_desc = description
        resolved_limit = limit if limit is not None else 5000
        resolved_ro = read_only if read_only is not None else False
        resolved_project = project if not isinstance(project, _Unset) else None
        resolved_tags = tags if not isinstance(tags, _Unset) else []
        resolved_tags = resolved_tags or []
    return resolved_desc, resolved_limit, resolved_ro, resolved_project, resolved_tags


# Threshold for filtering stale global blocks in project-scoped recall
_GLOBAL_MIN_IMPORTANCE: float = float(
    os.environ.get("MEMORY_GLOBAL_MIN_IMPORTANCE", "0.3")
)
_GLOBAL_MAX_AGE_DAYS: float = float(
    os.environ.get("MEMORY_GLOBAL_MAX_AGE_DAYS", "30.0")
)


def _filter_stale_globals(
    blocks: list["MemoryBlock"], project: str
) -> list["MemoryBlock"]:
    """Filter out stale low-importance global blocks from project-scoped recall.

    Keeps:
    - All blocks that belong to the specified project
    - Global blocks (project is None) that have importance >= _GLOBAL_MIN_IMPORTANCE
      OR were created/accessed within _GLOBAL_MAX_AGE_DAYS
    Removes:
    - Global blocks that are both low-importance AND old
    """
    now = datetime.now(timezone.utc)
    # Recency factor at the max-age boundary; blocks fresher than this pass
    _max_age_recency = math.exp(-_DECAY_LAMBDA * _GLOBAL_MAX_AGE_DAYS)
    result = []
    for block in blocks:
        # Always keep project-specific blocks
        if block.project == project:
            result.append(block)
            continue
        # For global blocks (project is None), apply freshness/importance filter
        if block.project is None:
            if block.importance >= _GLOBAL_MIN_IMPORTANCE:
                result.append(block)
                continue
            # Check recency: use last_accessed if available
            ref_time = block.last_accessed
            if ref_time:
                try:
                    ref_dt = datetime.fromisoformat(ref_time)
                    if ref_dt.tzinfo is None:
                        ref_dt = ref_dt.replace(tzinfo=timezone.utc)
                    age_days = (now - ref_dt).total_seconds() / 86400.0
                    if age_days <= _GLOBAL_MAX_AGE_DAYS:
                        result.append(block)
                        continue
                except (ValueError, TypeError):
                    # Malformed timestamp — keep block to be safe
                    result.append(block)
                    continue
            else:
                # No last_accessed — use decay_score (computed from created_at
                # by list_with_decay) as a freshness proxy.
                # decay_score = importance * exp(-lambda * age_days)
                # A block within max_age has decay_score >= importance * _max_age_recency
                if block.importance > 0:
                    freshness_ratio = block.decay_score / block.importance
                    if freshness_ratio >= _max_age_recency:
                        result.append(block)
                        continue
                else:
                    # Zero importance — keep to be safe (won't clutter results)
                    result.append(block)
                    continue
            # Block is low-importance, old, and stale — filter it out
            continue
        # Blocks from other projects are already excluded by list_with_decay's
        # project filtering, but just in case:
        # Skip blocks belonging to a different project
    return result


@dataclass
class MemoryBlock:
    label: str
    description: str
    content: str
    scope: str  # "global" or "project"
    project: str | None = None
    limit: int = 5000
    read_only: bool = False
    path: str = ""
    tags: list[str] = field(default_factory=list)
    importance: float = 0.5
    frequency: int = 0
    last_accessed: str | None = None
    archived: bool = False
    decay_score: float = 0.0  # computed, not stored
    related_to: list[dict] = field(default_factory=list)
    memory_type: str = "general"
    durability: str = "transient"


def _row_to_block(row: sqlite3.Row) -> MemoryBlock:
    """Convert a SQLite row to a MemoryBlock."""
    tags_raw = row["tags"] or "[]"
    try:
        tags = json.loads(tags_raw) if isinstance(tags_raw, str) else []
    except (json.JSONDecodeError, ValueError) as e:
        logger.warning("Invalid tags JSON for block %s: %s", row["label"], e)
        tags = []
    # Safely read new columns (may not exist in old schema before migration)
    keys = row.keys()
    importance = row["importance"] if "importance" in keys else 0.5
    frequency = row["frequency"] if "frequency" in keys else 0
    last_accessed = row["last_accessed"] if "last_accessed" in keys else None
    archived = bool(row["archived"]) if "archived" in keys else False
    # Parse related_to JSON (nullable TEXT column)
    related_to_raw = row["related_to"] if "related_to" in keys else None
    related_to: list[dict] = []
    if related_to_raw and isinstance(related_to_raw, str):
        try:
            related_to = json.loads(related_to_raw)
        except (json.JSONDecodeError, ValueError) as e:
            logger.warning("Invalid related_to JSON for block %s: %s", row["label"], e)
    return MemoryBlock(
        label=row["label"],
        description=row["description"] or "",
        content=row["content"],
        scope=row["scope"],
        project=row["project"],
        limit=row["limit"],
        read_only=bool(row["read_only"]),
        tags=tags,
        importance=importance if importance is not None else 0.5,
        frequency=frequency if frequency is not None else 0,
        last_accessed=last_accessed,
        archived=archived,
        related_to=related_to,
        memory_type=row["memory_type"] if "memory_type" in keys else "general",
        durability=row["durability"] if "durability" in keys else "transient",
    )


class MemoryBlockStore:
    def __init__(
        self,
        db_path: str | None = None,
    ) -> None:
        if db_path is not None:
            resolved_db = db_path
        else:
            resolved_db = str(
                Path.home() / ".cache" / "opencode-remem" / "memory.sqlite"
            )

        Path(resolved_db).parent.mkdir(parents=True, exist_ok=True)
        self._conn = sqlite3.connect(resolved_db)
        self._conn.row_factory = sqlite3.Row
        self._conn.execute("PRAGMA journal_mode=WAL")
        self._conn.executescript(_SCHEMA)
        self._migrate_schema()

    def _migrate_schema(self) -> None:
        """Add new columns if they don't exist (migration-safe)."""
        for col_name, col_def in _MIGRATION_COLUMNS:
            try:
                self._conn.execute(
                    f"ALTER TABLE memory_blocks ADD COLUMN {col_name} {col_def}"
                )
            except sqlite3.OperationalError:
                pass  # column already exists
        self._conn.commit()

    def get_block(self, label: str) -> MemoryBlock | None:
        _validate_label(label)
        row = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE label = ?", (label,)
        ).fetchone()
        if row is None:
            return None
        return _row_to_block(row)

    def list_blocks(
        self,
        scope: str = "all",
        project: str | None = None,
        tags: list[str] | None = None,
        include_archived: bool = False,
        include_global: bool = False,
        memory_type: str | None = None,
        exclude_types: list[str] | None = None,
        include_event_logs: bool = False,
        limit: int | None = None,
    ) -> list[MemoryBlock]:
        conditions: list[str] = []
        params: list = []

        if scope != "all":
            conditions.append("scope = ?")
            params.append(scope)

        if project is not None:
            if include_global:
                conditions.append("(project = ? OR project IS NULL)")
                params.append(project)
            else:
                conditions.append("project = ?")
                params.append(project)

        if not include_archived:
            conditions.append("archived = 0")

        # Memory type filtering
        if memory_type is not None:
            conditions.append("memory_type = ?")
            params.append(memory_type)
        elif not include_event_logs:
            # Exclude event-log by default unless explicitly requested
            conditions.append("(memory_type IS NULL OR memory_type != 'event-log')")

        if exclude_types:
            placeholders = ",".join("?" for _ in exclude_types)
            conditions.append(
                f"(memory_type IS NULL OR memory_type NOT IN ({placeholders}))"
            )
            params.extend(exclude_types)

        query = "SELECT * FROM memory_blocks"
        if conditions:
            query += " WHERE " + " AND ".join(conditions)
        query += " ORDER BY label"

        # Apply SQL LIMIT when no post-fetch tag filtering is needed
        if limit is not None and not tags:
            query += " LIMIT ?"
            params.append(limit)

        rows = self._conn.execute(query, params).fetchall()
        blocks = [_row_to_block(r) for r in rows]

        if tags:
            blocks = [b for b in blocks if all(t in b.tags for t in tags)]
            if limit is not None:
                blocks = blocks[:limit]

        return blocks

    def set_block(
        self,
        label: str,
        content: str,
        scope: str = "global",
        project: str | None | _Unset = _UNSET,
        description: str = "",
        limit: int | None = None,
        read_only: bool | None = None,
        tags: list[str] | None | _Unset = _UNSET,
        importance: float | None = None,
        related_to: list[dict] | None | _Unset = _UNSET,
        memory_type: str | None | _Unset = _UNSET,
        durability: str | None | _Unset = _UNSET,
    ) -> MemoryBlock:
        _validate_label(label)
        existing = self.get_block(label)

        if existing and existing.read_only:
            raise ValueError(f"Block '{label}' is read-only and cannot be modified")

        desc, lim, ro, proj, tgs = _resolve_block_params(
            existing,
            description,
            limit,
            read_only,
            project,
            tags,
        )

        # Resolve importance: explicit > existing > default
        if importance is not None:
            resolved_importance = max(0.0, min(1.0, importance))
        elif existing:
            resolved_importance = existing.importance
        else:
            resolved_importance = 0.5

        # Resolve related_to: explicit > existing > default
        if isinstance(related_to, _Unset):
            resolved_related_to = existing.related_to if existing else []
        elif related_to is None:
            resolved_related_to = []
        else:
            resolved_related_to = related_to

        # Resolve memory_type: explicit > existing > infer
        if isinstance(memory_type, _Unset) or memory_type is None:
            if existing and not isinstance(memory_type, _Unset):
                # Explicit None → re-infer
                resolved_memory_type = _infer_memory_type(label, tgs)
            elif existing:
                # _UNSET → preserve existing
                resolved_memory_type = existing.memory_type
            else:
                resolved_memory_type = _infer_memory_type(label, tgs)
        else:
            resolved_memory_type = memory_type

        # Resolve durability: explicit > existing > type-based default
        if isinstance(durability, _Unset) or durability is None:
            if existing and isinstance(durability, _Unset):
                resolved_durability = existing.durability
            elif resolved_memory_type == "analysis":
                resolved_durability = "candidate"
            else:
                resolved_durability = "transient"
        else:
            resolved_durability = durability

        # Analysis-type defaults: stronger importance when not explicitly set
        if resolved_memory_type == "analysis" and importance is None and not existing:
            resolved_importance = 0.7

        # Validate resolved memory_type and durability against allowed constants
        if resolved_memory_type not in MEMORY_TYPES:
            raise ValueError(
                f"Invalid memory_type: '{resolved_memory_type}'. "
                f"Valid values: {', '.join(sorted(MEMORY_TYPES))}"
            )
        if resolved_durability not in DURABILITY_LEVELS:
            raise ValueError(
                f"Invalid durability: '{resolved_durability}'. "
                f"Valid values: {', '.join(sorted(DURABILITY_LEVELS))}"
            )

        now = datetime.now(timezone.utc).isoformat()
        created_at = now
        if existing:
            row = self._conn.execute(
                "SELECT created_at FROM memory_blocks WHERE label = ?", (label,)
            ).fetchone()
            if row and row["created_at"]:
                created_at = row["created_at"]

        block = MemoryBlock(
            label=label,
            description=desc,
            content=content[:lim],
            scope=scope,
            project=proj,
            limit=lim,
            read_only=ro,
            tags=tgs,
            importance=resolved_importance,
            frequency=existing.frequency if existing else 0,
            last_accessed=existing.last_accessed if existing else None,
            archived=existing.archived if existing else False,
            related_to=resolved_related_to,
            memory_type=resolved_memory_type,
            durability=resolved_durability,
        )

        self._conn.execute(
            "INSERT OR REPLACE INTO memory_blocks "
            '(label, content, description, scope, project, tags, "limit", '
            "read_only, created_at, updated_at, importance, frequency, "
            "last_accessed, archived, related_to, memory_type, durability) "
            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            (
                label,
                block.content,
                desc,
                scope,
                proj,
                json.dumps(tgs),
                lim,
                1 if ro else 0,
                created_at,
                now,
                resolved_importance,
                block.frequency,
                block.last_accessed,
                1 if block.archived else 0,
                json.dumps(resolved_related_to) if resolved_related_to else None,
                resolved_memory_type,
                resolved_durability,
            ),
        )
        self._conn.commit()

        # Post-write capacity enforcement (design doc §6.2)
        if not block.archived:
            self.enforce_capacity()

        return block

    def replace_in_block(self, label: str, old_str: str, new_str: str) -> MemoryBlock:
        block = self.get_block(label)
        if block is None:
            raise ValueError(f"Block '{label}' not found")
        if old_str not in block.content:
            raise ValueError(f"String '{old_str}' not found in block '{label}'")

        new_content = block.content.replace(old_str, new_str, 1)
        return self.set_block(
            label=block.label,
            content=new_content,
            scope=block.scope,
            project=block.project,
            description=block.description,
            limit=block.limit,
            read_only=block.read_only,
            tags=block.tags,
        )

    def delete_block(self, label: str) -> bool:
        _validate_label(label)
        block = self.get_block(label)
        if block is None:
            raise ValueError(f"Block '{label}' not found")
        if block.read_only:
            raise ValueError(f"Block '{label}' is read-only and cannot be deleted")
        self._conn.execute("DELETE FROM memory_blocks WHERE label = ?", (label,))
        self._conn.commit()
        return True

    def update_block_meta(
        self,
        label: str,
        scope: str | None = None,
        project: str | None | _Unset = _UNSET,
        description: str | None = None,
        limit: int | None = None,
        tags: list[str] | None | _Unset = _UNSET,
    ) -> MemoryBlock:
        _validate_label(label)
        block = self.get_block(label)
        if block is None:
            raise ValueError(f"Block '{label}' not found")
        if block.read_only:
            raise ValueError(f"Block '{label}' is read-only and cannot be modified")

        new_scope = scope if scope is not None else block.scope
        new_project: str | None = (
            project if not isinstance(project, _Unset) else block.project
        )
        new_description = description if description is not None else block.description
        new_limit = limit if limit is not None else block.limit
        new_tags: list[str] = (
            tags if not isinstance(tags, _Unset) else block.tags
        ) or []

        now = datetime.now(timezone.utc).isoformat()

        self._conn.execute(
            "UPDATE memory_blocks "
            'SET scope=?, project=?, description=?, "limit"=?, tags=?, '
            "content=?, updated_at=? "
            "WHERE label=?",
            (
                new_scope,
                new_project,
                new_description,
                new_limit,
                json.dumps(new_tags),
                block.content[:new_limit],
                now,
                label,
            ),
        )
        self._conn.commit()

        return MemoryBlock(
            label=label,
            description=new_description,
            content=block.content[:new_limit],
            scope=new_scope,
            project=new_project,
            limit=new_limit,
            read_only=block.read_only,
            tags=new_tags,
        )

    # --- Relationship graph methods ---

    def get_related(self, label: str) -> list[dict]:
        """Return 1-hop related blocks: forward refs from label + reverse refs to label.

        Each entry: {"label": ..., "relation": ..., "direction": "outgoing"|"incoming"}
        Raises ValueError if label does not exist.
        """
        _validate_label(label)
        block = self.get_block(label)
        if block is None:
            raise ValueError(f"Block '{label}' not found")

        results: list[dict] = []

        # Forward edges: this block references other blocks
        for rel in block.related_to:
            results.append(
                {
                    "label": rel["label"],
                    "relation": rel["relation"],
                    "direction": "outgoing",
                }
            )

        # Reverse edges: other blocks that reference this label
        rows = self._conn.execute(
            "SELECT label, related_to FROM memory_blocks "
            "WHERE related_to IS NOT NULL AND label != ?",
            (label,),
        ).fetchall()
        for row in rows:
            try:
                rels = json.loads(row["related_to"])
            except (json.JSONDecodeError, TypeError, ValueError):
                continue
            for rel in rels:
                if rel.get("label") == label:
                    results.append(
                        {
                            "label": row["label"],
                            "relation": rel["relation"],
                            "direction": "incoming",
                        }
                    )

        return results

    # Durability ordering for promotion (lower index = lower level)
    _DURABILITY_ORDER: tuple[str, ...] = ("transient", "candidate", "durable")

    def promote_block(self, label: str, durability: str) -> MemoryBlock:
        """Promote a block to an equal or higher durability level.

        Rejects invalid durability values and downgrade attempts.
        """
        _validate_label(label)
        if durability not in DURABILITY_LEVELS:
            raise ValueError(
                f"Invalid durability: '{durability}'. "
                f"Valid values: {', '.join(sorted(DURABILITY_LEVELS))}"
            )
        block = self.get_block(label)
        if block is None:
            raise ValueError(f"Block '{label}' not found")

        current_idx = self._DURABILITY_ORDER.index(block.durability)
        target_idx = self._DURABILITY_ORDER.index(durability)
        if target_idx < current_idx:
            raise ValueError(
                f"Downgrade not allowed: cannot promote from "
                f"'{block.durability}' to '{durability}'"
            )

        self._conn.execute(
            "UPDATE memory_blocks SET durability = ? WHERE label = ?",
            (durability, label),
        )
        self._conn.commit()
        return self.get_block(label)

    def recall_pack(
        self,
        trigger: str,
        project: str | None = None,
        context: str | None = None,
        include_event_logs: bool = False,
        per_section_limit: int = 50,
    ) -> dict[str, list[MemoryBlock]]:
        """Build a structured recall pack for the given trigger.

        Supported triggers: session_start, before_task, before_delegate, on_failure.
        Returns dict of section_name → list of MemoryBlocks.
        Each section is bounded by per_section_limit (default 50).

        When project is specified, blocks are sorted by decay score (highest first)
        and stale low-importance global blocks are filtered out.
        """
        result: dict[str, list[MemoryBlock]] = {}

        # Use decay-aware listing for relevance-based ordering
        kwargs: dict = {
            "scope": "all",
            "project": project,
            "include_global": project is not None,
            "include_event_logs": include_event_logs,
            "limit": per_section_limit,
        }

        def _fetch(memory_type: str) -> list[MemoryBlock]:
            """Fetch blocks with decay-aware ordering and project-aware filtering."""
            blocks = self.list_with_decay(
                memory_type=memory_type,
                **kwargs,
            )
            # When project is specified, filter out stale low-importance global blocks
            if project is not None:
                blocks = _filter_stale_globals(blocks, project)
            return blocks

        if trigger == "session_start":
            result["snapshots"] = _fetch("session-snapshot")
            result["error_patterns"] = _fetch("error-pattern")
            result["preferences"] = _fetch("user-preference")
            result["reflexions"] = _fetch("reflexion")
            result["analyses"] = _fetch("analysis")
            if include_event_logs:
                # Event logs are ephemeral and session-specific;
                # they don't need stale-global filtering
                result["event_logs"] = self.list_with_decay(
                    memory_type="event-log",
                    scope="all",
                    project=project,
                    include_global=project is not None,
                    include_event_logs=True,
                    limit=per_section_limit,
                )
        elif trigger == "before_task":
            result["error_patterns"] = _fetch("error-pattern")
            result["analyses"] = _fetch("analysis")
            result["preferences"] = _fetch("user-preference")
        elif trigger == "before_delegate":
            result["snapshots"] = _fetch("session-snapshot")
            result["error_patterns"] = _fetch("error-pattern")
            result["preferences"] = _fetch("user-preference")
            result["handoffs"] = _fetch("handoff")
            result["analyses"] = _fetch("analysis")
        elif trigger == "on_failure":
            result["error_patterns"] = _fetch("error-pattern")
            result["reflexions"] = _fetch("reflexion")
            result["snapshots"] = _fetch("session-snapshot")
            result["analyses"] = _fetch("analysis")
        return result

    def compact_recall_pack(
        self,
        trigger: str,
        project: str | None = None,
        per_section_limit: int = 10,
        max_content_len: int = 120,
        include_event_logs: bool = False,
    ) -> str:
        """Build a compacted text summary of the recall pack.

        Returns a concise string with section headers, block counts,
        and truncated content — suitable for injection into session context.

        Default per_section_limit is 10 (reduced from recall_pack's 50)
        for a more focused context window.
        """
        pack = self.recall_pack(
            trigger=trigger,
            project=project,
            per_section_limit=per_section_limit,
            include_event_logs=include_event_logs,
        )

        lines: list[str] = [f"# Recall Pack (trigger={trigger})"]

        for section, blocks in pack.items():
            if not blocks:
                continue
            lines.append(f"\n## {section} ({len(blocks)})")
            for b in blocks:
                # Truncate content for compact display
                raw = b.content or ""
                content_preview = raw[:max_content_len]
                if len(raw) > max_content_len:
                    content_preview += "..."
                # Remove newlines for single-line display
                content_preview = content_preview.replace("\n", " ").strip()
                lines.append(
                    f"- **{b.label}** (imp={b.importance:.2f}): {content_preview}"
                )

        if all(len(blocks) == 0 for blocks in pack.values()):
            lines.append("\nNo memory blocks found.")

        return "\n".join(lines)

    def close(self) -> None:
        """Close SQLite connection (idempotent)."""
        if self._conn is not None:
            self._conn.close()
            self._conn = None

    # --- Self-improving memory methods ---

    # Importance auto-escalation thresholds: (frequency_threshold, bump_amount)
    _IMPORTANCE_ESCALATION_THRESHOLDS: tuple[tuple[int, float], ...] = (
        (10, 0.05),
        (25, 0.05),
        (50, 0.05),
    )
    _IMPORTANCE_CAP: float = 0.95

    def _increment_access(self, label: str) -> int:
        """Shared logic: increment frequency + update last_accessed.

        Returns the number of rows affected (0 if label not found).
        """
        now = datetime.now(timezone.utc).isoformat()
        cursor = self._conn.execute(
            "UPDATE memory_blocks SET frequency = frequency + 1, "
            "last_accessed = ? WHERE label = ?",
            (now, label),
        )
        self._conn.commit()
        return cursor.rowcount

    def increment_frequency(self, label: str) -> None:
        """Increment access frequency, update last_accessed, and auto-escalate importance."""
        _validate_label(label)
        self._increment_access(label)
        self._maybe_escalate_importance(label)

    def touch_block(self, label: str) -> None:
        """Lightweight access: increment frequency + update last_accessed.

        No-op if the label does not exist. Does not read full content.
        """
        _validate_label(label)
        if self._increment_access(label) > 0:
            self._maybe_escalate_importance(label)

    def _maybe_escalate_importance(self, label: str) -> None:
        """Auto-bump importance when frequency exactly crosses a threshold.

        Each threshold triggers a bump only when freq == threshold (the crossing moment).
        Importance is capped at _IMPORTANCE_CAP and never lowered.
        """
        row = self._conn.execute(
            "SELECT frequency, importance FROM memory_blocks WHERE label = ?",
            (label,),
        ).fetchone()
        if row is None:
            return
        freq = row["frequency"]
        current = row["importance"] if row["importance"] is not None else 0.5
        for threshold, bump in self._IMPORTANCE_ESCALATION_THRESHOLDS:
            if freq == threshold:
                new_importance = min(current + bump, self._IMPORTANCE_CAP)
                if new_importance > current:
                    self._conn.execute(
                        "UPDATE memory_blocks SET importance = ? WHERE label = ?",
                        (new_importance, label),
                    )
                    self._conn.commit()
                break

    def archive_block(self, label: str) -> None:
        """Set archived=1 and record archived_at timestamp for the given block."""
        _validate_label(label)
        now = datetime.now(timezone.utc).isoformat()
        self._conn.execute(
            "UPDATE memory_blocks SET archived = 1, archived_at = ? WHERE label = ?",
            (now, label),
        )
        self._conn.commit()

    def unarchive_block(self, label: str) -> MemoryBlock | None:
        """Resurrect an archived block: set archived=0, clear archived_at, reset last_accessed.

        Returns the unarchived MemoryBlock, or None if the block does not exist
        or is not currently archived.
        """
        _validate_label(label)
        block = self.get_block(label)
        if block is None:
            return None
        if not block.archived:
            return None

        now = datetime.now(timezone.utc).isoformat()
        self._conn.execute(
            "UPDATE memory_blocks SET archived = 0, archived_at = NULL, "
            "last_accessed = ? WHERE label = ?",
            (now, label),
        )
        self._conn.commit()

        # Return the updated block
        return self.get_block(label)

    def _compute_decay_score(
        self, created_at: str | None, importance: float, decay_lambda: float
    ) -> float:
        """Compute decay_score = importance * exp(-decay_lambda * age_days)."""
        if not created_at:
            return importance
        try:
            created = datetime.fromisoformat(created_at)
            now = datetime.now(timezone.utc)
            # Ensure both are timezone-aware for comparison
            if created.tzinfo is None:
                created = created.replace(tzinfo=timezone.utc)
            age_days = (now - created).total_seconds() / 86400.0
            return importance * math.exp(-decay_lambda * age_days)
        except (ValueError, TypeError):
            return importance

    def get_with_decay(self, label: str, decay_lambda: float = 0.03) -> dict | None:
        """Return block data with computed decay_score, or None if not found."""
        _validate_label(label)
        row = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE label = ?", (label,)
        ).fetchone()
        if row is None:
            return None
        block = _row_to_block(row)
        decay_score = self._compute_decay_score(
            row["created_at"], block.importance, decay_lambda
        )
        return {
            "block": block,
            "decay_score": decay_score,
        }

    def list_with_decay(
        self,
        scope: str = "all",
        project: str | None = None,
        decay_lambda: float = 0.03,
        min_importance: float | None = None,
        include_archived: bool = False,
        tags: list[str] | None = None,
        include_global: bool = False,
        memory_type: str | None = None,
        exclude_types: list[str] | None = None,
        include_event_logs: bool = False,
        limit: int | None = None,
    ) -> list[MemoryBlock]:
        """List blocks with decay scoring, filtering, and sorting."""
        conditions: list[str] = []
        params: list = []

        if scope != "all":
            conditions.append("scope = ?")
            params.append(scope)
        if project is not None:
            if include_global:
                conditions.append("(project = ? OR project IS NULL)")
                params.append(project)
            else:
                conditions.append("project = ?")
                params.append(project)
        if not include_archived:
            conditions.append("archived = 0")
        if min_importance is not None:
            conditions.append("importance >= ?")
            params.append(min_importance)

        # Memory type filtering
        if memory_type is not None:
            conditions.append("memory_type = ?")
            params.append(memory_type)
        elif not include_event_logs:
            conditions.append("(memory_type IS NULL OR memory_type != 'event-log')")

        if exclude_types:
            placeholders = ",".join("?" for _ in exclude_types)
            conditions.append(
                f"(memory_type IS NULL OR memory_type NOT IN ({placeholders}))"
            )
            params.extend(exclude_types)

        query = "SELECT * FROM memory_blocks"
        if conditions:
            query += " WHERE " + " AND ".join(conditions)
        query += " ORDER BY label"

        rows = self._conn.execute(query, params).fetchall()
        blocks: list[MemoryBlock] = []
        for row in rows:
            block = _row_to_block(row)
            block.decay_score = self._compute_decay_score(
                row["created_at"], block.importance, decay_lambda
            )
            blocks.append(block)

        if tags:
            blocks = [b for b in blocks if all(t in b.tags for t in tags)]

        # Sort by decay_score descending
        blocks.sort(key=lambda b: b.decay_score, reverse=True)

        # Apply end-stage slice after Python-side sort
        if limit is not None:
            blocks = blocks[:limit]

        return blocks

    def consolidate(
        self,
        decay_threshold: float = 0.1,
        similarity_threshold: float = 0.8,
        merge_content: bool = True,
    ) -> dict:
        """Archive blocks whose retention score falls below the threshold,
        run similarity-based dedup with optional content merging,
        then enforce capacity limits.

        Uses the full retention score (last_accessed + frequency bonus),
        not just the decay score. Only performs archival — never deletes.

        The similarity-merge step groups active blocks by label prefix,
        compares content within each group, and archives lower-retention
        duplicates when similarity exceeds the threshold.

        When merge_content is True (default), the surviving block's content
        is enriched with unique lines from archived duplicates, and
        ``related_to`` links with relation ``"merged_from"`` are added.
        When False, uses Phase 1 archive-only behavior.
        """
        rows = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE archived = 0"
        ).fetchall()

        archived_count = 0
        for row in rows:
            block = _row_to_block(row)
            if self._is_block_protected(block):
                continue
            retention = self._retention_score_for_row(row, block)
            if retention < decay_threshold:
                self.archive_block(block.label)
                archived_count += 1

        # Similarity-based dedup: archive near-duplicates within prefix groups
        dedup_result = self._dedup_by_similarity(
            similarity_threshold, merge_content=merge_content
        )

        # Enforce capacity limits after all archival steps
        capacity_result = self.enforce_capacity()
        archived_count += capacity_result["archived_count"]

        # Phase 2: purge expired archived blocks past grace period
        purge_result = self.purge_expired()

        return {
            "archived_count": archived_count + dedup_result["archived_count"],
            "total_evaluated": len(rows),
            "decay_threshold": decay_threshold,
            "dedup_archived_count": dedup_result["archived_count"],
            "merge_count": dedup_result["merge_count"],
            "purged_count": purge_result["purged_count"],
        }

    def _dedup_by_similarity(
        self, similarity_threshold: float, *, merge_content: bool = True
    ) -> dict:
        """Archive near-duplicate active blocks within the same label-prefix group.

        When merge_content is True, synthesizes merged content into the surviving
        block before archiving duplicates. When False, uses archive-only behavior.

        Returns dict with archived_count and merge_count.
        """
        rows = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE archived = 0"
        ).fetchall()

        # Build blocks with retention scores, skip protected
        scored_blocks: list[tuple[float, MemoryBlock]] = []
        for row in rows:
            block = _row_to_block(row)
            score = self._retention_score_for_row(row, block)
            scored_blocks.append((score, block))

        # Group by label prefix
        groups: dict[str, list[tuple[float, MemoryBlock]]] = defaultdict(list)
        for score, block in scored_blocks:
            prefix = _extract_label_prefix(block.label)
            if prefix is not None:
                groups[prefix].append((score, block))

        archived_count = 0
        merge_count = 0
        for _prefix, members in groups.items():
            if len(members) < 2:
                continue
            result = self._dedup_group(
                members, similarity_threshold, merge_content=merge_content
            )
            archived_count += result["archived_count"]
            merge_count += result["merge_count"]

        return {"archived_count": archived_count, "merge_count": merge_count}

    def _dedup_group(
        self,
        members: list[tuple[float, MemoryBlock]],
        similarity_threshold: float,
        *,
        merge_content: bool = True,
    ) -> dict:
        """Within a prefix group, archive lower-retention duplicates.

        When merge_content is True, merges unique content from duplicates
        into the survivor and adds ``related_to`` links.

        Returns dict with archived_count and merge_count.
        """
        # Sort by retention descending (highest first = survivor priority)
        members.sort(key=lambda t: t[0], reverse=True)
        archived_labels: set[str] = set()
        archived_count = 0
        merge_count = 0

        for i, (score_i, block_i) in enumerate(members):
            if block_i.label in archived_labels:
                continue
            if self._is_block_protected(block_i):
                continue
            for j in range(i + 1, len(members)):
                score_j, block_j = members[j]
                if block_j.label in archived_labels:
                    continue
                if self._is_block_protected(block_j):
                    continue
                ratio = SequenceMatcher(None, block_i.content, block_j.content).ratio()
                if ratio >= similarity_threshold:
                    if merge_content:
                        try:
                            self._merge_into_survivor(block_i, block_j)
                            merge_count += 1
                        except Exception:
                            logger.warning(
                                "Merge failed for %s into %s; falling back to archive-only",
                                block_j.label,
                                block_i.label,
                            )
                    # Archive the lower-retention duplicate (block_j)
                    self.archive_block(block_j.label)
                    archived_labels.add(block_j.label)
                    archived_count += 1

        return {"archived_count": archived_count, "merge_count": merge_count}

    def _merge_into_survivor(
        self, survivor: MemoryBlock, duplicate: MemoryBlock
    ) -> None:
        """Merge unique content from duplicate into survivor and add related_to link.

        Merging strategy: keep all survivor lines in order, then append
        unique lines from the duplicate that are not already present.
        """
        survivor_lines = survivor.content.split("\n")
        duplicate_lines = duplicate.content.split("\n")

        survivor_line_set = set(survivor_lines)
        new_lines = [ln for ln in duplicate_lines if ln not in survivor_line_set]

        if new_lines:
            merged_content = "\n".join(survivor_lines + new_lines)
        else:
            merged_content = survivor.content

        # Build updated related_to with merged_from link
        existing_related = list(survivor.related_to)
        existing_related.append({"label": duplicate.label, "relation": "merged_from"})

        self.set_block(
            label=survivor.label,
            content=merged_content,
            scope=survivor.scope,
            project=survivor.project,
            description=survivor.description,
            limit=survivor.limit,
            tags=survivor.tags,
            importance=survivor.importance,
            related_to=existing_related,
        )
        # Update in-memory block object for subsequent comparisons
        survivor.content = merged_content
        survivor.related_to = existing_related

    def get_stats(self, scope: str = "all", project: str | None = None) -> dict:
        """Return memory health metrics including capacity info."""
        conditions: list[str] = []
        params: list = []

        if scope != "all":
            conditions.append("scope = ?")
            params.append(scope)
        if project is not None:
            conditions.append("project = ?")
            params.append(project)

        where = ""
        if conditions:
            where = " WHERE " + " AND ".join(conditions)

        total = self._conn.execute(
            f"SELECT COUNT(*) FROM memory_blocks{where}", params
        ).fetchone()[0]

        active = self._conn.execute(
            f"SELECT COUNT(*) FROM memory_blocks{where}"
            + (" AND " if where else " WHERE ")
            + "archived = 0",
            params,
        ).fetchone()[0]

        archived = total - active

        avg_row = self._conn.execute(
            f"SELECT AVG(importance) FROM memory_blocks{where}", params
        ).fetchone()
        avg_importance = avg_row[0] if avg_row[0] is not None else 0.0

        avg_age_row = self._conn.execute(
            f"SELECT AVG(julianday('now') - julianday(created_at)) "
            f"FROM memory_blocks{where}",
            params,
        ).fetchone()
        avg_age = avg_age_row[0] if avg_age_row[0] is not None else 0.0

        # Top patterns by frequency
        top_rows = self._conn.execute(
            f"SELECT label, frequency FROM memory_blocks{where} "
            "ORDER BY frequency DESC LIMIT 5",
            params,
        ).fetchall()
        top_patterns = [
            {"label": r["label"], "frequency": r["frequency"]} for r in top_rows
        ]

        # Capacity info (active blocks only)
        bytes_row = self._conn.execute(
            f"SELECT COALESCE(SUM(LENGTH(content)), 0) FROM memory_blocks{where}"
            + (" AND " if where else " WHERE ")
            + "archived = 0",
            params,
        ).fetchone()
        capacity_bytes_used = bytes_row[0] if bytes_row[0] is not None else 0

        return {
            "total": total,
            "active": active,
            "archived": archived,
            "avg_importance": round(avg_importance, 3),
            "avg_age_days": round(avg_age, 1),
            "top_patterns": top_patterns,
            "capacity_entries_max": MEMORY_MAX_ENTRIES,
            "capacity_entries_used": active,
            "capacity_bytes_max": MEMORY_MAX_BYTES,
            "capacity_bytes_used": capacity_bytes_used,
            "retention_health": self._compute_retention_health(),
            "purge_eligible_count": self._count_purge_eligible(),
        }

    # --- Phase 1: Retention & Capacity ---

    def _compute_retention_health(self) -> dict:
        """Compute retention-health metrics over active blocks."""
        rows = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE archived = 0"
        ).fetchall()
        if not rows:
            return {
                "avg_retention_score": 0.0,
                "min_retention_score": 0.0,
                "max_retention_score": 0.0,
                "at_risk_count": 0,
            }
        scores = []
        for row in rows:
            block = _row_to_block(row)
            scores.append(self._retention_score_for_row(row, block))
        archive_threshold = 0.1
        return {
            "avg_retention_score": round(sum(scores) / len(scores), 4),
            "min_retention_score": round(min(scores), 4),
            "max_retention_score": round(max(scores), 4),
            "at_risk_count": sum(1 for s in scores if s < archive_threshold),
        }

    def _count_purge_eligible(self) -> int:
        """Count archived blocks past grace period that are not protected."""
        cutoff = datetime.now(timezone.utc) - timedelta(days=MEMORY_PURGE_GRACE_DAYS)
        cutoff_iso = cutoff.isoformat()

        rows = self._conn.execute(
            "SELECT * FROM memory_blocks "
            "WHERE archived = 1 AND archived_at IS NOT NULL AND archived_at < ?",
            (cutoff_iso,),
        ).fetchall()

        count = 0
        for row in rows:
            block = _row_to_block(row)
            if not self._is_block_protected(block):
                count += 1
        return count

    def compute_retention_score(self, label: str) -> float:
        """Compute retention score for a block.

        retention = importance * recency_factor + frequency_bonus
        - recency uses last_accessed if present, else created_at
        - frequency bonus is capped at _FREQ_CAP * _FREQ_WEIGHT
        """
        _validate_label(label)
        row = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE label = ?", (label,)
        ).fetchone()
        if row is None:
            raise ValueError(f"Block '{label}' not found")

        block = _row_to_block(row)
        return self._retention_score_for_row(row, block)

    def _retention_score_for_row(self, row: sqlite3.Row, block: MemoryBlock) -> float:
        """Compute retention score from a pre-fetched row and block."""
        # Determine recency reference: last_accessed > created_at
        recency_ref = block.last_accessed or row["created_at"]
        recency_factor = 1.0
        if recency_ref:
            try:
                ref_dt = datetime.fromisoformat(recency_ref)
                now = datetime.now(timezone.utc)
                if ref_dt.tzinfo is None:
                    ref_dt = ref_dt.replace(tzinfo=timezone.utc)
                age_days = max((now - ref_dt).total_seconds() / 86400.0, 0.0)
                recency_factor = math.exp(-_DECAY_LAMBDA * age_days)
            except (ValueError, TypeError):
                pass

        freq_bonus = min(block.frequency / _FREQ_DIVISOR, _FREQ_BONUS_CAP)
        return block.importance * recency_factor + freq_bonus

    def _is_block_protected(self, block: MemoryBlock) -> bool:
        """Return True if block must not be auto-archived."""
        if block.read_only:
            return True
        if block.durability == "durable":
            return True
        return bool(PROTECTED_TAGS & set(block.tags))

    def enforce_capacity(self) -> dict:
        """Archive lowest-retention active blocks until under capacity limits.

        Safety: never archives read_only or protected-tag blocks.
        Returns dict with archived_count.
        """
        active_rows = self._conn.execute(
            "SELECT * FROM memory_blocks WHERE archived = 0"
        ).fetchall()

        active_count = len(active_rows)
        total_bytes = sum(len(r["content"] or "") for r in active_rows)

        over_entries = active_count > MEMORY_MAX_ENTRIES
        over_bytes = total_bytes > MEMORY_MAX_BYTES

        if not over_entries and not over_bytes:
            return {"archived_count": 0}

        # Build scored list of archivable blocks
        scored: list[tuple[float, str]] = []
        for row in active_rows:
            block = _row_to_block(row)
            if self._is_block_protected(block):
                continue
            score = self._retention_score_for_row(row, block)
            scored.append((score, block.label))

        # Sort by retention ascending (lowest first = archive first)
        scored.sort(key=lambda t: t[0])

        archived_count = 0
        for _score, label in scored:
            if active_count <= MEMORY_MAX_ENTRIES and total_bytes <= MEMORY_MAX_BYTES:
                break
            # Fetch content length for byte tracking
            row = self._conn.execute(
                "SELECT content FROM memory_blocks WHERE label = ?", (label,)
            ).fetchone()
            content_len = len(row["content"] or "") if row else 0
            self.archive_block(label)
            archived_count += 1
            active_count -= 1
            total_bytes -= content_len

        return {"archived_count": archived_count}

    def purge_expired(self, grace_days: int | None = None) -> dict:
        """Permanently DELETE archived blocks older than grace_days.

        Safety: never purges read_only or protected-tag blocks.
        Returns dict with purged_count.
        """
        if grace_days is None:
            grace_days = MEMORY_PURGE_GRACE_DAYS

        cutoff = datetime.now(timezone.utc) - timedelta(days=grace_days)
        cutoff_iso = cutoff.isoformat()

        rows = self._conn.execute(
            "SELECT * FROM memory_blocks "
            "WHERE archived = 1 AND archived_at IS NOT NULL AND archived_at < ?",
            (cutoff_iso,),
        ).fetchall()

        purged_count = 0
        for row in rows:
            block = _row_to_block(row)
            if self._is_block_protected(block):
                continue
            self._conn.execute(
                "DELETE FROM memory_blocks WHERE label = ?", (block.label,)
            )
            purged_count += 1

        if purged_count > 0:
            self._conn.commit()

        return {"purged_count": purged_count}
