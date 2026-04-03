from __future__ import annotations

import re

try:
    import yaml

    _HAS_YAML = True
except ImportError:
    _HAS_YAML = False


def _parse_frontmatter(text: str) -> tuple[dict, str]:
    """Split YAML frontmatter from body. Returns (meta_dict, body).

    Fallback (no PyYAML) handles all scalar types:
    - Lists:    ``tags: [a, b]``   → ``['a', 'b']``
    - Booleans: ``read_only: true`` → ``True``
    - Integers: ``limit: 5000``    → ``5000``
    - Strings:  everything else    → ``str``
    """
    pattern = re.compile(r"^---\s*\n(.*?)\n---\s*\n", re.DOTALL)
    match = pattern.match(text)
    if not match:
        return {}, text

    yaml_block = match.group(1)
    body = text[match.end() :]

    if _HAS_YAML:
        meta = yaml.safe_load(yaml_block) or {}
    else:
        meta = {}
        for line in yaml_block.splitlines():
            kv = line.split(":", 1)
            if len(kv) == 2:
                key = kv[0].strip()
                val = kv[1].strip()
                # List values like "tags: [a, b]"
                if val.startswith("[") and val.endswith("]"):
                    inner = val[1:-1]
                    val = [
                        v.strip().strip("'\"") for v in inner.split(",") if v.strip()
                    ]
                elif val.lower() == "true":
                    val = True
                elif val.lower() == "false":
                    val = False
                else:
                    try:
                        val = int(val)
                    except ValueError:
                        pass
                meta[key] = val

    return meta, body
