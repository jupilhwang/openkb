# openkb — OpenCode integration

```bash
openkb install --agent opencode
```

Installs:
- MCP server `mcp.openkb` as an HTTP remote (`type: remote`, `url: http://127.0.0.1:7777/mcp`). It goes into `~/.config/opencode/opencode.jsonc` when that file exists (OpenCode writes there too), otherwise `opencode.json`. Comments and other MCP entries are kept, and the file is backed up first.
- `~/.config/opencode/skills/openkb/SKILL.md`
- `~/.config/opencode/plugins/openkb.js`: the same recall and session snapshots as the Claude Code hooks. It calls `openkb hook --agent opencode`, and every failure is silent:
  - First model request of a session: the project recall pack is added to the system prompt.
  - Each user prompt: the top 3 openkb hits are added to the system prompt for that turn (`OPENKB_RECALL=0` turns this off).
  - `task` tool (subagents): the top 3 hits for the task are appended to the subagent prompt.
  - `session.idle` and `session.compacted`: the session messages are saved as the block `Session_<project>_<session8>` (tag `agent:opencode`). Subagent sessions are skipped.
