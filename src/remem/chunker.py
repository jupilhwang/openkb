# src/remem/chunker.py
"""Markdown-aware content chunker for splitting large documents."""

import json as _json
import re
from dataclasses import dataclass

from .types import Document

_HEADING_RE = re.compile(r"^#{1,6}\s", re.MULTILINE)
_Section = tuple[int, str]  # (offset, text)
_IDENTITY_KEYS = {"name", "id", "title", "label"}
_JSON_BATCH_SIZE = 4096


@dataclass
class ChunkResult:
    text: str
    offset: int


def _split_at_headings(content: str) -> list[_Section]:
    matches = list(_HEADING_RE.finditer(content))
    if not matches:
        return []
    sections: list[_Section] = []
    if matches[0].start() > 0:
        pre = content[: matches[0].start()].rstrip("\n")
        if pre:
            sections.append((0, pre))
    for i, m in enumerate(matches):
        end = matches[i + 1].start() if i + 1 < len(matches) else len(content)
        sec = content[m.start() : end].rstrip("\n")
        if sec:
            sections.append((m.start(), sec))
    return sections


def _split_at_paragraphs(content: str, base: int = 0) -> list[_Section]:
    parts, result, pos = re.split(r"\n\n+", content), [], 0
    for part in parts:
        idx = content.index(part, pos)
        if part.strip():
            result.append((base + idx, part.strip()))
        pos = idx + len(part)
    return result


def _hard_split(text: str, mc: int, base: int) -> list[_Section]:
    return [
        (base + i, text[i : i + mc])
        for i in range(0, len(text), mc)
        if text[i : i + mc].strip()
    ]


def _merge(secs: list[_Section], mc: int) -> list[_Section]:
    if not secs:
        return secs
    out: list[_Section] = [secs[0]]
    for off, txt in secs[1:]:
        po, pt = out[-1]
        comb = pt + "\n\n" + txt
        if len(comb) <= mc:
            out[-1] = (po, comb)
        else:
            out.append((off, txt))
    return out


def _break_oversized(secs: list[_Section], mc: int) -> list[_Section]:
    out: list[_Section] = []
    for off, txt in secs:
        if len(txt) <= mc:
            out.append((off, txt))
            continue
        for po, pt in _merge(_split_at_paragraphs(txt, base=off), mc):
            out.append((po, pt)) if len(pt) <= mc else out.extend(
                _hard_split(pt, mc, po)
            )
    return out


def chunk_text(
    content: str,
    max_chars: int = 2000,
    overlap_chars: int = 200,
) -> list[ChunkResult]:
    """Split into chunks using markdown headings, then paragraphs, then hard split."""
    if len(content) <= max_chars:
        return [ChunkResult(text=content, offset=0)]
    secs = _split_at_headings(content) or _split_at_paragraphs(content)
    if len(secs) <= 1:
        secs = _hard_split(content, max_chars, 0)
        if not secs:
            return [ChunkResult(text=content, offset=0)]
    secs = _break_oversized(_merge(secs, max_chars), max_chars)
    chunks: list[ChunkResult] = []
    for i, (off, txt) in enumerate(secs):
        if i > 0 and overlap_chars > 0:
            txt = secs[i - 1][1][-overlap_chars:] + "\n\n" + txt
            txt = txt[:max_chars]
        chunks.append(ChunkResult(text=txt, offset=off))
    return chunks or [ChunkResult(text=content, offset=0)]


def _walk_json(
    data,
    path: str,
    results: list[tuple[str, str]],
    max_depth: int = 50,
    _depth: int = 0,
) -> None:
    """Recursively walk JSON tree, producing (title, content) pairs."""
    if _depth > max_depth:
        serialized = _json.dumps(data, ensure_ascii=False, default=str)
        results.append((path or "root", serialized))
        return
    if isinstance(data, dict):
        identity = ""
        for k in _IDENTITY_KEYS:
            if k in data and isinstance(data[k], (str, int)):
                identity = str(data[k])
                break
        title = f"{path} ({identity})" if identity and path else (identity or path)
        leaf_parts: list[str] = []
        for key, value in data.items():
            child_path = f"{path}.{key}" if path else key
            if isinstance(value, (dict, list)):
                _walk_json(value, child_path, results, max_depth, _depth + 1)
            else:
                leaf_parts.append(f"{key}: {value}")
        if leaf_parts:
            content = "\n".join(leaf_parts)
            results.append((title or path or "root", content))
    elif isinstance(data, list):
        batch: list[str] = []
        batch_size = 0
        for i, item in enumerate(data):
            if isinstance(item, (dict, list)):
                item_str = _json.dumps(item, ensure_ascii=False, default=str)
                if batch_size + len(item_str) > _JSON_BATCH_SIZE and batch:
                    results.append((f"{path}[batch]", "\n".join(batch)))
                    batch = []
                    batch_size = 0
                if isinstance(item, dict):
                    identity = ""
                    for k in _IDENTITY_KEYS:
                        if k in item and isinstance(item[k], (str, int)):
                            identity = str(item[k])
                            break
                    child_path = f"{path}[{identity or i}]"
                    _walk_json(item, child_path, results, max_depth, _depth + 1)
                else:
                    batch.append(item_str)
                    batch_size += len(item_str)
            else:
                batch.append(str(item))
                batch_size += len(str(item))
        if batch:
            results.append((f"{path}[batch]", "\n".join(batch)))


def chunk_json(data: dict, source_path: str) -> list[Document]:
    """Split a JSON object into Document chunks for indexing."""
    if not data:
        return []
    pairs: list[tuple[str, str]] = []
    _walk_json(data, "", pairs)
    return [
        Document(
            id=f"json_{i}",
            content=f"{title}\n{content}",
            path=source_path,
            content_type="code",
        )
        for i, (title, content) in enumerate(pairs)
    ]
