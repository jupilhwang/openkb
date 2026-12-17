# openkb — Codex CLI integration

```bash
openkb install --agent codex
```

Installs:
- `~/.codex/config.toml`: upserts `[mcp_servers.openkb]` with `url = "http://127.0.0.1:7777/mcp"` (stdio `openkb serve` is fallback)
- `~/.codex/skills/openkb/SKILL.md`
- `~/.codex/AGENTS.md`: openkb instruction snippet

Manual setup: copy `config.toml.example` block into `~/.codex/config.toml`, copy `skills/openkb/SKILL.md` to `~/.codex/skills/openkb/SKILL.md`, append `AGENTS.md` to `~/.codex/AGENTS.md`.
