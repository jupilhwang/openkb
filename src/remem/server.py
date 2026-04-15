# src/remem/server.py
import asyncio
import contextlib
import logging
import os
import sys
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from typing import AsyncIterator

from fastmcp import FastMCP

from .bm25 import BM25Search
from .vector_store import VectorStore
from .fts5 import FTS5Search
from .fuzzy import FuzzyCorrector
from .hybrid import HybridSearch
from .indexer import FileIndexer, derive_freshness_signals
from .memory_blocks import MemoryBlockStore
from .onboarding import (
    scan_project_structure,
    generate_overview_content,
    generate_conventions_content,
)
from .semantic import OllamaEmbeddingClient, SemanticSearch
from .types import Document, HybridResult, SearchResult, SEARCH_EXCLUDED_PATH_PATTERNS
from .watcher import WatcherHandle, start_watcher

logger = logging.getLogger(__name__)


@dataclass
class AppState:
    """Encapsulates all mutable server state for clean lifecycle management."""

    hybrid: HybridSearch | None = None
    bm25: BM25Search | None = None
    documents: dict[str, Document] = field(default_factory=dict)
    watchers: list[WatcherHandle] = field(default_factory=list)
    embedding_client: OllamaEmbeddingClient | None = None
    indexer: FileIndexer | None = None
    search_root: str = ""
    indexing_complete: bool = False
    bm25_ready: bool = False
    memory_hybrid: HybridSearch | None = None


# Singleton state (populated in lifespan, accessed by tool handlers)
_state = AppState()
_memory_store: MemoryBlockStore | None = None

# Module-level vector stores for cleanup in lifespan's finally block
_memory_vector_store: VectorStore | None = None

# Granular locks for concurrent access safety
_index_lock = asyncio.Lock()
_memory_lock = asyncio.Lock()

# Maintenance scheduler (populated in lifespan)
_maintenance_scheduler: "MaintenanceScheduler | None" = None

# Auto-detected project name (set during lifespan initialization)
_project_name: str = ""

# CLI transport configuration (set by __main__.py before mcp.run())
_cli_transport: str | None = None
_cli_host: str | None = None
_cli_port: int | None = None
_cli_additional_roots: list[str] | None = None


def _detect_project_name(search_root: str) -> str:
    """Derive project name from the search root directory basename."""
    return os.path.basename(os.path.abspath(search_root))


class MaintenanceScheduler:
    """Periodically runs memory consolidation and health checks.

    SRP: This class has one responsibility — scheduling and executing
    periodic maintenance on the memory store.
    """

    def __init__(
        self,
        memory_store: MemoryBlockStore,
        interval_minutes: int | None = None,
    ) -> None:
        if interval_minutes is None:
            interval_minutes = int(
                os.environ.get("MEMORY_MAINTENANCE_INTERVAL_MINUTES", "30")
            )
        self._store = memory_store
        self._interval_minutes = interval_minutes
        self._last_run: datetime | None = None
        self._next_run: datetime = datetime.now(timezone.utc)
        self._task: asyncio.Task | None = None
        # Initial delay: min(interval, 5 minutes) to let indexing finish first
        self._initial_delay_seconds = min(interval_minutes, 5) * 60

    @property
    def interval_minutes(self) -> int:
        return self._interval_minutes

    @property
    def last_run(self) -> datetime | None:
        return self._last_run

    @property
    def next_run(self) -> datetime:
        return self._next_run

    @property
    def initial_delay_seconds(self) -> int:
        return self._initial_delay_seconds

    async def run_maintenance(self) -> str:
        """Execute one maintenance cycle: consolidate + health check.

        Returns a summary string. Never raises — logs errors and continues.
        """
        lines: list[str] = []
        try:
            stats = self._store.consolidate()
            lines.append(
                f"Consolidation: {stats['archived_count']} archived, "
                f"{stats['purged_count']} purged, "
                f"{stats.get('merge_count', 0)} merged"
            )
        except Exception as exc:
            logger.error("Maintenance consolidation failed: %s", exc)
            lines.append(f"Consolidation failed: {exc}")

        try:
            health = self._store.get_stats()
            lines.append(
                f"Health: {health['active']}/{health['total']} active, "
                f"capacity {health['capacity_entries_used']}/{health['capacity_entries_max']} entries, "
                f"{health['capacity_bytes_used']}/{health['capacity_bytes_max']} bytes"
            )
        except Exception as exc:
            logger.error("Maintenance health check failed: %s", exc)
            lines.append(f"Health check failed: {exc}")

        now = datetime.now(timezone.utc)
        self._last_run = now
        self._next_run = now + timedelta(minutes=self._interval_minutes)

        summary = " | ".join(lines)
        print(f"[remem] Maintenance: {summary}", file=sys.stderr)
        return summary

    def start(self) -> asyncio.Task:
        """Spawn the background maintenance loop. Returns the task."""
        self._next_run = datetime.now(timezone.utc) + timedelta(
            seconds=self._initial_delay_seconds
        )
        self._task = asyncio.create_task(self._loop())
        return self._task

    async def stop(self) -> None:
        """Cancel the background task gracefully."""
        if self._task is not None and not self._task.done():
            self._task.cancel()
            with contextlib.suppress(asyncio.CancelledError):
                await self._task

    async def _loop(self) -> None:
        """Internal loop: initial delay, then run_maintenance every interval."""
        await asyncio.sleep(self._initial_delay_seconds)
        while True:
            await self.run_maintenance()
            await asyncio.sleep(self._interval_minutes * 60)

    def format_status(self) -> str:
        """Format current scheduler status for display."""
        lines = [_status("🔧", "Maintenance Status", "")]
        if self._last_run:
            lines.append(f"**Last run**: {self._last_run.isoformat()}")
        else:
            lines.append("**Last run**: never")
        lines.append(f"**Next run**: {self._next_run.isoformat()}")
        lines.append(f"**Interval**: {self._interval_minutes} minutes")
        return "\n".join(lines)


def _memory_block_to_doc(block) -> Document:
    """Convert a MemoryBlock to a Document for hybrid search indexing."""
    return Document(
        id=block.label,
        content=f"{block.label}\n{block.description}\n{block.content}",
        path=block.path,
    )


def _seed_default_blocks(store) -> None:
    """Create default memory blocks if they don't exist.

    Note: persona and human blocks are no longer seeded here — they are
    handled by AGENTS.md.  Only a2a_queue is still useful for agent
    communication.
    """
    defaults = [
        {
            "label": "a2a_queue",
            "description": "A2A 에이전트 간 통신 큐",
            "scope": "global",
            "content": "[]",
        },
    ]
    for d in defaults:
        if store.get_block(d["label"]) is None:
            store.set_block(
                label=d["label"],
                content=d["content"],
                scope=d["scope"],
                description=d["description"],
            )


async def _background_index(state: AppState) -> None:
    """Background task: incremental FTS5 indexing + BM25 build + start watchers."""
    if state.indexer is None or state.hybrid is None:
        logger.info("Background indexing skipped: indexer/hybrid not initialized")
        return
    loop = asyncio.get_running_loop()
    docs = state.indexer.get_documents()

    try:
        new, updated, deleted = await loop.run_in_executor(
            None, state.hybrid.index_incremental, docs
        )
        logger.info(
            "Incremental index: %d new, %d updated, %d deleted",
            new,
            updated,
            deleted,
        )

        bm25 = await loop.run_in_executor(None, BM25Search, docs)

        async with _index_lock:
            state.bm25 = bm25
            state.hybrid.set_bm25(bm25)
            state.bm25_ready = True
            logger.info("BM25 index ready")

            state.hybrid.set_documents(docs)

            fuzzy = FuzzyCorrector.from_documents(docs)
            state.hybrid.set_fuzzy(fuzzy)
            logger.info("Fuzzy corrector ready (%d terms)", len(fuzzy._vocab))

            state.documents = {d.id: d for d in docs}
            _restart_watchers(state, loop)

            state.indexing_complete = True
            logger.info("Background indexing complete")
    except Exception as e:
        logger.error("Background indexing failed: %s", e)
        try:
            await _try_reindex(state, loop)
        except Exception as e2:
            logger.error("Fallback re-index also failed: %s", e2)


async def _try_reindex(state: AppState, loop) -> None:
    """Fallback: full re-index when incremental indexing fails."""
    docs = state.indexer.get_documents()
    await loop.run_in_executor(None, state.hybrid.initialize, docs)
    bm25 = await loop.run_in_executor(None, BM25Search, docs)
    async with _index_lock:
        state.bm25 = bm25
        state.hybrid.set_bm25(bm25)
        state.hybrid.set_documents(docs)
        state.hybrid.set_fuzzy(FuzzyCorrector.from_documents(docs))
        state.documents = {d.id: d for d in docs}
        _restart_watchers(state, loop)
        state.bm25_ready = True
        state.indexing_complete = True
    logger.info("Fallback full re-index complete")


def _restart_watchers(state: AppState, loop: asyncio.AbstractEventLoop) -> None:
    """Replace active watchers with fresh ones for current roots."""
    for watcher in state.watchers:
        with contextlib.suppress(Exception):
            watcher.close()
    state.watchers.clear()

    search_root = state.search_root
    if not search_root or state.indexer is None or state.hybrid is None:
        return

    watcher = start_watcher(
        search_root,
        state.indexer,
        loop,
        hybrid_search=state.hybrid,
    )
    state.watchers.append(watcher)

    memory_path = os.path.join(search_root, "docs", "memory")
    if os.path.isdir(memory_path):
        memory_watcher = start_watcher(
            memory_path,
            state.indexer,
            loop,
            hybrid_search=state.hybrid,
        )
        state.watchers.append(memory_watcher)


def _init_document_search(
    db_path: str,
    docs: list[Document],
    embedding_client: OllamaEmbeddingClient,
    embedding_model: str,
    use_reranker: bool,
) -> tuple[HybridSearch, VectorStore]:
    """Create the main document HybridSearch engine."""
    fts5 = FTS5Search(db_path)
    vector_store = VectorStore(model=embedding_model)
    hybrid = HybridSearch(
        fts5=fts5,
        bm25=None,
        semantic=SemanticSearch(docs, embedding_client, store=vector_store),
        use_reranker=use_reranker,
    )
    hybrid.open_only()
    hybrid.set_documents(docs)
    return hybrid, vector_store


def _init_collection_search(
    name: str,
    cache_dir: str,
    documents: list[Document],
    embedding_client: OllamaEmbeddingClient,
    embedding_model: str,
    use_reranker: bool,
) -> tuple[HybridSearch, VectorStore]:
    """Create a HybridSearch engine for the given collection name (e.g. 'memory')."""
    fts5 = FTS5Search(os.path.join(cache_dir, f"{name}-index.sqlite"))
    vector_store = VectorStore(
        db_path=os.path.join(cache_dir, f"{name}-embeddings.sqlite"),
        model=embedding_model,
    )
    semantic = SemanticSearch(documents, embedding_client, store=vector_store)
    bm25 = BM25Search(documents) if documents else None
    hybrid = HybridSearch(
        fts5=fts5,
        bm25=bm25,
        semantic=semantic,
        use_reranker=use_reranker,
    )
    hybrid.open_only()
    hybrid.index_incremental(documents)
    hybrid.set_documents(documents)
    return hybrid, vector_store


def _migrate_old_memory_files(cache_dir: str) -> None:
    """Delete old derivative memory SQLite files (they will be rebuilt).

    Before the consolidation, memory search used three separate files:
      - memory.sqlite (blocks — kept)
      - memory-index.sqlite (FTS5 — derivative, delete)
      - memory-embeddings.sqlite (vectors — derivative, delete)

    Now FTS5 and vector data live inside memory.sqlite directly.
    """
    for old_name in ("memory-index.sqlite", "memory-embeddings.sqlite"):
        for suffix in ("", "-wal", "-shm"):
            file_name = old_name + suffix
            file_path = os.path.join(cache_dir, file_name)
            if os.path.exists(file_path):
                try:
                    os.remove(file_path)
                    logger.info("Migrated: deleted old %s", file_name)
                except OSError as exc:
                    logger.warning("Could not delete old %s: %s", file_name, exc)


def _init_memory_search(
    cache_dir: str,
    memory_docs: list[Document],
    embedding_client: OllamaEmbeddingClient,
    embedding_model: str,
    use_reranker: bool,
) -> tuple[HybridSearch, VectorStore]:
    """Create the memory HybridSearch engine.

    Uses the shared memory.sqlite for FTS5 (prefixed tables) and
    vec_embeddings, avoiding separate memory-index/memory-embeddings files.
    """
    memory_db = os.path.join(cache_dir, "memory.sqlite")
    fts5 = FTS5Search(memory_db, table_prefix="mem_")
    vector_store = VectorStore(db_path=memory_db, model=embedding_model)
    semantic = SemanticSearch(memory_docs, embedding_client, store=vector_store)
    bm25 = BM25Search(memory_docs) if memory_docs else None
    hybrid = HybridSearch(
        fts5=fts5,
        bm25=bm25,
        semantic=semantic,
        use_reranker=use_reranker,
    )
    hybrid.open_only()
    hybrid.index_incremental(memory_docs)
    hybrid.set_documents(memory_docs)
    return hybrid, vector_store


def _migrate_cache_dir(old_path: str, new_path: str) -> None:
    """One-time migration from old cache dir to new. Safe no-op if not needed."""
    import shutil

    old = old_path
    new = new_path
    if os.path.isdir(old) and not os.path.exists(new):
        try:
            os.rename(old, new)
            print(f"[remem] Migrated cache: {old} → {new}", file=sys.stderr)
        except OSError:
            shutil.move(old, new)
            print(
                f"[remem] Migrated cache (cross-device): {old} → {new}", file=sys.stderr
            )
    elif os.path.isdir(old) and os.path.isdir(new):
        print(
            f"[remem] Both old ({old}) and new ({new}) cache dirs exist. "
            f"Using new. Old can be manually removed.",
            file=sys.stderr,
        )


def _load_config() -> tuple[str, str, str, str, bool]:
    """Load configuration from CLI args and environment. Returns (search_root, db_path, embedding_model, base_url, use_reranker).

    Note: Does NOT create the cache directory — that must happen AFTER
    _migrate_cache_dir() runs to preserve existing user data.
    """
    search_root = (
        getattr(sys.modules[__name__], "_cli_search_root", None)
        or os.environ.get("SEARCH_ROOT")
        or os.getcwd()
    )
    db_path = os.environ.get(
        "SEARCH_DB",
        os.path.expanduser("~/.cache/opencode-remem/index.sqlite"),
    )
    embedding_model = (
        getattr(sys.modules[__name__], "_cli_embedding_model", None)
        or os.environ.get("EMBEDDING_MODEL")
        or "bge-m3:latest"
    )
    base_url = os.environ.get("OPENAI_BASE_URL", "http://localhost:11434/v1")
    use_reranker = os.environ.get("SEARCH_RERANKER", "true").lower() == "true"
    return search_root, db_path, embedding_model, base_url, use_reranker


async def _cleanup_resources(
    bg_task: asyncio.Task | None,
    state: AppState,
    vector_store: VectorStore | None,
) -> None:
    """Shut down background tasks and close all search engine resources."""
    if bg_task is not None and not bg_task.done():
        bg_task.cancel()
        with contextlib.suppress(asyncio.CancelledError):
            await bg_task
    for w in state.watchers:
        w.close()
    state.watchers.clear()
    if state.hybrid:
        state.hybrid.close()
    if state.memory_hybrid:
        state.memory_hybrid.close()
    if state.embedding_client:
        await state.embedding_client.aclose()
    if vector_store is not None:
        vector_store.close()
    if _memory_vector_store:
        _memory_vector_store.close()
    if _memory_store is not None:
        _memory_store.close()


async def _scan_and_index(search_root: str) -> list[Document]:
    """Scan files and return documents. Sets _state.indexer and _state.search_root."""
    indexer = FileIndexer(search_root)
    _state.indexer = indexer
    _state.search_root = search_root
    await indexer.index()
    await indexer.index_additional(os.path.join(search_root, "docs", "memory"))
    docs = indexer.get_documents()
    print(
        f"[mcp-search] Indexed {len(docs)} documents from {search_root}",
        file=sys.stderr,
    )
    return docs


async def _cleanup_partial_init(vector_store: VectorStore | None) -> None:
    """Clean up already-created resources when lifespan init fails partway."""
    if _state.hybrid:
        with contextlib.suppress(Exception):
            _state.hybrid.close()
    if _state.memory_hybrid:
        with contextlib.suppress(Exception):
            _state.memory_hybrid.close()
    if _state.embedding_client:
        with contextlib.suppress(Exception):
            await _state.embedding_client.aclose()
    if vector_store:
        with contextlib.suppress(Exception):
            vector_store.close()
    if _memory_vector_store:
        with contextlib.suppress(Exception):
            _memory_vector_store.close()
    if _memory_store is not None:
        with contextlib.suppress(Exception):
            _memory_store.close()


@contextlib.asynccontextmanager
async def lifespan(server: FastMCP) -> AsyncIterator[None]:
    """FastMCP lifespan: initialize search engines on startup, cleanup on shutdown."""
    global \
        _state, \
        _memory_store, \
        _memory_vector_store, \
        _maintenance_scheduler, \
        _project_name
    # Reset module state for a clean startup (prevents stale data if re-entered)
    _state = AppState()
    _memory_store = None
    _memory_vector_store = None
    _maintenance_scheduler = None
    _project_name = ""
    search_root, db_path, embedding_model, base_url, use_reranker = _load_config()
    _project_name = _detect_project_name(search_root)

    # One-time cache directory migration from old name
    _migrate_cache_dir(
        os.path.expanduser("~/.cache/opencode-mcp-memory"),
        os.path.expanduser("~/.cache/opencode-remem"),
    )

    cache_dir_path = os.path.expanduser("~/.cache/opencode-remem")
    os.makedirs(cache_dir_path, exist_ok=True)
    # Ensure db_path parent also exists (may differ if SEARCH_DB is overridden)
    os.makedirs(os.path.dirname(db_path), exist_ok=True)
    _memory_store = MemoryBlockStore(
        db_path=os.path.join(cache_dir_path, "memory.sqlite"),
    )
    _seed_default_blocks(_memory_store)
    docs = await _scan_and_index(search_root)

    ec = OllamaEmbeddingClient(base_url=base_url, model=embedding_model)
    _state.embedding_client = ec
    _state.documents = {d.id: d for d in docs}

    vector_store = None
    try:
        _state.hybrid, vector_store = _init_document_search(
            db_path,
            docs,
            ec,
            embedding_model,
            use_reranker,
        )
    except Exception as e:
        logger.error("Document search init failed — running in degraded mode: %s", e)
        print(
            f"[mcp-search] WARNING: document search unavailable: {e}",
            file=sys.stderr,
        )

    cache_dir = os.path.expanduser("~/.cache/opencode-remem")

    # Migrate old 3-file layout → consolidated memory.sqlite
    _migrate_old_memory_files(cache_dir)

    try:
        memory_docs = [_memory_block_to_doc(b) for b in _memory_store.list_blocks()]
        _state.memory_hybrid, _memory_vector_store = _init_memory_search(
            cache_dir,
            memory_docs,
            ec,
            embedding_model,
            use_reranker,
        )
    except Exception as e:
        logger.error("Memory search init failed — running in degraded mode: %s", e)
        print(
            f"[mcp-search] WARNING: memory search unavailable: {e}",
            file=sys.stderr,
        )

    degraded_parts = []
    if _state.hybrid is None:
        degraded_parts.append("documents")
    if _state.memory_hybrid is None:
        degraded_parts.append("memory")

    if degraded_parts:
        print(
            f"[mcp-search] Server ready (DEGRADED — unavailable: {', '.join(degraded_parts)})",
            file=sys.stderr,
        )
    else:
        print(
            f"[mcp-search] Server ready (reranker={'on' if use_reranker else 'off'})",
            file=sys.stderr,
        )

    bg_task = None
    if _state.hybrid is not None:
        bg_task = asyncio.create_task(_background_index(_state))

    # Index additional search roots (when multiple --search-root paths provided)
    if (
        _cli_additional_roots
        and _state.indexer is not None
        and _state.hybrid is not None
    ):
        for extra_root in _cli_additional_roots:
            try:
                new_docs = await _state.indexer.index_additional(extra_root)
                await _update_search_engines(
                    _state, _state.indexer, _state.hybrid, new_docs, extra_root
                )
                print(
                    f"[mcp-search] Indexed additional root: {extra_root}",
                    file=sys.stderr,
                )
            except Exception as e:
                logger.error("Failed to index additional root %s: %s", extra_root, e)

    # Start maintenance scheduler for periodic consolidation
    maintenance_task = None
    if _memory_store is not None:
        _maintenance_scheduler = MaintenanceScheduler(memory_store=_memory_store)
        maintenance_task = _maintenance_scheduler.start()

    try:
        yield
    finally:
        if _maintenance_scheduler is not None:
            await _maintenance_scheduler.stop()
        await _cleanup_resources(bg_task, _state, vector_store)


# Create server with lifespan
mcp = FastMCP("memory", lifespan=lifespan)


def create_mcp_server() -> FastMCP:
    return mcp


def _status(emoji: str, action: str, summary: str) -> str:
    """Generate a standardized status line."""
    return f"{emoji} {action}: {summary}"


def _preview(text: str, max_chars: int = 200) -> str:
    """Truncate text for preview display."""
    if len(text) > max_chars:
        return text[:max_chars] + "..."
    return text


def _format_related_to(related_to: list[dict]) -> str:
    """Format related_to list as a comma-separated string."""
    return ", ".join(f"{r['label']} ({r['relation']})" for r in related_to)


def _format_memory_block(block) -> str:
    """Format a MemoryBlock for structured display."""
    chars_used = len(block.content)
    ro_flag = " [read-only]" if block.read_only else ""
    lines = [f"### {block.label} [{block.scope}]{ro_flag}"]
    if block.description:
        lines.append(f"**Description**: {block.description}")
    if block.tags:
        lines.append(f"**Tags**: {', '.join(block.tags)}")
    if block.related_to:
        lines.append(f"**Related**: {_format_related_to(block.related_to)}")
    lines.append(f"**Size**: {chars_used}/{block.limit} chars")
    lines.append(f"\n> {_preview(block.content)}")
    return "\n".join(lines)


def _format_memory_block_with_decay(block) -> str:
    """Format a MemoryBlock with decay_score for decay-aware display."""
    chars_used = len(block.content)
    ro_flag = " [read-only]" if block.read_only else ""
    lines = [f"### {block.label} [{block.scope}]{ro_flag}"]
    if block.description:
        lines.append(f"**Description**: {block.description}")
    if block.tags:
        lines.append(f"**Tags**: {', '.join(block.tags)}")
    if block.related_to:
        lines.append(f"**Related**: {_format_related_to(block.related_to)}")
    lines.append(f"**Size**: {chars_used}/{block.limit} chars")
    lines.append(f"**Decay Score**: {block.decay_score:.4f}")
    lines.append(f"\n> {_preview(block.content)}")
    return "\n".join(lines)


def _get_block_created_at(label: str) -> str | None:
    """Retrieve created_at timestamp for a memory block from the store."""
    if _memory_store is None:
        return None
    row = _memory_store._conn.execute(
        "SELECT created_at FROM memory_blocks WHERE label = ?", (label,)
    ).fetchone()
    return row["created_at"] if row else None


def _apply_decay_scoring(matched: list) -> None:
    """Compute decay_score for each block in-place and sort by decay_score descending.

    Uses last_accessed for recency when available, falling back to created_at.
    This is consistent with _retention_score_for_row in memory_blocks.py.
    """
    import math
    from datetime import datetime, timezone

    now = datetime.now(timezone.utc)
    for b in matched:
        # Prefer last_accessed (recency signal) over created_at
        recency_ref = b.last_accessed or _get_block_created_at(b.label)
        age_days = 0.0
        if recency_ref:
            try:
                ref_dt = datetime.fromisoformat(recency_ref)
                if ref_dt.tzinfo is None:
                    ref_dt = ref_dt.replace(tzinfo=timezone.utc)
                age_days = max((now - ref_dt).total_seconds() / 86400.0, 0.0)
            except (ValueError, TypeError):
                pass
        b.decay_score = b.importance * math.exp(-0.03 * age_days)
    matched.sort(key=lambda b: b.decay_score, reverse=True)


def _format_matched_blocks(matched: list, decay_aware: bool) -> str:
    """Format a list of matched memory blocks, with optional decay info."""
    lines = [
        _format_memory_block_with_decay(b) if decay_aware else _format_memory_block(b)
        for b in matched
    ]
    return "\n\n".join(lines)


def _format_results(results: list[SearchResult], documents: dict[str, Document]) -> str:
    if not results:
        return "No results found."
    lines = []
    for i, r in enumerate(results, 1):
        doc = documents.get(r.id)
        preview = _preview(doc.content) if doc else ""
        path = doc.path if doc else ""
        lines.append(
            f"### Result {i} (score: {r.score:.4f})\n**Path**: {path}\n\n> {preview}"
        )
    return "\n\n".join(lines)


def _sync_state_documents_from_indexer() -> None:
    """Best-effort sync of state.documents from the live indexer cache."""
    if _state.indexer is None:
        return
    docs = _state.indexer.get_documents()
    if not isinstance(docs, list):
        return
    _state.documents = {d.id: d for d in docs}


def _format_hybrid_results(
    results: list[HybridResult], documents: dict[str, Document]
) -> str:
    if not results:
        return "No results found."
    lines = []
    for i, r in enumerate(results, 1):
        doc = documents.get(r.id)
        preview = _preview(doc.content) if doc else ""
        path = doc.path if doc else ""
        scores = (
            f"bm25={r.bm25_score:.4f} fts5={r.fts5_score:.4f} "
            f"sem={r.semantic_score:.4f}"
        )
        if r.rerank_score > 0:
            scores += f" rerank={r.rerank_score:.4f}"
        snippet_line = ""
        if r.snippet:
            snippet_line = f"\n**Snippet**: {r.snippet}"
        lines.append(
            f"### Result {i} (score: {r.score:.4f})\n"
            f"**Path**: {path}\n"
            f"**Scores**: {scores}{snippet_line}\n\n"
            f"> {preview}"
        )
    return "\n\n".join(lines)


def _document_signals(doc: Document | None) -> tuple[str, str]:
    if doc is None:
        return "recent", "review"
    bucket = doc.freshness_bucket
    retention = doc.retention_signal
    if bucket and retention:
        return bucket, retention
    return derive_freshness_signals(doc.modified_at, doc.indexed_at or None)


def _format_hybrid_summary_results(
    results: list[HybridResult], documents: dict[str, Document]
) -> str:
    """Summary-first formatter for default documents search output."""
    if not results:
        return "No results found."
    lines: list[str] = []
    for i, r in enumerate(results, 1):
        doc = documents.get(r.id)
        snippet = r.snippet or (doc.content if doc else "")
        path = doc.path if doc else ""
        freshness_bucket, retention_signal = _document_signals(doc)
        lines.append(
            f"### Result {i} (score: {r.score:.4f})\n"
            f"**Path**: {path}\n"
            f"**Doc ID**: {r.id}\n"
            f"**Freshness**: {freshness_bucket}\n"
            f"**Retention**: {retention_signal}\n"
            f"**Snippet**: {_preview(snippet)}\n"
            f'**Raw**: `search(doc_id="{r.id}")`'
        )
    return "\n\n".join(lines)


@mcp.tool()
async def search(
    query: str = "",
    collection: str = "documents",
    mode: str = "hybrid",
    limit: int = 5,
    doc_id: str | None = None,
    # Self-improving memory parameters:
    tags: list[str] | None = None,
    min_importance: float | None = None,
    max_age_days: int | None = None,
    decay_aware: bool = False,
    # Project-aware parameters:
    path_excludes: list[str] | None = None,
    project: str | None = None,
) -> str:
    """Unified search across documents and memory collections.

    - Set doc_id to retrieve a specific document by ID.
    - collection: 'documents' (default), 'memory', or 'all'
    - mode: 'hybrid' (default), 'bm25', or 'semantic' (only for documents collection)
    """
    _sync_state_documents_from_indexer()
    if doc_id is not None:
        doc = _state.documents.get(doc_id)
        if doc is None:
            return _status("❌", "Error", f"document not found: {doc_id}")
        path_info = f"\n**Path**: {doc.path}" if doc.path else ""
        parent_info = f"\n**Parent**: {doc.parent_id}" if doc.parent_id else ""
        return f"### {doc.id}{path_info}{parent_info}\n\n{doc.content}"

    handlers = {
        "documents": _search_documents,
        "memory": _search_memory,
        "all": _search_all,
    }
    handler = handlers.get(collection)
    if handler is None:
        return _status(
            "❌",
            "Error",
            f"invalid collection: '{collection}'. Use 'documents', 'memory', or 'all'",
        )
    limit = min(limit, 100)
    return await handler(
        query=query,
        mode=mode,
        limit=limit,
        tags=tags,
        min_importance=min_importance,
        max_age_days=max_age_days,
        decay_aware=decay_aware,
        path_excludes=path_excludes,
        project=project,
    )


def _matches_path_exclude(path: str, excludes: list[str]) -> bool:
    """Return True if path matches any of the exclude patterns."""
    return any(pattern in path for pattern in excludes)


def _filter_results_by_path(
    results: list,
    documents: dict[str, Document],
    excludes: list[str],
) -> list:
    """Remove results whose document path matches any exclude pattern."""
    if not excludes:
        return results
    return [
        r
        for r in results
        if not _matches_path_exclude(
            (documents.get(r.id) or Document(id="", content="")).path,
            excludes,
        )
    ]


async def _search_documents(*, query, mode, limit, path_excludes=None, **kwargs) -> str:
    _sync_state_documents_from_indexer()
    effective_excludes = (
        path_excludes if path_excludes is not None else SEARCH_EXCLUDED_PATH_PATTERNS
    )
    if mode == "bm25":
        if not _state.bm25_ready or _state.bm25 is None:
            return _status(
                "⏳",
                "BM25 index building",
                "please try again in a few seconds, or use search_hybrid which works with cached FTS5 data",
            )
        results = _state.bm25.search(query, limit)
        results = _filter_results_by_path(results, _state.documents, effective_excludes)
        return _format_results(results, _state.documents)
    elif mode == "semantic":
        if _state.hybrid is None:
            return _status("❌", "Error", "index not ready")
        results = await _state.hybrid._semantic.search(query, limit)
        results = _filter_results_by_path(results, _state.documents, effective_excludes)
        return _format_results(results, _state.documents)
    else:
        if _state.hybrid is None:
            return _status("❌", "Error", "index not ready")
        results = await _state.hybrid.search(query, limit)
        results = _filter_results_by_path(results, _state.documents, effective_excludes)
        output = _format_hybrid_summary_results(results, _state.documents)
        if not _state.bm25_ready:
            output = (
                _status("ℹ️", "BM25 still building", "using FTS5+semantic only")
                + "\n\n"
                + output
            )
        return output


async def _search_memory(
    *,
    query,
    limit,
    tags=None,
    min_importance=None,
    max_age_days=None,
    decay_aware=False,
    project=None,
    include_event_logs=False,
    **kwargs,
) -> str:
    if _state.memory_hybrid is None:
        return "Memory search not ready"
    if _memory_store is None:
        return "Memory store not ready"
    search_limit = limit * 3
    results = await _state.memory_hybrid.search(query, search_limit)
    if project is not None:
        blocks = _memory_store.list_blocks(
            scope="all",
            project=project,
            include_global=True,
            include_event_logs=include_event_logs,
        )
    else:
        blocks = _memory_store.list_blocks(
            scope="all",
            include_event_logs=include_event_logs,
        )
    label_to_block = {b.label: b for b in blocks}
    matched = [label_to_block[r.id] for r in results if r.id in label_to_block]
    # Apply tag filtering
    if tags:
        matched = [b for b in matched if all(t in b.tags for t in tags)]
    # Apply importance filtering
    if min_importance is not None:
        matched = [b for b in matched if b.importance >= min_importance]
    # Apply age filtering
    if max_age_days is not None:
        from datetime import datetime, timezone

        now = datetime.now(timezone.utc)
        filtered = []
        for b in matched:
            if b.last_accessed:
                try:
                    accessed = datetime.fromisoformat(b.last_accessed)
                    if accessed.tzinfo is None:
                        accessed = accessed.replace(tzinfo=timezone.utc)
                    age_days = (now - accessed).total_seconds() / 86400.0
                    if age_days <= max_age_days:
                        filtered.append(b)
                except (ValueError, TypeError):
                    filtered.append(b)
            else:
                filtered.append(b)
        matched = filtered
    # Apply decay-aware scoring and re-sort
    if decay_aware:
        _apply_decay_scoring(matched)
    matched = matched[:limit]
    if not matched:
        return _status("ℹ️", "No results", f"no memory blocks matching '{query}'")
    # Track access frequency for matched blocks
    for block in matched:
        _memory_store.increment_frequency(block.label)
    return _format_matched_blocks(matched, decay_aware)


def _truncate_results(text: str, limit: int) -> str:
    """Truncate merged search results to at most *limit* entries (each marked by ``### ``)."""
    count = 0
    kept: list[str] = []
    for line in text.split("\n"):
        if line.startswith("### "):
            count += 1
            if count > limit:
                break
        kept.append(line)
    while kept and not kept[-1].strip():
        kept.pop()
    return "\n".join(kept)


async def _search_all(*, query, limit, **kwargs) -> str:
    """Search across all collections (documents + memory) and merge results."""
    sections: list[str] = []
    warnings: list[str] = []
    per_limit = max(limit // 2, 2)

    # Documents
    try:
        doc_result = await _search_documents(
            query=query,
            mode="hybrid",
            limit=per_limit,
            path_excludes=kwargs.get("path_excludes"),
        )
        if (
            doc_result
            and "No results" not in doc_result
            and "not ready" not in doc_result.lower()
        ):
            sections.append(f"## Documents\n\n{doc_result}")
    except Exception as e:
        warnings.append(f"⚠️ Documents search failed: {e}")

    # Memory
    try:
        memory_result = await _search_memory(
            query=query,
            mode="hybrid",
            limit=per_limit,
            project=kwargs.get("project"),
        )
        if (
            memory_result
            and "No results" not in memory_result
            and "not ready" not in memory_result.lower()
        ):
            sections.append(f"## Memory\n\n{memory_result}")
    except Exception as e:
        warnings.append(f"⚠️ Memory search failed: {e}")

    if not sections and not warnings:
        return _status(
            "ℹ️", "No results", f"no results found across all collections for '{query}'"
        )

    parts: list[str] = []
    if warnings:
        parts.append("\n".join(warnings))
    if sections:
        merged = "\n\n---\n\n".join(sections)
        merged = _truncate_results(merged, limit)
        parts.append(merged)

    return "\n\n".join(parts)


async def _update_search_engines(
    state: AppState,
    indexer: FileIndexer,
    hybrid: HybridSearch,
    new_docs: list[Document],
    path: str,
) -> int:
    """Index new docs into BM25 and hybrid search, start a watcher. Returns total doc count."""
    del new_docs  # Reconcile from full index snapshot for correctness.

    previous_ids = set(state.documents.keys())
    all_docs = indexer.get_documents()
    current_ids = {d.id for d in all_docs}
    state.documents = {d.id: d for d in all_docs}
    bm25 = BM25Search(all_docs)
    state.bm25 = bm25
    hybrid.set_bm25(bm25)
    hybrid.set_documents(all_docs)
    hybrid.set_fuzzy(FuzzyCorrector.from_documents(all_docs))
    for deleted_id in previous_ids - current_ids:
        hybrid.remove_document(deleted_id)
    for doc in all_docs:
        await hybrid.add_document_async(doc)

    loop = asyncio.get_running_loop()
    watcher = start_watcher(path, indexer, loop, hybrid_search=hybrid)
    state.watchers.append(watcher)
    return len(all_docs)


def _create_docs_index_block(
    store: MemoryBlockStore,
    path: str,
    project: str | None,
    summaries: list[tuple[str, str, str]],
) -> str:
    """Create a docs-index memory block from md summaries. Returns the block label."""
    label = f"{project}-docs-index" if project else "docs-index"
    lines = [f"# Docs Index ({len(summaries)} files)", f"Source: `{path}`", ""]
    for rel_path, title, para in summaries:
        desc = f": {para}" if para else ""
        lines.append(f"- **{rel_path}** — {title}{desc}")
    content = "\n".join(lines)

    store.set_block(
        label=label,
        content=content,
        scope="project" if project else "global",
        project=project,
        description=f"Auto-generated docs index from {path}",
        limit=10000,
    )
    return label


def _remove_docs_index_block(store: MemoryBlockStore, project: str | None) -> None:
    """Delete derived docs-index block when source markdown set is empty."""
    label = f"{project}-docs-index" if project else "docs-index"
    with contextlib.suppress(ValueError):
        store.delete_block(label)


def _format_index_result(
    path: str,
    indexed_total: int,
    summaries: list[tuple[str, str, str]],
    label: str | None = None,
) -> str:
    """Format the result message for index_directory."""
    if summaries and label:
        return (
            _status("✅", "Indexed", f"directory '{path}'") + "\n"
            f"**Search**: {indexed_total} total documents in index\n"
            f"**Watcher**: started for live updates\n"
            f"**Docs index**: {len(summaries)} .md files → memory block '{label}'"
        )
    return (
        _status("✅", "Indexed", f"directory '{path}'") + "\n"
        f"**Search**: files added to index\n"
        f"**Watcher**: started\n"
        f"**Docs index**: no .md files found"
    )


@mcp.tool()
async def memory(
    action: str,
    label: str | None = None,
    content: str | None = None,
    scope: str = "all",
    project: str | None = None,
    description: str | None = None,
    limit: int | None = None,
    tags: list[str] | None = None,
    query: str | None = None,
    old_str: str | None = None,
    new_str: str | None = None,
    clear_project: bool = False,
    # Self-improving memory parameters:
    importance: float | None = None,
    decay_aware: bool = True,
    min_importance: float | None = None,
    include_archived: bool = False,
    # Relationship graph:
    related_to: list[dict] | None = None,
    # Dual-purpose memory parameters:
    memory_type: str | None = None,
    durability: str | None = None,
    include_event_logs: bool = False,
    # Recall parameters:
    trigger: str | None = None,
    # Kept for backwards-compat (ignored — 'log' action is removed):
    title: str | None = None,
    body: str | None = None,
) -> str:
    """Unified memory block operations: get, set, delete, list, search, update, replace, consolidate, stats, related, unarchive, recall, handoff, distill, promote.

    Note: 'log' action has been removed — use 'set' with tags=['event-log'] instead.
    """
    handlers = {
        "get": _memory_get,
        "set": _memory_set,
        "delete": _memory_delete,
        "list": _memory_list,
        "search": _memory_search,
        "update": _memory_update,
        "replace": _memory_replace,
        "log": _memory_log,
        "consolidate": _memory_consolidate,
        "stats": _memory_stats,
        "related": _memory_related,
        "unarchive": _memory_unarchive,
        "recall": _memory_recall,
        "handoff": _memory_handoff,
        "distill": _memory_distill,
        "promote": _memory_promote,
    }
    handler = handlers.get(action)
    if handler is None:
        return _status(
            "❌",
            "Error",
            f"invalid action: '{action}'. Use 'get', 'set', 'delete', 'list', "
            f"'search', 'update', 'replace', 'consolidate', 'stats', 'related', "
            f"'unarchive', 'recall', 'handoff', 'distill', or 'promote'",
        )
    return await handler(
        label=label,
        content=content,
        scope=scope,
        project=project,
        description=description,
        limit=limit,
        tags=tags,
        query=query,
        old_str=old_str,
        new_str=new_str,
        clear_project=clear_project,
        importance=importance,
        decay_aware=decay_aware,
        min_importance=min_importance,
        include_archived=include_archived,
        related_to=related_to,
        memory_type=memory_type,
        durability=durability,
        include_event_logs=include_event_logs,
        trigger=trigger,
        title=title,
        body=body,
    )


async def _memory_get(*, label, **kwargs) -> str:
    if not label:
        return _status("❌", "Error", "label is required for 'get' action")
    if _memory_store is None:
        return "Memory store not ready"
    block = _memory_store.get_block(label)
    if block is None:
        return _status("❌", "Error", f"memory block not found: '{label}'")
    # Track access frequency
    _memory_store.increment_frequency(label)
    ro_flag = " [read-only]" if block.read_only else ""
    lines = [f"### {block.label} [{block.scope}]{ro_flag}"]
    if block.archived:
        lines.append(
            "⚠️ **This block is archived.** "
            "Use `memory(action='unarchive', label='{}')` to restore it.".format(
                block.label
            )
        )
    if block.description:
        lines.append(f"**Description**: {block.description}")
    if block.tags:
        lines.append(f"**Tags**: {', '.join(block.tags)}")
    if block.related_to:
        lines.append(f"**Related**: {_format_related_to(block.related_to)}")
    lines.append(f"**Size**: {len(block.content)}/{block.limit} chars")
    lines.append("")
    lines.append(block.content or "(empty)")
    return "\n".join(lines)


async def _memory_set(
    *,
    label,
    content,
    scope,
    project,
    description,
    limit,
    tags,
    importance=None,
    related_to=None,
    memory_type=None,
    durability=None,
    **kwargs,
) -> str:
    if not label:
        return _status("❌", "Error", "label is required for 'set' action")
    if not content:
        return _status("❌", "Error", "content is required for 'set' action")
    if _memory_store is None:
        return "Memory store not ready"
    effective_scope = "global" if scope == "all" else scope
    async with _memory_lock:
        try:
            from remem.memory_blocks import _UNSET

            block = _memory_store.set_block(
                label,
                content,
                scope=effective_scope,
                project=project if project is not None else _UNSET,
                description=description if description is not None else "",
                limit=limit,
                tags=tags if tags is not None else _UNSET,
                importance=importance,
                related_to=related_to if related_to is not None else _UNSET,
                memory_type=memory_type if memory_type is not None else _UNSET,
                durability=durability if durability is not None else _UNSET,
            )
            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(block.label)
                doc = _memory_block_to_doc(block)
                await _state.memory_hybrid.add_document_async(doc)
            proj_info = f", project={block.project}" if block.project else ""
            return _status(
                "✅",
                "Saved",
                f"memory block '{block.label}' ({len(block.content)}/{block.limit} chars, scope={block.scope}{proj_info})",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_delete(*, label, **kwargs) -> str:
    if not label:
        return _status("❌", "Error", "label is required for 'delete' action")
    if _memory_store is None:
        return "Memory store not ready"
    async with _memory_lock:
        try:
            _memory_store.delete_block(label)
            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(label)
            return _status("✅", "Deleted", f"memory block '{label}'")
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_list(
    *,
    scope,
    project,
    tags,
    decay_aware=False,
    min_importance=None,
    include_archived=False,
    include_event_logs=False,
    memory_type=None,
    **kwargs,
) -> str:
    if _memory_store is None:
        return "Memory store not ready"
    use_decay = decay_aware or min_importance is not None or include_archived
    if use_decay:
        blocks = _memory_store.list_with_decay(
            scope=scope,
            project=project,
            min_importance=min_importance,
            include_archived=include_archived,
            tags=tags,
            include_event_logs=include_event_logs,
            memory_type=memory_type,
            include_global=project is not None,
        )
    else:
        blocks = _memory_store.list_blocks(
            scope=scope,
            project=project,
            tags=tags,
            include_event_logs=include_event_logs,
            memory_type=memory_type,
            include_global=project is not None,
        )
    if not blocks:
        filter_info = f"scope={scope}"
        if project:
            filter_info += f", project={project}"
        if tags:
            filter_info += f", tags={tags}"
        return _status("ℹ️", "No memory blocks found", filter_info)
    lines = [_format_memory_block(b) for b in blocks]
    return "\n\n".join(lines)


async def _memory_search(
    *,
    query,
    limit,
    scope,
    tags,
    min_importance=None,
    decay_aware=False,
    project=None,
    include_event_logs=False,
    **kwargs,
) -> str:
    if not query:
        return _status("❌", "Error", "query is required for 'search' action")
    if _state.memory_hybrid is None:
        return "Memory search not ready"
    if _memory_store is None:
        return "Memory store not ready"
    effective_limit = limit if limit is not None else 5
    effective_limit = min(effective_limit, 100)
    search_limit = effective_limit * 3
    results = await _state.memory_hybrid.search(query, search_limit)
    if project is not None:
        blocks = _memory_store.list_blocks(
            scope=scope,
            project=project,
            include_global=True,
            include_event_logs=include_event_logs,
        )
    else:
        blocks = _memory_store.list_blocks(
            scope=scope,
            include_event_logs=include_event_logs,
        )
    label_to_block = {b.label: b for b in blocks}
    matched = [label_to_block[r.id] for r in results if r.id in label_to_block]
    if tags:
        matched = [b for b in matched if all(t in b.tags for t in tags)]
    # Apply importance filtering
    if min_importance is not None:
        matched = [b for b in matched if b.importance >= min_importance]
    # Apply decay-aware scoring and re-sort
    if decay_aware:
        _apply_decay_scoring(matched)
    matched = matched[:effective_limit]
    if not matched:
        return _status("ℹ️", "No results", f"no memory blocks matching '{query}'")
    # Track access frequency for matched blocks (same as search(collection="memory"))
    for block in matched:
        _memory_store.increment_frequency(block.label)
    return _format_matched_blocks(matched, decay_aware)


async def _memory_update(
    *,
    label,
    content,
    scope,
    project,
    description,
    limit,
    tags,
    clear_project,
    related_to=None,
    **kwargs,
) -> str:
    if not label:
        return _status("❌", "Error", "label is required for 'update' action")
    if _memory_store is None:
        return "Memory store not ready"
    async with _memory_lock:
        try:
            from remem.memory_blocks import _UNSET

            # If content is provided, append it to existing block content
            if content:
                existing = _memory_store.get_block(label)
                if existing is None:
                    return _status("❌", "Error", f"memory block not found: '{label}'")
                new_content = existing.content + content
                block = _memory_store.set_block(
                    label=label,
                    content=new_content,
                    scope=scope if scope and scope != "all" else existing.scope,
                    project=(
                        None
                        if clear_project
                        else (project if project is not None else _UNSET)
                    ),
                    description=(
                        description if description is not None else existing.description
                    ),
                    limit=limit if limit is not None else existing.limit,
                    tags=tags if tags is not None else _UNSET,
                    related_to=related_to if related_to is not None else _UNSET,
                )
            else:
                # Metadata-only update
                kw: dict = {"label": label}
                if scope is not None and scope != "all":
                    kw["scope"] = scope
                if description is not None:
                    kw["description"] = description
                if limit is not None:
                    kw["limit"] = limit
                if tags is not None:
                    kw["tags"] = tags
                if clear_project:
                    kw["project"] = None
                elif project is not None:
                    kw["project"] = project

                block = _memory_store.update_block_meta(**kw)

            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(block.label)
                doc = _memory_block_to_doc(block)
                await _state.memory_hybrid.add_document_async(doc)
            proj_info = f", project={block.project}" if block.project else ""
            return _status(
                "✅",
                "Updated",
                f"memory block '{block.label}' (scope={block.scope}{proj_info}, {len(block.content)}/{block.limit} chars)",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_replace(*, label, old_str, new_str, **kwargs) -> str:
    if not label:
        return _status("❌", "Error", "label is required for 'replace' action")
    if not old_str:
        return _status("❌", "Error", "old_str is required for 'replace' action")
    if not new_str:
        return _status("❌", "Error", "new_str is required for 'replace' action")
    if _memory_store is None:
        return "Memory store not ready"
    async with _memory_lock:
        try:
            block = _memory_store.replace_in_block(label, old_str, new_str)
            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(block.label)
                doc = _memory_block_to_doc(block)
                await _state.memory_hybrid.add_document_async(doc)
            return _status(
                "✅",
                "Updated",
                f"memory block '{block.label}' ({len(block.content)}/{block.limit} chars)",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_recall(
    *, trigger=None, query=None, project=None, include_event_logs=False, **kwargs
) -> str:
    """Execute a recall pack and return formatted results."""
    if _memory_store is None:
        return "Memory store not ready"
    valid_triggers = {"session_start", "before_task", "before_delegate", "on_failure"}
    # Resolve trigger: explicit trigger > query (only if valid trigger) > error
    if trigger is not None:
        effective_trigger = trigger
    elif query is not None and query in valid_triggers:
        effective_trigger = query
    elif query is not None:
        # query is arbitrary text, not a valid trigger name
        return _status(
            "❌",
            "Error",
            f"invalid recall query: '{query}' is not a valid trigger. "
            f"Use trigger= with one of: {', '.join(sorted(valid_triggers))}",
        )
    else:
        # Neither trigger nor query provided
        return _status(
            "❌",
            "Error",
            f"trigger is required for 'recall' action. "
            f"Valid triggers: {', '.join(sorted(valid_triggers))}",
        )
    if effective_trigger not in valid_triggers:
        return _status(
            "❌",
            "Error",
            f"invalid trigger: '{effective_trigger}'. Use: {', '.join(sorted(valid_triggers))}",
        )
    # Use compact recall for concise, relevance-ordered output
    compact_output = _memory_store.compact_recall_pack(
        trigger=effective_trigger,
        project=project,
        include_event_logs=include_event_logs,
    )
    return (
        _status("📦", "Recall Pack", f"trigger={effective_trigger}")
        + "\n"
        + compact_output
    )


async def _memory_handoff(
    *,
    label=None,
    content=None,
    related_to=None,
    project=None,
    tags=None,
    importance=None,
    **kwargs,
) -> str:
    """Create a handoff memory block for agent-to-agent communication."""
    if not label:
        return _status("❌", "Error", "label is required for 'handoff' action")
    if not content:
        return _status("❌", "Error", "content is required for 'handoff' action")
    if _memory_store is None:
        return "Memory store not ready"
    from remem.memory_blocks import _UNSET

    async with _memory_lock:
        try:
            block = _memory_store.set_block(
                label,
                content,
                scope="global",
                project=project if project is not None else _UNSET,
                tags=tags if tags is not None else ["handoff"],
                importance=importance if importance is not None else 0.6,
                related_to=related_to if related_to is not None else _UNSET,
                memory_type="handoff",
                durability="transient",
            )
            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(block.label)
                doc = _memory_block_to_doc(block)
                await _state.memory_hybrid.add_document_async(doc)
            return _status(
                "✅",
                "Handoff saved",
                f"'{block.label}' (type=handoff, {len(block.content)} chars)",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_distill(
    *,
    label=None,
    content=None,
    related_to=None,
    project=None,
    tags=None,
    importance=None,
    **kwargs,
) -> str:
    """Store a durable/candidate reusable analysis block."""
    if not label:
        return _status("❌", "Error", "label is required for 'distill' action")
    if not content:
        return _status("❌", "Error", "content is required for 'distill' action")
    if _memory_store is None:
        return "Memory store not ready"
    from remem.memory_blocks import _UNSET

    async with _memory_lock:
        try:
            block = _memory_store.set_block(
                label,
                content,
                scope="global",
                project=project if project is not None else _UNSET,
                tags=tags if tags is not None else ["analysis"],
                importance=importance if importance is not None else 0.7,
                related_to=related_to if related_to is not None else _UNSET,
                memory_type="analysis",
                durability="candidate",
            )
            if _state.memory_hybrid:
                _state.memory_hybrid.remove_document(block.label)
                doc = _memory_block_to_doc(block)
                await _state.memory_hybrid.add_document_async(doc)
            return _status(
                "✅",
                "Distilled",
                f"'{block.label}' (type=analysis, durability={block.durability}, {len(block.content)} chars)",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_promote(*, label=None, content=None, **kwargs) -> str:
    """Manually promote a block's durability level."""
    if not label:
        return _status("❌", "Error", "label is required for 'promote' action")
    if _memory_store is None:
        return "Memory store not ready"
    # content param repurposed as durability value
    durability = content or "durable"
    valid = {"transient", "candidate", "durable"}
    if durability not in valid:
        return _status(
            "❌",
            "Error",
            f"invalid durability: '{durability}'. Use: {', '.join(sorted(valid))}",
        )
    async with _memory_lock:
        try:
            block = _memory_store.promote_block(label, durability)
            return _status(
                "✅",
                "Promoted",
                f"'{block.label}' → durability={block.durability}",
            )
        except ValueError as e:
            return _status("❌", "Error", str(e))


async def _memory_log(**kwargs) -> str:
    """Reject the 'log' action — it has been removed.

    The former ``memory(action='log')`` created mutable memory blocks
    pretending to be append-only audit entries.  Since mutable blocks
    can be overwritten or deleted, this was never audit-safe.

    Use ``memory(action='set')`` directly instead — it is honest about
    the mutability of the resulting block.
    """
    return _status(
        "❌",
        "Removed",
        "memory(action='log') has been removed because mutable memory blocks "
        "are not audit-safe. Use memory(action='set') with appropriate tags "
        "instead (e.g. tags=['event-log', 'pdca']).",
    )


async def _memory_consolidate(*, scope="all", project=None, **kwargs) -> str:
    """Run consolidation on memory blocks."""
    if _memory_store is None:
        return "Memory store not ready"
    async with _memory_lock:
        stats = _memory_store.consolidate()
        lines = [
            _status("✅", "Consolidation complete", ""),
            f"**Evaluated**: {stats['total_evaluated']} blocks",
            f"**Archived**: {stats['archived_count']} blocks",
            f"**Dedup archived**: {stats['dedup_archived_count']} blocks",
            f"**Merged**: {stats.get('merge_count', 0)} blocks",
            f"**Purged**: {stats['purged_count']} blocks",
            f"**Decay threshold**: {stats['decay_threshold']}",
        ]
        return "\n".join(lines)


async def _memory_stats(*, scope="all", project=None, **kwargs) -> str:
    """Return memory health metrics including capacity and retention info."""
    if _memory_store is None:
        return "Memory store not ready"
    stats = _memory_store.get_stats(scope=scope, project=project)
    lines = [
        _status("📊", "Memory Stats", ""),
        f"**Total**: {stats['total']} blocks",
        f"**Active**: {stats['active']} blocks",
        f"**Archived**: {stats['archived']} blocks",
        f"**Avg importance**: {stats['avg_importance']}",
        f"**Avg age**: {stats['avg_age_days']} days",
        f"**Capacity entries**: {stats['capacity_entries_used']}/{stats['capacity_entries_max']}",
        f"**Capacity bytes**: {stats['capacity_bytes_used']}/{stats['capacity_bytes_max']}",
    ]
    health = stats.get("retention_health")
    if health:
        lines.append(
            f"**Retention health**: avg={health['avg_retention_score']}, "
            f"min={health['min_retention_score']}, "
            f"max={health['max_retention_score']}, "
            f"at_risk={health['at_risk_count']}"
        )
    purge_eligible = stats.get("purge_eligible_count", 0)
    lines.append(f"**Purge eligible**: {purge_eligible} blocks")
    if stats.get("top_patterns"):
        lines.append("**Top patterns**:")
        for p in stats["top_patterns"]:
            lines.append(f"  - {p['label']} (freq={p['frequency']})")
    return "\n".join(lines)


async def _memory_related(*, label, **kwargs) -> str:
    """Return 1-hop related blocks (forward + reverse references)."""
    if not label:
        return _status("❌", "Error", "label is required for 'related' action")
    if _memory_store is None:
        return "Memory store not ready"
    try:
        related = _memory_store.get_related(label)
    except ValueError as e:
        return _status("❌", "Error", str(e))
    if not related:
        return _status("ℹ️", "No related blocks", f"'{label}' has no relationships")
    lines = [f"### Related to '{label}' ({len(related)} connections)"]
    for r in related:
        direction = "→" if r["direction"] == "outgoing" else "←"
        lines.append(f"- {direction} **{r['label']}** ({r['relation']})")
    return "\n".join(lines)


async def _memory_unarchive(*, label, **kwargs) -> str:
    """Resurrect an archived memory block."""
    if not label:
        return _status("❌", "Error", "label is required for 'unarchive' action")
    if _memory_store is None:
        return "Memory store not ready"
    async with _memory_lock:
        block = _memory_store.unarchive_block(label)
        if block is None:
            # Determine why: not found or not archived
            existing = _memory_store.get_block(label)
            if existing is None:
                return _status("❌", "Error", f"memory block not found: '{label}'")
            return _status(
                "ℹ️", "Already active", f"memory block '{label}' is not archived"
            )
        if _state.memory_hybrid:
            _state.memory_hybrid.remove_document(block.label)
            doc = _memory_block_to_doc(block)
            await _state.memory_hybrid.add_document_async(doc)
        return _status(
            "✅",
            "Unarchived",
            f"memory block '{block.label}' restored (last_accessed reset)",
        )


def _is_path_allowed(path: str) -> bool:
    """Check if a path is within allowed directories for indexing."""
    resolved = os.path.realpath(os.path.expanduser(path))
    search_root = (
        os.path.realpath(_state.search_root)
        if _state.search_root
        else os.path.realpath(os.getcwd())
    )
    home = os.path.expanduser("~")
    allowed_roots = [
        search_root,
        os.path.join(home, "works"),
        os.path.join(home, "projects"),
        os.path.join(home, "Documents"),
    ]
    return any(
        resolved == root or resolved.startswith(root + os.sep) for root in allowed_roots
    )


@mcp.tool()
async def system(
    action: str,
    path: str | None = None,
    project: str | None = None,
) -> str:
    """System operations: index a directory, run project onboarding, check onboarding status, trigger maintenance, or show status."""
    handlers = {
        "index": _system_index,
        "onboarding": _system_onboarding,
        "check_onboarding": _system_check_onboarding,
        "maintenance": _system_maintenance,
        "status": _system_status,
    }
    handler = handlers.get(action)
    if handler is None:
        return _status(
            "❌",
            "Error",
            f"invalid action: '{action}'. Use 'index', 'onboarding', 'check_onboarding', 'maintenance', or 'status'",
        )
    return await handler(path=path, project=project)


async def _system_index(*, path, project) -> str:
    if not path:
        return _status("❌", "Error", "path is required for 'index' action")
    if _state.hybrid is None:
        return _status("❌", "Error", "search index not ready")
    if not _state.indexing_complete:
        return _status(
            "⏳",
            "Indexing",
            "initial indexing still in progress, please try again shortly",
        )
    if _memory_store is None:
        return _status("❌", "Error", "memory store not ready")
    if not _is_path_allowed(path):
        return _status(
            "❌",
            "index",
            f"Path '{path}' is outside allowed directories. "
            "Allowed: search_root and ~/works, ~/projects, ~/Documents",
        )
    if not os.path.isdir(path):
        return _status("❌", "Error", f"directory not found: {path}")
    if _state.indexer is None:
        return _status("❌", "Error", "indexer not ready")
    async with _index_lock:
        new_docs = await _state.indexer.index_additional(path)
        indexed_total = await _update_search_engines(
            _state,
            _state.indexer,
            _state.hybrid,
            new_docs,
            path,
        )
        summaries = _state.indexer.summarize_md_files(path)
        label = None
        if summaries:
            label = _create_docs_index_block(
                _memory_store,
                path,
                project,
                summaries,
            )
        else:
            _remove_docs_index_block(_memory_store, project)
        return _format_index_result(path, indexed_total, summaries, label)


async def _system_onboarding(*, project, **kwargs) -> str:
    if _memory_store is None:
        return _status("❌", "Error", "memory store not ready")
    root = _state.search_root
    if not root:
        return _status("❌", "Error", "search root not configured")
    info = scan_project_structure(root)
    overview_content = generate_overview_content(info)
    conventions_content = generate_conventions_content(info)
    tags = ["onboarding", "project"]
    async with _memory_lock:
        _memory_store.set_block(
            label="project-overview",
            content=overview_content,
            scope="project",
            project=_project_name or None,
            description="Auto-generated project overview from onboarding scan",
            tags=tags,
        )
        _memory_store.set_block(
            label="project-conventions",
            content=conventions_content,
            scope="project",
            project=_project_name or None,
            description="Auto-generated project conventions from onboarding scan",
            tags=tags,
        )
    return (
        _status("✅", "Onboarding complete", f"project '{root}'") + "\n"
        f"**Created memory blocks**:\n"
        f"- `project-overview`: {info['type']} project, "
        f"{len(info['key_dirs'])} key dirs, {sum(info['file_counts'].values())} files indexed\n"
        f"- `project-conventions`: {len(info['build_commands'])} build commands, "
        f"{len(info['config_files'])} config files detected"
    )


async def _system_check_onboarding(**kwargs) -> str:
    if _memory_store is None:
        return _status("❌", "Error", "memory store not ready")
    block = _memory_store.get_block("project-overview")
    if block is not None:
        return _status("✅", "Onboarding complete", "project-overview block exists")
    return _status("ℹ️", "Onboarding not performed yet", "run 'onboarding' to set up")


async def _system_maintenance(**kwargs) -> str:
    """Trigger manual maintenance run."""
    if _maintenance_scheduler is None:
        return _status("❌", "Error", "maintenance scheduler not ready")
    summary = await _maintenance_scheduler.run_maintenance()
    return _status("✅", "Maintenance complete", summary)


async def _system_status(**kwargs) -> str:
    """Show maintenance scheduler status and project info."""
    if _maintenance_scheduler is None:
        return _status("❌", "Error", "maintenance scheduler not ready")
    status_text = _maintenance_scheduler.format_status()
    if _project_name:
        status_text += f"\n**Project**: {_project_name}"
    return status_text


if __name__ == "__main__":
    # mcp.run() manages its own event loop — do NOT wrap in asyncio.run()
    transport = _cli_transport or "stdio"
    kwargs: dict = {}
    if transport != "stdio":
        kwargs["host"] = _cli_host or "127.0.0.1"
        kwargs["port"] = _cli_port or 3927
    mcp.run(transport=transport, **kwargs)
