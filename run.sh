#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ -x "$ROOT/daemon/target/release/murmurd" ]]; then
    DAEMON="$ROOT/daemon/target/release/murmurd"
    UI="$ROOT/ui/murmur-ui/murmur-ui"
else
    DAEMON="$ROOT/murmurd"
    UI="$ROOT/murmur-ui"
fi

cleanup() {
    trap - INT TERM EXIT
    kill "${UI_PID:-}" "${DAEMON_PID:-}" 2>/dev/null || true
    wait "${UI_PID:-}" "${DAEMON_PID:-}" 2>/dev/null || true
}
trap cleanup INT TERM EXIT

"$DAEMON" & DAEMON_PID=$!
"$UI" & UI_PID=$!
wait -n "$DAEMON_PID" "$UI_PID"
