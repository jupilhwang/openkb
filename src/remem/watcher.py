# src/remem/watcher.py
import asyncio
import os
from pathlib import Path

from watchdog.events import FileSystemEventHandler
from watchdog.observers import Observer

from .indexer import FileIndexer
from .types import EXCLUDED_DIRS, INDEXED_EXTENSIONS


class WatcherHandle:
    def __init__(self, observer: Observer):
        self._observer = observer

    def close(self) -> None:
        self._observer.stop()
        self._observer.join(timeout=5)


class _Handler(FileSystemEventHandler):
    def __init__(
        self,
        indexer: FileIndexer,
        loop: asyncio.AbstractEventLoop | None,
        hybrid_search=None,
    ):
        self._indexer = indexer
        self._loop = loop
        self._hybrid = hybrid_search

    @staticmethod
    def _normalize_path(path: str) -> str:
        return os.path.normcase(os.path.realpath(path))

    def _docs_for_path(self, path: str):
        target = self._normalize_path(path)
        return [
            d
            for d in self._indexer.get_documents()
            if d.path and self._normalize_path(d.path) == target
        ]

    def _should_index(self, path: str) -> bool:
        p = Path(path)
        if p.suffix not in INDEXED_EXTENSIONS:
            return False
        return not any(
            part in EXCLUDED_DIRS or part.startswith(".") for part in p.parts
        )

    def _dispatch_update(self, path: str) -> None:
        if not self._should_index(path):
            return
        if self._loop and self._loop.is_running():
            if os.path.exists(path):
                asyncio.run_coroutine_threadsafe(self._update_all(path), self._loop)
            else:
                asyncio.run_coroutine_threadsafe(self._remove_all(path), self._loop)

    async def _update_all(self, path: str) -> None:
        """Update indexer AND search indices for a changed file."""
        before_ids = {d.id for d in self._docs_for_path(path)}
        await self._indexer.update_file(path)
        if self._hybrid:
            docs = self._indexer.get_documents()
            after_docs = self._docs_for_path(path)
            after_ids = {d.id for d in after_docs}
            for removed_id in before_ids - after_ids:
                self._hybrid.remove_document(removed_id)
            for doc in after_docs:
                await self._hybrid.add_document_async(doc)
            self._hybrid.set_documents(docs)

    async def _remove_all(self, path: str) -> None:
        """Remove from indexer AND search indices for a deleted file."""
        removed_ids = [d.id for d in self._docs_for_path(path)]
        await self._indexer.remove_file(path)
        if self._hybrid:
            for doc_id in removed_ids:
                self._hybrid.remove_document(doc_id)
            self._hybrid.set_documents(self._indexer.get_documents())

    def on_modified(self, event):
        if not event.is_directory:
            self._dispatch_update(event.src_path)

    def on_created(self, event):
        if not event.is_directory:
            self._dispatch_update(event.src_path)

    def on_deleted(self, event):
        if not event.is_directory:
            if self._loop and self._loop.is_running():
                asyncio.run_coroutine_threadsafe(
                    self._remove_all(event.src_path), self._loop
                )


def start_watcher(
    root_path: str,
    indexer: FileIndexer,
    loop: asyncio.AbstractEventLoop | None = None,
    hybrid_search=None,
) -> WatcherHandle:
    handler = _Handler(indexer, loop, hybrid_search)
    observer = Observer()
    observer.schedule(handler, root_path, recursive=True)
    observer.daemon = True
    observer.start()
    return WatcherHandle(observer)
