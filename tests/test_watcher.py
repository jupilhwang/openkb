# tests/test_watcher.py
import pytest
from pathlib import Path
from remem.watcher import start_watcher, WatcherHandle
from remem.indexer import FileIndexer


@pytest.mark.asyncio
async def test_watcher_starts_and_closes(tmp_path):
    indexer = FileIndexer(str(tmp_path))
    await indexer.index()
    handle = start_watcher(str(tmp_path), indexer)
    assert isinstance(handle, WatcherHandle)
    handle.close()  # should not raise


@pytest.mark.asyncio
async def test_watcher_detects_new_file(tmp_path):
    (tmp_path / "existing.md").write_text("existing")
    indexer = FileIndexer(str(tmp_path))
    await indexer.index()
    import asyncio

    loop = asyncio.get_event_loop()
    handle = start_watcher(str(tmp_path), indexer, loop=loop)
    try:
        new_file = tmp_path / "new.md"
        new_file.write_text("new content")
        await asyncio.sleep(1.5)  # Wait for debounce + watchdog; must not block loop
        docs = indexer.get_documents()
        assert any("new.md" in (d.path or "") for d in docs)
    finally:
        handle.close()
