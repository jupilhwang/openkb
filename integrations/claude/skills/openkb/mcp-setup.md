# openkb MCP setup per client

All clients point at the same server binary. stdio remains the default; a shared HTTP daemon is optional.

## Claude Code

`~/.claude/settings.json`:

```json
{
  "mcpServers": {
    "openkb": {
      "command": "/Users/<you>/.cargo/bin/openkb",
      "args": ["serve"]
    }
  }
}
```

Or install the bundled Claude Code plugin (`integrations/claude/`):

```bash
claude plugin marketplace add <path-to-openkb-repo>/integrations/claude
claude plugin install openkb@openkb
```

Plugin includes `.mcp.json`, `skills/openkb/SKILL.md`, `commands/` (`/openkb-search`, `/openkb-recall`, `/openkb-save`). Hooks are not part of the plugin: `openkb install --agent claude` adds `openkb hook` to `~/.claude/settings.json` for SessionStart, UserPromptSubmit, SubagentStart, PostCompact, and SessionEnd.

## Claude Desktop

`~/Library/Application Support/Claude/claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "openkb": { "command": "/Users/<you>/.cargo/bin/openkb", "args": ["serve"] }
  }
}
```

## Codex CLI

`~/.codex/config.toml`:

```toml
[mcp_servers.openkb]
command = "/Users/<you>/.cargo/bin/openkb"
args = ["serve"]
```

Place `skills/openkb/SKILL.md` under `~/.codex/skills/openkb/SKILL.md` and add the instructions snippet to `~/.codex/AGENTS.md`.

## Gemini CLI

`~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "openkb": { "command": "/Users/<you>/.cargo/bin/openkb", "args": ["serve"] }
  }
}
```

Copy `skills/openkb/` to `~/.gemini/skills/openkb/` and add the `GEMINI.md` snippet. The Gemini extension bundle lives in `integrations/gemini/`.

## OpenCode

`~/.config/opencode/opencode.json`:

```json
{
  "mcp": {
    "openkb": {
      "type": "local",
      "command": ["/Users/<you>/.cargo/bin/openkb", "serve"],
      "enabled": true,
      "timeout": 15000
    }
  }
}
```

Copy `skills/openkb/` to `~/.config/opencode/skills/openkb/`. The existing slim plugin hooks (precompact, session recall/snapshot/consolidation) can call the same CLI.

## HTTP daemon mode

```bash
openkb serve --http --daemon --port 7777   # starts background server + pidfile
openkb serve --status
openkb serve --stop
```

HTTP endpoints (JSON): `/health`, `/mcp` (JSON-RPC), `/search`, `/memory/search`, `/resources/add`, `/openkb/search`, `/openkb/query`, `/openkb/get`, `/openkb/add`, `/openkb/list`, `/openkb/memory`, plus `/query` and `/get` aliases.

## One-command installer

```bash
openkb install --agent claude,codex,gemini,opencode --dry-run
openkb install --agent claude,codex,gemini,opencode
```

The installer backs up existing config files, is idempotent, and writes MCP config, the `openkb` skill, instruction snippets, and (for Claude) hooks.
