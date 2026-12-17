#!/bin/sh
command -v openkb >/dev/null 2>&1 || exit 0
openkb memory consolidate >/dev/null 2>&1 || true
exit 0
