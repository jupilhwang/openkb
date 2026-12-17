# openkb — Gemini CLI integration

```bash
openkb install --agent gemini
```

Installs:
- `~/.gemini/settings.json` (`mcpServers.openkb`, stdio `openkb serve`)
- `~/.gemini/config/mcp_config.json` (same server entry)
- `~/.gemini/skills/openkb/SKILL.md`
- `~/.gemini/GEMINI.md` instruction snippet
- `~/.gemini/extensions/openkb/` (Gemini extension: `gemini-extension.json`, `GEMINI.md`, `commands/`, `skills/`)

Manual setup: merge `settings.json.example` into `~/.gemini/settings.json`.
