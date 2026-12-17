#!/bin/sh
command -v openkb >/dev/null 2>&1 || exit 0
openkb memory recall --trigger session_start 2>/dev/null || true
exit 0
