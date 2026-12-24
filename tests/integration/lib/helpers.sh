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
trap '_on_err "$?" "$BASH_COMMAND" "$LINENO"' ERR

# The ERR trap's line. A failing `curl_timed` fires the trap at its `return "$rc"` (in its caller's frame), so the
# line names the call instead: `curl_timed`, the first line outside this file, and that its timing line is just
# above (#1155's review, nit 5). `curl_timed` raises `_CURL_TIMED_FAILED` just before that return.
_on_err() {
    local rc="$1" cmd="$2" at="${0##*/}:$3"
    # Both: a guarded failure (`|| true`) leaves the flag raised, and a later, unrelated failure is not its return.
    if [ "${_CURL_TIMED_FAILED:-0}" = 1 ] && [ "$cmd" = 'return "$rc"' ]; then
        _CURL_TIMED_FAILED=0
        cmd="curl_timed (its timing line is above)"
        at="$(_caller_outside_helpers)"
    fi
    echo "ERR ${at}: \`${cmd}\` exited ${rc}" >&2
}

# The first caller on the stack that is not this file, as `file:line` (`?` when there is none: a `bash -c` caller
# or a sourced top level has no calling file, and `set -u` must not turn that into an abort; #1155's review).
_caller_outside_helpers() {
    local i=1 n="${#BASH_SOURCE[@]}"
    while [ "$i" -lt "$n" ]; do
        if [ "${BASH_SOURCE[$i]##*/}" != helpers.sh ]; then
            printf '%s:%s' "${BASH_SOURCE[$i]##*/}" "${BASH_LINENO[$((i - 1))]:-?}"
            return 0
        fi
        i=$((i + 1))
    done
    printf '?'
}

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
# Returns 0 if COMMAND succeeds within TIMEOUT_SECS attempts (1 s apart). On a timeout it also prints the timing
# lines of the last attempt's `curl_timed` calls, failed or not (#1149): a poll that ran out says whether its last
# call was slow, refused or answered without what the poll wanted.
poll_until() {
    local timeout="$1"; shift
    local i=0 last
    last=$(mktemp)
    while [ "$i" -lt "$timeout" ]; do
        : > "$last"
        if CURL_TIMED_LAST="$last" "$@" > /dev/null 2>&1; then
            rm -f "$last"
            return 0
        fi
        sleep 1
        i=$((i + 1))
    done
    echo "TIMEOUT: '$*' did not succeed within ${timeout}s" >&2
    if [ -s "$last" ]; then
        sed 's/^/  last attempt: /' "$last" >&2
    fi
    rm -f "$last"
    return 1
}

# curl_timed [--code] CURL_ARGS… — curl, and when it fails, one stderr line saying where its time went (#1149).
# A gateway call that ran past `--max-time` (exit 28) used to say only that it timed out. This line separates a
# slow name lookup or connect (the runner's side) from a request that reached the node and waited for its answer:
# namelookup and connect are cumulative from the start, starttransfer is the first response byte (0 when none
# came), total is the whole call.
# - On success it prints nothing to stderr — curl's own stderr included (with `-s`, curl writes none).
# - `--code` prints the HTTP status to stdout, as `-w '%{http_code}'` would: curl keeps only the last `-w`, so a
#   caller must not pass its own (#1155's review, finding 3).
# - Inside `poll_until` (which sets CURL_TIMED_LAST) every call's timing line is also kept, failed or not, for
#   the poll's timeout message.
curl_timed() {
    local timing rc=0 fmt
    fmt='%{stderr}curl timings: namelookup=%{time_namelookup}s connect=%{time_connect}s starttransfer=%{time_starttransfer}s total=%{time_total}s http=%{http_code} exit=%{exitcode} url=%{url}\n'
    if [ "${1:-}" = --code ]; then
        shift
        fmt="${fmt}%{stdout}%{http_code}"
    fi
    timing=$(mktemp)
    curl -w "$fmt" "$@" 2>"$timing" || rc=$?
    if [ -n "${CURL_TIMED_LAST:-}" ]; then
        grep '^curl timings:' "$timing" >> "$CURL_TIMED_LAST" 2>/dev/null || true
    fi
    if [ "$rc" -ne 0 ]; then
        printf '%s (called at %s, ended %s UTC)\n' "$(cat "$timing")" "$(_caller_outside_helpers)" \
            "$(date -u +%H:%M:%S)" >&2
    fi
    rm -f "$timing"
    if [ "$rc" -ne 0 ]; then
        _CURL_TIMED_FAILED=1
        return "$rc"
    fi
    _CURL_TIMED_FAILED=0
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
