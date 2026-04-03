---
description: OpenCode project error patterns and lessons learned
label: error-patterns
limit: 5000
project: opencode
read_only: false
scope: project
---

# OpenCode Error Patterns

## uv --directory changes cwd (2026-03-21)
- When using `uv run --directory <path>`, `os.getcwd()` returns that path, not the original working directory
- Pass workspace root explicitly via CLI args using `sh -c` wrapper with `$(pwd)` captured before `--directory` takes effect
- Pattern: `sh -c "exec uv run --directory /path python -m module --search-root \"$(pwd)\""`
- The `exec` is critical to replace shell process for proper MCP stdio pipe handling
