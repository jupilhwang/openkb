# openkb — Claude Code integration

This directory is a Claude Code plugin bundle:

- `.claude-plugin/plugin.json` — plugin metadata
- `.mcp.json` — HTTP MCP server `openkb` (`http://127.0.0.1:7777/mcp`; stdio `openkb serve` is fallback)
- `skills/openkb/SKILL.md` — agent skill (when to call openkb_search/query/get/memory/add)
- `commands/` — `/openkb-search`, `/openkb-recall`, `/openkb-save`
- Hooks — `openkb install` adds `<openkb> hook` to `~/.claude/settings.json` for five events. The command reads the hook JSON on stdin and never blocks the agent:
  - `SessionStart`: prints the recall pack for the current project (git root name).
  - `UserPromptSubmit`: prints the top 3 openkb hits for the prompt. Set `OPENKB_RECALL=0` to turn it off.
  - `SubagentStart`: injects the top 3 hits for the subagent task, read from the parent transcript.
  - `PostCompact` and `SessionEnd`: save the block `Session_<project>_<session8>` (type `session-snapshot`, tags `agent:<name>`, `project:<name>`). It holds the title, the compact summary, recent prompts, and the last reply. Long digit runs and credentials are masked. `SessionEnd` also runs `memory consolidate`.

## Manual install

Copy `skills/openkb/` to `~/.claude/skills/openkb/`, merge `.mcp.json` (`{"type":"http","url":"http://127.0.0.1:7777/mcp"}`) into `~/.claude.json` / `~/.claude/settings.json` (`mcpServers`), append `instructions/openkb.md` to `~/.claude/CLAUDE.md`, copy `.claude-plugin/` and `.mcp.json` to `~/.claude/plugins/openkb/`, and add `openkb hook` as a command hook for the five events above in `~/.claude/settings.json`.

## Automated install

```bash
openkb install --agent claude
```

Backs up existing config files, writes HTTP MCP config/skill/CLAUDE.md snippet/hooks, installs the launchd daemon, and is idempotent.
