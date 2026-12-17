# openkb — Claude Code integration

This directory is a Claude Code plugin bundle:

- `.claude-plugin/plugin.json` — plugin metadata
- `.mcp.json` — MCP server `openkb` (stdio)
- `skills/openkb/SKILL.md` — agent skill (when to call openkb_search/query/get/memory/add)
- `commands/` — `/openkb-search`, `/openkb-recall`, `/openkb-save`
- `hooks/` — SessionStart recall, PreCompact snapshot, SessionEnd consolidate (fail-safe, never blocks)

## Manual install

Copy `skills/openkb/` to `~/.claude/skills/openkb/`, merge `.mcp.json` into `~/.claude/settings.json` (`mcpServers`), append `instructions/openkb.md` to `~/.claude/CLAUDE.md`, and copy `hooks/` to `~/.claude/plugins/openkb/hooks/` (plus `.claude-plugin/` and `.mcp.json` to `~/.claude/plugins/openkb/`).

## Automated install

```bash
openkb install --agent claude
```

Backs up existing config files, writes MCP config/skill/CLAUDE.md snippet/hooks, and is idempotent.
