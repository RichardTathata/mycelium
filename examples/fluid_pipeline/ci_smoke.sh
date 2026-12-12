#!/usr/bin/env bash
# ci_smoke.sh — end-to-end smoke of the fluid pipeline in BOTH modes, no Docker.
#
# Each mode gets fresh nodes (no persistence, so a clean KV and tuple space):
#
#   pull (canonical AFN): seeder node hosts the tuple primary; two worker
#        nodes run as tuple clients; worker.py flow-loops take() from the
#        deepest stage and complete() into the next; coordinator.py seeds 24
#        items and watches done markers.
#   push (baseline):      the original coordinator drain loops dispatching
#        RPCs to capability-resolved workers over the KV-ring buffer.
#
# Asserts each mode reports "pipeline complete: 24/24" on each of two runs against the same nodes, and that
# 48 done markers remain (R11-13: a run counts only its own markers). The coordinator
# self-limits (PIPELINE_TIMEOUT_SECS) so a stalled run exits non-zero rather
# than hanging the job.
#
# Requires: target/debug/examples/three_node_demo (cargo build --example
# three_node_demo); python3 with venv. No postgres: the aggregate stage's DB
# write degrades to a logged warning when psycopg2 is absent — deliberate,
# the smoke asserts flow mechanics, not the sink.
#
# Usage: ci_smoke.sh [pull|push|both]   (default: both)

set -euo pipefail
# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names the
# modes without running them. Each mode is a case.
if [ "${1:-}" = --list ]; then for m in pull push; do echo "@@case-list@@ examples/fluid_pipeline/ci_smoke.sh::$m"; done; exit 0; fi

MODES="${1:-both}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
LOG_DIR="$SCRIPT_DIR/logs"
BIN="$REPO_ROOT/target/debug/examples/three_node_demo"
ITEMS=24

# Distinct from every other harness's ports so local runs never collide, and **below 16000**: under the OS ephemeral
# floor (Linux 32768, macOS 49152) and `test_util::alloc_port`'s 16000..32000 (testing.md § Ports). These were
# 57400-58402, inside Linux's ephemeral range, so any outbound connection on the runner — curl's health polls, the SDK's
# httpx connections, a node's own gossip writers, a pull-mode worker's retries — could take one as its source port.
# While that socket is open, or for up to 60 s in client-side TIME_WAIT after it closes normally, the restarted
# node's bind fails with AddrInUse: Linux lets a SO_REUSEADDR bind past a TIME_WAIT socket only if that socket also
# had SO_REUSEADDR, and outbound sockets do not. Every process can be dead and the port still blocked (#893).
SEED_GOSSIP=15400; SEED_HTTP=15500
W1_GOSSIP=15401;   W1_HTTP=15501
W2_GOSSIP=15402;   W2_HTTP=15502

mkdir -p "$LOG_DIR"

# On any failure, print the tail of every log this mode wrote: a node that never answered /health says why in its
# own log, and CI keeps nothing else (#893: the push seeder's reason was lost).
CURRENT_MODE=""
dump_logs() {
    local f
    for f in "$LOG_DIR"/node_*.log "$LOG_DIR"/worker*_"$CURRENT_MODE".log "$LOG_DIR"/coordinator_"$CURRENT_MODE".log "$LOG_DIR"/coordinator_"$CURRENT_MODE"_second.log; do
        [[ -f "$f" ]] || continue
        echo "── tail of ${f#"$LOG_DIR"/} ──" >&2
        tail -n 40 "$f" >&2
    done
}
fail() { echo "✗ FAIL: $*" >&2; [[ -n "$CURRENT_MODE" ]] && dump_logs; exit 1; }
pass() { echo "✓ $*"; }

PIDS=()
cleanup() {
    for pid in "${PIDS[@]:-}"; do kill "$pid" 2>/dev/null || true; done
    wait 2>/dev/null || true
}
trap cleanup EXIT

[[ -x "$BIN" ]] || fail "binary missing — run: cargo build --example three_node_demo"

# ── Python env: mycelium-py + httpx (+httpx-sse for push-mode rpc_serve) ────
VENV="$LOG_DIR/venv"
if [[ ! -x "$VENV/bin/python" ]]; then
    python3 -m venv "$VENV"
    "$VENV/bin/pip" install --quiet "$REPO_ROOT/mycelium-py" "httpx>=0.27" "httpx-sse>=0.4"
fi
PY="$VENV/bin/python"
pass "python env ready"

# Wait for a node's /health, with a budget generous enough for a cold CI runner.
#
# This was 100 x 0.2s = 20s, and it flaked on GitHub Actions (2026-09-17): a debug binary starting
# on a cold runner, immediately after its own build, did not answer within 20s. Locally it answers
# in well under a second, which is exactly why the budget went unnoticed.
#
# 50s is not a fix for a slow node — it is the acknowledgement that this gate is a *smoke test for
# the pipeline*, not a startup-latency benchmark. A gate that fails intermittently for a reason it
# is not testing teaches people to hit re-run, and then it is not a gate at all.
#
# The failure message now reports how long it actually waited, instead of leaving the reader to
# count the loop.
wait_health() {
    local port="$1" name="$2" attempts=250 delay=0.2
    for _ in $(seq 1 "$attempts"); do
        if curl -sf -o /dev/null "http://127.0.0.1:$port/health"; then return 0; fi
        sleep "$delay"
    done
    fail "$name did not become healthy on :$port after ${attempts} attempts x ${delay}s"
}

start_nodes() {
    MYCELIUM_ROLE=node MYCELIUM_PORT=$SEED_GOSSIP MYCELIUM_HTTP_PORT=$SEED_HTTP \
    MYCELIUM_HOSTNAME=127.0.0.1 MYCELIUM_PEERS="" \
    MYCELIUM_TUPLE_ROLE=primary MYCELIUM_TUPLE_NS=pipeline \
    RUST_LOG=warn "$BIN" > "$LOG_DIR/node_seed.log" 2>&1 &
    PIDS+=($!)

    for w in 1 2; do
        local gport hport
        gport=$((SEED_GOSSIP + w)); hport=$((SEED_HTTP + w))
        MYCELIUM_ROLE=node MYCELIUM_PORT=$gport MYCELIUM_HTTP_PORT=$hport \
        MYCELIUM_HOSTNAME=127.0.0.1 MYCELIUM_PEERS="127.0.0.1:$SEED_GOSSIP" \
        MYCELIUM_TUPLE_ROLE=client MYCELIUM_TUPLE_NS=pipeline \
        RUST_LOG=warn "$BIN" > "$LOG_DIR/node_w$w.log" 2>&1 &
        PIDS+=($!)
    done

    wait_health $SEED_HTTP "seeder node"
    wait_health $W1_HTTP   "worker node 1"
    wait_health $W2_HTTP   "worker node 2"
}

run_mode() {
    local mode="$1"
    echo "@@case@@ examples/fluid_pipeline/ci_smoke.sh::$mode"
    echo "── mode: $mode ──────────────────────────────────────────────"
    CURRENT_MODE="$mode"
    # A previous run's logs would otherwise be printed as this run's on a failure.
    rm -f "$LOG_DIR/worker1_$mode.log" "$LOG_DIR/worker2_$mode.log" "$LOG_DIR/coordinator_$mode.log" "$LOG_DIR/coordinator_${mode}_second.log"
    PIDS=()
    start_nodes
    pass "$mode: 3 nodes healthy"

    for w in 1 2; do
        local hport=$((SEED_HTTP + w))
        # `exec`: the PID recorded is python's own, so `cleanup` stops the worker. Killing the subshell left python
        # running — a pull-mode worker kept retrying against the push-mode nodes on the same ports, and every local
        # run left two behind (#893).
        ( cd "$SCRIPT_DIR/worker" && \
          exec env PIPELINE_MODE="$mode" MYCELIUM_HTTP_PORT=$hport MYCELIUM_TUPLE_NS=pipeline \
          STAGE_C_SLEEP=0.02 POSTGRES_DSN="postgresql://nope@127.0.0.1:1/none" \
          "$PY" worker.py > "$LOG_DIR/worker${w}_${mode}.log" 2>&1 ) &
        PIDS+=($!)
    done

    # Two runs against the same nodes and workers (R11-13): the second must count only its own done markers. With
    # positional article ids the second run's ids were the first's, so it reported complete at once on the first
    # run's markers — and its items overwrote those keys, leaving ITEMS markers, not 2 x ITEMS.
    local run coord_log
    for run in first second; do
        coord_log="$LOG_DIR/coordinator_${mode}.log"
        [[ $run == second ]] && coord_log="$LOG_DIR/coordinator_${mode}_second.log"
        if ( cd "$SCRIPT_DIR/coordinator" && \
             exec env PIPELINE_MODE="$mode" MYCELIUM_HTTP_PORT=$SEED_HTTP MYCELIUM_TUPLE_NS=pipeline \
             ITEM_COUNT=$ITEMS MIN_WORKERS=2 PIPELINE_TIMEOUT_SECS=180 PIPELINE_RUN_ID="smoke-$mode-$run" \
             "$PY" coordinator.py > "$coord_log" 2>&1 ); then
            grep -q "pipeline complete: $ITEMS/$ITEMS" "$coord_log" \
                || fail "$mode ($run run): completed but item count wrong — $(tail -3 "$coord_log")"
            pass "$mode ($run run): pipeline complete $ITEMS/$ITEMS"
        else
            fail "$mode ($run run): coordinator exited non-zero — $(tail -3 "$coord_log")"
        fi
    done
    local markers
    markers=$("$PY" -c "from mycelium import MyceliumAgent; print(len(MyceliumAgent('127.0.0.1', $SEED_HTTP).keys(prefix='pipeline/done/')))") \
        || fail "$mode: could not count done markers"
    [[ "$markers" == "$((2 * ITEMS))" ]] \
        || fail "$mode: $markers done markers after two runs, expected $((2 * ITEMS)) — the second run counted the first's"
    pass "$mode: two runs, $markers done markers, each run counted its own"

    cleanup
    PIDS=()
}

case "$MODES" in
    pull) run_mode pull ;;
    push) run_mode push ;;
    both) run_mode pull; run_mode push ;;
    *)    fail "unknown mode '$MODES' (pull|push|both)" ;;
esac

pass "fluid-pipeline smoke complete ($MODES)"
