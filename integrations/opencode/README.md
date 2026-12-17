# openkb — OpenCode integration

```bash
openkb install --agent opencode
```

Installs:
- `~/.config/opencode/opencode.json`: adds `mcp.openkb` (preserves existing `mcp.openviking` and comments; backed up first)
- `~/.config/opencode/skills/openkb/SKILL.md`

Existing slim plugin hooks (precompact-openkb, session recall/snapshot/consolidation, tool-memory) continue to use the same `openkb` CLI. For a shared HTTP daemon, change `command` to `["openkb", "serve", "--http", "--daemon", "--port", "7777"]` once and clients connect over HTTP (`/mcp` or REST `/openkb/*`).
