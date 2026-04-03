# src/remem/indexer.py
import base64
import json
import os
from pathlib import Path

from .chunker import chunk_text, chunk_json
from .types import Document, EXCLUDED_DIRS, INDEXED_EXTENSIONS


_CODE_EXTENSIONS = frozenset(
    {
        ".py",
        ".ts",
        ".tsx",
        ".js",
        ".jsx",
        ".go",
        ".rs",
        ".java",
        ".c",
        ".cpp",
        ".h",
        ".sh",
        ".sql",
        ".tf",
        ".yaml",
        ".yml",
        ".toml",
        ".json",
    }
)

_PROSE_EXTENSIONS = frozenset(
    {
        ".md",
        ".txt",
        ".rst",
        ".html",
        ".css",
        ".xml",
    }
)


def _get_content_type(ext: str) -> str:
    """Determine content_type based on file extension."""
    if ext in _CODE_EXTENSIONS:
        return "code"
    if ext in _PROSE_EXTENSIONS:
        return "prose"
    return ""


def _filter_excluded_dirs(dirs: list[str]) -> None:
    """Filter excluded directories in-place for os.walk."""
    dirs[:] = [d for d in dirs if d not in EXCLUDED_DIRS and not d.startswith(".")]


class FileIndexer:
    def __init__(self, root_path: str, max_chunk_chars: int = 2000):
        self._root = Path(root_path)
        self._max_chunk_chars = max_chunk_chars
        self._cache: list[Document] | None = None

    async def index(self) -> list[Document]:
        if self._cache is not None:
            return self._cache
        self._cache = self.walk_dir(self._root)
        return self._cache

    async def index_additional(self, directory: str) -> list[Document]:
        """Index files from directory, returning only newly added documents."""
        dir_path = Path(directory)
        if not dir_path.exists():
            return []
        if self._cache is None:
            self._cache = []
        existing_ids = {d.id for d in self._cache}
        new_docs: list[Document] = []
        for doc in self.walk_dir(dir_path):
            if doc.id not in existing_ids:
                self._cache.append(doc)
                new_docs.append(doc)
        return new_docs

    async def reindex(self) -> list[Document]:
        self._cache = None
        return await self.index()

    async def update_file(self, file_path: str) -> None:
        p = Path(file_path)
        if p.suffix not in INDEXED_EXTENSIONS:
            return
        if self._cache is None:
            await self.index()
        doc_id = self._generate_id(file_path)
        try:
            content = p.read_text(encoding="utf-8")
            mtime = int(os.path.getmtime(p))
        except (OSError, UnicodeDecodeError):
            return
        # Remove old parent + old chunks
        self._cache = [
            d for d in self._cache if d.id != doc_id and d.parent_id != doc_id
        ]
        parent = Document(id=doc_id, content=content, path=file_path, modified_at=mtime)
        self._cache.append(parent)
        self._cache.extend(self._make_chunks(parent))

    async def remove_file(self, file_path: str) -> None:
        doc_id = self._generate_id(file_path)
        if self._cache is not None:
            self._cache = [
                d for d in self._cache if d.id != doc_id and d.parent_id != doc_id
            ]

    def get_documents(self) -> list[Document]:
        return self._cache or []

    def _generate_id(self, file_path: str) -> str:
        try:
            rel = os.path.relpath(file_path, self._root)
        except ValueError:
            rel = file_path
        return base64.urlsafe_b64encode(rel.encode()).decode().rstrip("=")

    def _make_chunks(self, parent: Document) -> list[Document]:
        """Create chunk documents from a parent if content exceeds max_chunk_chars."""
        if len(parent.content) <= self._max_chunk_chars:
            return []
        chunks = chunk_text(parent.content, max_chars=self._max_chunk_chars)
        return [
            Document(
                id=f"{parent.id}__chunk_{i}",
                content=c.text,
                path=parent.path,
                modified_at=parent.modified_at,
                parent_id=parent.id,
                content_type=parent.content_type,
            )
            for i, c in enumerate(chunks)
        ]

    def _make_json_docs(
        self, file_path: str, doc_id: str, mtime: int
    ) -> list[Document]:
        """Create documents from a JSON file using chunk_json."""
        try:
            content = Path(file_path).read_text(encoding="utf-8")
            data = json.loads(content)
        except (json.JSONDecodeError, UnicodeDecodeError, PermissionError):
            return []
        if not isinstance(data, dict):
            return []
        docs = chunk_json(data, file_path)
        for i, doc in enumerate(docs):
            doc.id = f"{doc_id}__json_{i}"
            doc.modified_at = mtime
            doc.content_type = "code"
        return docs

    def summarize_md_files(self, directory: str) -> list[tuple[str, str, str]]:
        """Scan directory recursively for .md files, extract title + first paragraph.

        Returns list of (relative_path, title, first_paragraph).
        """
        results: list[tuple[str, str, str]] = []
        dir_path = Path(directory)
        if not dir_path.exists():
            return results
        for root, dirs, files in os.walk(dir_path):
            _filter_excluded_dirs(dirs)
            for fname in sorted(files):
                fpath = Path(root) / fname
                if fpath.suffix != ".md":
                    continue
                try:
                    content = fpath.read_text(encoding="utf-8")
                except (UnicodeDecodeError, PermissionError):
                    continue
                title = ""
                first_para = ""
                lines = content.split("\n")
                para_lines: list[str] = []
                found_title = False
                for line in lines:
                    stripped = line.strip()
                    if not found_title and stripped.startswith("#"):
                        title = stripped.lstrip("#").strip()
                        found_title = True
                        continue
                    if found_title and not stripped:
                        if para_lines:
                            break
                        continue
                    if found_title and stripped:
                        para_lines.append(stripped)
                first_para = " ".join(para_lines)[:150]
                if not title:
                    title = fpath.stem
                rel_path = str(fpath.relative_to(dir_path))
                results.append((rel_path, title, first_para))
        return results

    def walk_dir(self, directory: Path) -> list[Document]:
        docs: list[Document] = []
        for root, dirs, files in os.walk(directory):
            _filter_excluded_dirs(dirs)
            for fname in files:
                fpath = Path(root) / fname
                if fpath.suffix in INDEXED_EXTENSIONS:
                    try:
                        mtime = int(os.path.getmtime(fpath))
                        doc_id = self._generate_id(str(fpath))
                        ct = _get_content_type(fpath.suffix)

                        if fpath.suffix == ".json":
                            json_docs = self._make_json_docs(str(fpath), doc_id, mtime)
                            if json_docs:
                                docs.extend(json_docs)
                                continue

                        content = fpath.read_text(encoding="utf-8")
                        parent = Document(
                            id=doc_id,
                            content=content,
                            path=str(fpath),
                            modified_at=mtime,
                            content_type=ct,
                        )
                        docs.append(parent)
                        docs.extend(self._make_chunks(parent))
                    except (OSError, UnicodeDecodeError):
                        continue
        return docs
