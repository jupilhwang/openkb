# openkb MCP setup per client (HTTP daemon)

openkb uses one shared local Streamable HTTP MCP daemon:

- URL: `http://127.0.0.1:7777/mcp`
- Daemon: `openkb serve --http --daemon --port 7777` (managed by macOS launchd `com.openkb.serve`, KeepAlive + RunAtLoad)
- Health: `GET http://127.0.0.1:7777/health`

Install/reload the daemon:

```bash
openkb daemon install        # writes ~/Library/LaunchAgents/com.openkb.serve.plist and loads it
openkb daemon status
openkb daemon restart
openkb daemon uninstall
```

stdio `openkb serve` remains only as a fallback (single client, no shared daemon).

## OpenCode

`~/.config/opencode/opencode.json`:

```json
{
  "mcp": {
    "openkb": {
      "type": "remote",
      "url": "http://127.0.0.1:7777/mcp",
      "enabled": true,
      "timeout": 15000
    }
  }
}
```

Copy `skills/openkb/` to `~/.config/opencode/skills/openkb/`. Existing slim plugin hooks call the same `openkb` CLI.

## Claude Code

User scope `~/.claude.json` (or `~/.claude/settings.json`) `mcpServers`:

```json
{
  "mcpServers": {
    "openkb": {
      "type": "http",
      "url": "http://127.0.0.1:7777/mcp"
    }
  }
}
```

The bundled Claude Code plugin (`integrations/claude/`) ships the same remote `.mcp.json`, `skills/openkb/SKILL.md`, and `/openkb-*` commands. `openkb install --agent claude` adds the `openkb hook` command to `~/.claude/settings.json` for SessionStart, UserPromptSubmit, SubagentStart, PostCompact, and SessionEnd (fail-safe, never blocks). Copy the skill to `~/.claude/skills/openkb/` and add the instructions snippet to `~/.claude/CLAUDE.md`.

## Codex CLI

`~/.codex/config.toml` (equivalent to `codex mcp add openkb --url http://127.0.0.1:7777/mcp`):

```toml
[mcp_servers.openkb]
url = "http://127.0.0.1:7777/mcp"
```

Place `skills/openkb/SKILL.md` at `~/.codex/skills/openkb/SKILL.md` and add the instructions snippet to `~/.codex/AGENTS.md`.

## Gemini CLI

`~/.gemini/settings.json` (and `~/.gemini/config/mcp_config.json`):

```json
{
  "mcpServers": {
    "openkb": {
      "httpUrl": "http://127.0.0.1:7777/mcp"
    }
  }
}
```

Copy `skills/openkb/` to `~/.gemini/skills/openkb/`, add the `GEMINI.md` snippet, and use the extension bundle in `integrations/gemini/` (`~/.gemini/extensions/openkb/`).

## Streamable HTTP protocol notes

`POST /mcp` accepts JSON-RPC single or batch requests:

- `Accept: application/json` -> JSON response; `Accept: text/event-stream` -> SSE (`event: message` + `data: <json>`); both accepted.
- `initialize` returns `Mcp-Session-Id`; subsequent requests may send it (unknown session -> 404). `DELETE /mcp` terminates a session (204).
- `protocolVersion` negotiation supports `2024-11-05`, `2025-03-26`, `2025-06-18`.
- `GET /mcp` returns 405 (no server-initiated SSE stream).
- `initialize` and `tools/list` respond immediately; indexing/embedding backfill runs in background under a single leader lock.

## HTTP endpoints

- `GET /health`
- `POST /mcp` (MCP JSON-RPC), `DELETE /mcp` (session end), `GET /mcp` (405)
- `POST /openkb/search`, `/openkb/query`, `/openkb/get`, `/openkb/add`, `/openkb/list`, `/openkb/memory`, plus `/query`, `/get`
- Legacy REST: `POST /search`, `/memory/search`, `/resources/add`

## Installer

```bash
openkb install --agent claude,codex,gemini,opencode --dry-run
openkb install --agent all
```

Backs up existing configs (`.bak-openkb-<ts>`), is idempotent, writes HTTP remote configs + skills/hooks, and installs/loads the launchd daemon (skip with `--no-daemon`).
