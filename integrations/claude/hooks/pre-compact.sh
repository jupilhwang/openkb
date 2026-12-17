#!/bin/sh
command -v openkb >/dev/null 2>&1 || exit 0
ts=$(date -u +%Y-%m-%dT%H:%M:%SZ)
content="session compacted at $ts in $(pwd); reload context via openkb query/get"
openkb memory set --label SessionSnapshot_latest --content "$content" --importance 1.0 --tags '["session-snapshot"]' >/dev/null 2>&1 || true
exit 0
