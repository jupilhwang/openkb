"""Output formatting for CLI sub-commands."""

from __future__ import annotations

import json


def format_output(
    data: str | dict | list,
    *,
    json_mode: bool = False,
    is_error: bool = False,
) -> str:
    """Format CLI output as text or JSON.

    Text mode: pass-through for strings, YAML-like for dicts/lists.
    JSON mode: wrap in {"status": "ok"|"error", "result": data}.
    """
    if json_mode:
        return _format_json(data, is_error)
    return _format_text(data)


def _format_json(data: str | dict | list, is_error: bool) -> str:
    status = "error" if is_error else "ok"
    return json.dumps({"status": status, "result": data}, ensure_ascii=False)


def _format_text(data: str | dict | list, indent: int = 0) -> str:
    if isinstance(data, str):
        return data
    if isinstance(data, list):
        return "\n".join(_format_text(item, indent) for item in data)
    if isinstance(data, dict):
        return _format_dict(data, indent)
    return str(data)


def _format_dict(data: dict, indent: int = 0) -> str:
    lines: list[str] = []
    prefix = "  " * indent
    for key, value in data.items():
        if isinstance(value, dict):
            lines.append(f"{prefix}{key}:")
            lines.append(_format_dict(value, indent + 1))
        elif isinstance(value, list):
            lines.append(f"{prefix}{key}:")
            for item in value:
                lines.append(f"{prefix}  - {item}")
        else:
            lines.append(f"{prefix}{key}: {value}")
    return "\n".join(lines)
