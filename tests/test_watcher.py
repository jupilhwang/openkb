# tests/test_watcher.py
import os
import pytest
from pathlib import Path
from unittest.mock import AsyncMock, MagicMock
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


@pytest.mark.asyncio
async def test_watcher_update_keeps_indexer_and_hybrid_in_sync_for_parent_and_chunks(
    tmp_path,
):
    """Watcher update should sync parent+chunk lifecycle with hybrid state."""
    from remem.watcher import _Handler

    file_path = tmp_path / "large.md"
    file_path.write_text("# A\n\n" + ("old " * 120))

    indexer = FileIndexer(str(tmp_path), max_chunk_chars=80)
    await indexer.index()
    old_ids = {d.id for d in indexer.get_documents() if d.path == str(file_path)}
    assert len(old_ids) > 1  # parent + chunks

    hybrid = MagicMock()
    hybrid.add_document_async = AsyncMock()
    hybrid.remove_document = MagicMock()
    hybrid.set_documents = MagicMock()

    handler = _Handler(indexer=indexer, loop=None, hybrid_search=hybrid)

    file_path.write_text("# B\n\n" + ("new " * 40))
    await handler._update_all(str(file_path))

    updated_docs = [d for d in indexer.get_documents() if d.path == str(file_path)]
    updated_ids = {d.id for d in updated_docs}

    assert updated_ids
    assert all("old" not in d.content for d in updated_docs)

    removed_ids = old_ids - updated_ids
    assert removed_ids, "expected stale chunk IDs to be removed on update"
    for rid in removed_ids:
        hybrid.remove_document.assert_any_call(rid)

    added_ids = {c.args[0].id for c in hybrid.add_document_async.await_args_list}
    assert added_ids == updated_ids
    hybrid.set_documents.assert_called_once()


@pytest.mark.asyncio
async def test_watcher_delete_removes_parent_and_chunks_from_search_state(tmp_path):
    """Watcher delete should remove all path-bound docs from hybrid state."""
    from remem.watcher import _Handler

    file_path = tmp_path / "to-delete.md"
    file_path.write_text("# Delete\n\n" + ("chunk me " * 120))

    indexer = FileIndexer(str(tmp_path), max_chunk_chars=80)
    await indexer.index()
    all_path_ids = {d.id for d in indexer.get_documents() if d.path == str(file_path)}
    assert len(all_path_ids) > 1

    hybrid = MagicMock()
    hybrid.add_document_async = AsyncMock()
    hybrid.remove_document = MagicMock()
    hybrid.set_documents = MagicMock()

    handler = _Handler(indexer=indexer, loop=None, hybrid_search=hybrid)
    await handler._remove_all(str(file_path))

    assert [d for d in indexer.get_documents() if d.path == str(file_path)] == []
    for rid in all_path_ids:
        hybrid.remove_document.assert_any_call(rid)
    hybrid.set_documents.assert_called_once()


@pytest.mark.asyncio
async def test_watcher_update_reconciles_relative_indexed_path_with_absolute_event(
    tmp_path, monkeypatch
):
    """Update flow must match docs when indexed path is relative but event path is absolute."""
    from remem.watcher import _Handler

    root_name = "rel-root"
    root_abs = tmp_path / root_name
    root_abs.mkdir()
    file_abs = root_abs / "large.md"
    file_abs.write_text("# A\n\n" + ("old " * 120))

    monkeypatch.chdir(tmp_path)
    indexer = FileIndexer(root_name, max_chunk_chars=80)
    await indexer.index()

    old_docs = [d for d in indexer.get_documents() if Path(d.path).name == "large.md"]
    assert old_docs
    assert all(not os.path.isabs(d.path) for d in old_docs)
    old_ids = {d.id for d in old_docs}

    hybrid = MagicMock()
    hybrid.add_document_async = AsyncMock()
    hybrid.remove_document = MagicMock()
    hybrid.set_documents = MagicMock()
    handler = _Handler(indexer=indexer, loop=None, hybrid_search=hybrid)

    file_abs.write_text("# B\n\n" + ("new " * 40))
    await handler._update_all(str(file_abs))

    updated_docs = [
        d
        for d in indexer.get_documents()
        if os.path.realpath(d.path) == os.path.realpath(str(file_abs))
    ]
    updated_ids = {d.id for d in updated_docs}
    removed_ids = old_ids - updated_ids
    assert removed_ids
    for rid in removed_ids:
        hybrid.remove_document.assert_any_call(rid)


@pytest.mark.asyncio
async def test_watcher_delete_reconciles_relative_indexed_path_with_absolute_event(
    tmp_path, monkeypatch
):
    """Delete flow must match docs when indexed path is relative but event path is absolute."""
    from remem.watcher import _Handler

    root_name = "rel-root-del"
    root_abs = tmp_path / root_name
    root_abs.mkdir()
    file_abs = root_abs / "dead.md"
    file_abs.write_text("# Delete\n\n" + ("chunk me " * 120))

    monkeypatch.chdir(tmp_path)
    indexer = FileIndexer(root_name, max_chunk_chars=80)
    await indexer.index()

    tracked_docs = [
        d for d in indexer.get_documents() if Path(d.path).name == "dead.md"
    ]
    assert tracked_docs
    assert all(not os.path.isabs(d.path) for d in tracked_docs)
    tracked_ids = {d.id for d in tracked_docs}

    hybrid = MagicMock()
    hybrid.add_document_async = AsyncMock()
    hybrid.remove_document = MagicMock()
    hybrid.set_documents = MagicMock()
    handler = _Handler(indexer=indexer, loop=None, hybrid_search=hybrid)

    await handler._remove_all(str(file_abs))

    for rid in tracked_ids:
        hybrid.remove_document.assert_any_call(rid)
