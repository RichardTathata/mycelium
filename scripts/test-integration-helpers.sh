#!/usr/bin/env bash
# Self-test for the Docker cluster suite's shell helpers (tests/integration/lib/helpers.sh), run on the host with
# no Docker and no cluster: curl against a refused port and a local file, nothing else (#1149, #1155's review).
#
# What it pins:
#   1. a failing `curl_timed` under `set -euo pipefail` with no calling file (`bash -c`) is guarded by `|| true` as
#      any curl is: before `${BASH_SOURCE[1]:-?}` it aborted with "unbound variable" (the review's finding 4);
#   2. it prints its timing line, naming where it was called from (the scenario's line, not helpers.sh's), and the
#      ERR trap names `curl_timed`, not its `return`;
#   3. `--code` prints the HTTP status to stdout;
#   4. a `poll_until` that times out prints its last attempt's timing lines;
#   5. a call that succeeds prints nothing to stderr.
# HELPERS=<path> runs it against another copy (how it was seen failing against the first version).
set -uo pipefail
# CI's BASH_ENV (scripts/ci-merge-stderr.sh) runs `exec 2>&1` in every bash it starts, so each `bash -c` below
# would send its stderr into the stdout this test captures, and the stderr files it reads would stay empty. The
# checks are about the helpers' own streams, so their shells start without it (as test-check-example-matrix.py).
unset BASH_ENV

HELPERS="${HELPERS:-$(cd "$(dirname "$0")/.." && pwd)/tests/integration/lib/helpers.sh}"
REFUSED="http://127.0.0.1:1/probe"
work=$(mktemp -d)
trap 'case "$work" in /tmp/*|/var/folders/*|/private/*) rm -rf "$work";; esac' EXIT
fails=0
check() { # check NAME CONDITION_RESULT DETAIL
    if [ "$2" = 0 ]; then echo "ok   $1"; else echo "FAIL $1: $3"; fails=$((fails + 1)); fi
}

# 1 + the `?` location: a `bash -c` caller, guarded.
out=$(bash -c "set -euo pipefail; source '$HELPERS'; curl_timed -sf --max-time 2 '$REFUSED' || true; echo survived" 2>"$work/1.err")
rc=$?
if [ "$rc" = 0 ] && [ "$out" = survived ]; then r=0; else r=1; fi; check "a guarded failing call from bash -c survives set -u" "$r" "rc=$rc out='$out' err=$(cat "$work/1.err")"
grep -q '^curl timings: .*exit=7 .*(called at ?' "$work/1.err"; r=$?; check "…and prints its timing line, called at ?" "$r" "$(cat "$work/1.err")"

# 2: an unguarded failure in a scenario-like file, through a helper (kv_put) and directly.
cat > "$work/scenario.sh" <<EOF
set -euo pipefail
source '$HELPERS'
NODE_HTTP_PORT=1
direct() {
    curl_timed -sf --max-time 2 '$REFUSED' > /dev/null
}
if [ "\${1:-}" = kv_put ]; then
    kv_put 127.0.0.1 some/key v
fi
direct
EOF
bash "$work/scenario.sh" 2>"$work/2.err"; rc=$?
if [ "$rc" = 7 ]; then r=0; else r=1; fi; check "an unguarded failure keeps curl's exit code" "$r" "rc=$rc"
grep -q '(called at scenario.sh:5,' "$work/2.err"; r=$?; check "…its timing line names the calling line" "$r" "$(cat "$work/2.err")"
grep -q '^ERR scenario.sh:5: `curl_timed (its timing line is above)` exited 7' "$work/2.err"; r=$?
check "…and the ERR line names curl_timed, not its return" "$r" "$(cat "$work/2.err")"
bash "$work/scenario.sh" kv_put 2>"$work/2b.err"
grep -q '(called at scenario.sh:8,' "$work/2b.err"; r=$?; check "kv_put's failure names the scenario's line, not helpers.sh's" "$r" "$(cat "$work/2b.err")"

# 3: --code.
code=$(bash -c "source '$HELPERS'; curl_timed --code -s -o /dev/null --max-time 2 '$REFUSED'" 2>/dev/null)
if [ "$code" = 000 ]; then r=0; else r=1; fi; check "--code prints the status to stdout" "$r" "got '$code'"

# 4: poll_until's timeout message.
bash -c "source '$HELPERS'; probe() { curl_timed -sf --max-time 2 '$REFUSED' > /dev/null; }; poll_until 1 probe" 2>"$work/4.err"
grep -q '^  last attempt: curl timings: .*exit=7' "$work/4.err"; r=$?; check "a poll that times out prints its last attempt's timings" "$r" "$(cat "$work/4.err")"

# 5: success is silent.
: > "$work/empty"
bash -c "set -euo pipefail; source '$HELPERS'; curl_timed -sf 'file://$work/empty' > /dev/null" 2>"$work/5.err"; rc=$?
if [ "$rc" = 0 ] && [ ! -s "$work/5.err" ]; then r=0; else r=1; fi; check "a call that succeeds prints nothing to stderr" "$r" "rc=$rc err=$(cat "$work/5.err")"

if [ "$fails" -ne 0 ]; then
    echo "test-integration-helpers: $fails check(s) failed"
    exit 1
fi
echo "test-integration-helpers: all checks passed"
