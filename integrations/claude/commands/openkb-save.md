---
description: Save a durable note/decision to openkb memory
argument-hint: <label> <content>
---
Use the openkb MCP server: call `openkb_memory` with `{"action":"remember","label":"$1","content":"$2","tags":["note"]}`. If the content contains decisions/handoffs, prefer `distill` or `handoff` actions.
