---
description: Recall openkb session context (preferences, snapshots, error patterns)
argument-hint: [trigger]
---
Use the openkb MCP server: call `openkb_memory` with `{"action":"recall","trigger":"${ARGUMENTS:-session_start}"}` and summarize the relevant snapshots, preferences, and error patterns.
