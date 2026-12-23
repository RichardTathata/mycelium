#!/usr/bin/env bash
# Sourced by every scenario script — do NOT execute directly.

# Every scenario runs `set -euo pipefail` with `curl -sf` calls, so a failing request kills the
# script with *empty stderr* — in CI that surfaces as a bare FAIL with no clue which phase died
# (this hid the S13 failure detail on the first hosted cluster-suites run; #150/#156). The ERR
# trap names the dying command and line, so a red gate is diagnosable from the runner log alone.
# (ERR skips `if`/`&&`/`||`-guarded commands — the poll_until/kv_get internals stay silent.)
# `errtrace` (-E) makes functions/subshells inherit the trap — without it a curl inside a
# scenario helper (e.g. gw_kv_set) dies silently, which is exactly what made the one AFN
# hosted failure (run ead3f6d, 2026-07-10) undiagnosable: ~5s in, empty stderr, no ERR line.
set -o errtrace
trap 'echo "ERR ${0##*/}:${LINENO}: \`${BASH_COMMAND}\` exited $?" >&2' ERR

# wait_for_health HOST HTTP_PORT [TIMEOUT_SECS]
wait_for_health() {
    local host="$1" port="$2" timeout="${3:-30}"
    local url="http://${host}:${port}/health"
    local i=0
    while [ "$i" -lt "$timeout" ]; do
        if curl -sf --max-time 3 "$url" > /dev/null 2>&1; then
            return 0
        fi
        sleep 1
        i=$((i + 1))
    done
    echo "TIMEOUT: ${url} did not become healthy within ${timeout}s" >&2
    return 1
}

# poll_until TIMEOUT_SECS COMMAND [ARGS…]
# Returns 0 if COMMAND succeeds within TIMEOUT_SECS attempts (1 s apart).
poll_until() {
    local timeout="$1"; shift
    local i=0
    while [ "$i" -lt "$timeout" ]; do
        if "$@" > /dev/null 2>&1; then
            return 0
        fi
        sleep 1
        i=$((i + 1))
    done
    echo "TIMEOUT: '$*' did not succeed within ${timeout}s" >&2
    return 1
}

# curl_timed CURL_ARGS… — curl, and when it fails, one stderr line saying where its time went (#1149).
# A gateway write that ran past `--max-time` (exit 28) used to say only that it timed out. This line
# separates a slow name lookup or connect (the runner's side) from a request that reached the node and
# waited for its answer: namelookup and connect are cumulative from the start, starttransfer is the first
# response byte (0 when none came), total is the whole call. On success it prints nothing.
curl_timed() {
    local timing rc=0
    timing=$(mktemp)
    curl -w '%{stderr}curl timings: namelookup=%{time_namelookup}s connect=%{time_connect}s starttransfer=%{time_starttransfer}s total=%{time_total}s http=%{http_code} exit=%{exitcode} url=%{url}\n' \
        "$@" 2>"$timing" || rc=$?
    if [ "$rc" -ne 0 ]; then
        # The ERR trap that follows names this function's `return`, not the call: say where it was called from.
        printf '%s (called at %s:%s, ended %s UTC)\n' "$(cat "$timing")" "${BASH_SOURCE[1]##*/}" "${BASH_LINENO[0]}" \
            "$(date -u +%H:%M:%S)" >&2
    fi
    rm -f "$timing"
    return "$rc"
}

# kv_get HOST KEY → raw response body, empty string on 404 / error
kv_get() {
    local host="$1" key="$2"
    curl -sf --max-time 5 "http://${host}:${NODE_HTTP_PORT:-8300}/kv/${key}" 2>/dev/null || echo ""
}

# kv_put HOST KEY VALUE
kv_put() {
    local host="$1" key="$2" value="$3"
    curl_timed -sf --max-time 5 -X PUT -d "$value" \
        "http://${host}:${NODE_HTTP_PORT:-8300}/kv/${key}" > /dev/null
}

# kv_check HOST KEY EXPECTED_VALUE — used with poll_until
kv_check() {
    local host="$1" key="$2" expected="$3"
    local actual
    actual=$(kv_get "$host" "$key")
    [ "$actual" = "$expected" ]
}

# assert_eq ACTUAL EXPECTED [MSG]
assert_eq() {
    local actual="$1" expected="$2" msg="${3:-}"
    if [ "$actual" != "$expected" ]; then
        printf "FAIL%s: expected='%s' got='%s'\n" \
            "${msg:+: $msg}" "$expected" "$actual" >&2
        return 1
    fi
    return 0
}

# assert_ge ACTUAL MIN [MSG]  — numeric ≥
assert_ge() {
    local actual="$1" min="$2" msg="${3:-}"
    if [ "$actual" -lt "$min" ] 2>/dev/null; then
        printf "FAIL%s: expected>=%s, got %s\n" \
            "${msg:+: $msg}" "$min" "$actual" >&2
        return 1
    fi
    return 0
}

# mgmt_state — returns the JSON body from /api/state
mgmt_state() {
    curl -sf --max-time 5 "http://${MGMT_HOST:-mgmt}:${MGMT_HTTP_PORT:-8090}/api/state"
}
