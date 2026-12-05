#!/usr/bin/env bash
# Coordinator-comparison runner — sweeps (mode, N) and collects per-decision
# CSV plus a summary line per run. Outputs to docs/publications/paper2a/data/.
#
# Usage:
#   ./examples/coordinator_comparison_runner.sh
#
# Tunables (env vars):
#   N_VALUES         — space-separated cluster sizes (default "10 20 40")
#   DURATION_SECS    — per-run measurement window (default 20)
#   DECISION_RATE_HZ — decisions per second (default 50)
#   OUT_DIR          — output directory (default docs/publications/paper2a/data)

set -euo pipefail

N_VALUES="${N_VALUES:-10 20 40}"
DURATION_SECS="${DURATION_SECS:-20}"
DECISION_RATE_HZ="${DECISION_RATE_HZ:-50}"
OUT_DIR="${OUT_DIR:-docs/publications/paper2a/data}"

mkdir -p "$OUT_DIR"
SUMMARY_FILE="$OUT_DIR/summary.csv"
echo "mode,n,decisions,considered,nones,mean_us,p50_us,p95_us,p99_us,mean_staleness,misroute_rate" > "$SUMMARY_FILE"

# Build once.
echo "▶ Building release binary…"
cargo build --release --example coordinator_comparison 2>/dev/null

# Ports: the band 10100..11499, below 16000 and below the three-arm runner's 11500 (testing.md § Ports). Run k uses
# PORT_BASE..PORT_BASE+N+1 with PORT_BASE = 10100 + 200k, taken before the run starts, so a failed run's ports are
# never reused by the next. The default N_VALUES use 10100..11141. A sweep that would leave the band is refused.
PORT_FIRST=10100
PORT_STEP=200
PORT_LAST=11499
runs=0
for n in $N_VALUES; do
    [ "$n" -le $((PORT_STEP - 2)) ] || { echo "coordinator_comparison_runner: N=$n needs more than $PORT_STEP ports per run" >&2; exit 2; }
    for _ in gossip broker; do
        top=$((PORT_FIRST + runs * PORT_STEP + n + 1))
        [ "$top" -le "$PORT_LAST" ] || { echo "coordinator_comparison_runner: N_VALUES=\"$N_VALUES\" walks to port $top, past the band's $PORT_LAST" >&2; exit 2; }
        runs=$((runs + 1))
    done
done
next_base=$PORT_FIRST
for n in $N_VALUES; do
    for mode in gossip broker; do
        PORT_BASE=$next_base
        next_base=$((next_base + PORT_STEP))
        CSV="$OUT_DIR/${mode}_n${n}.csv"
        echo ""
        echo "▶ mode=$mode N=$n duration=${DURATION_SECS}s rate=${DECISION_RATE_HZ}Hz"
        MODE=$mode N=$n DURATION_SECS=$DURATION_SECS DECISION_RATE_HZ=$DECISION_RATE_HZ \
            PORT_BASE=$PORT_BASE \
            ./target/release/examples/coordinator_comparison > "$CSV" 2>&1 \
        || { echo "  RUN FAILED"; continue; }

        # Extract the summary line from CSV (last line starts with "# SUMMARY").
        SUMMARY_LINE=$(grep "^# SUMMARY" "$CSV" | tail -1 | sed 's/^# SUMMARY //')
        echo "  $SUMMARY_LINE"

        # Parse the summary line into CSV columns.
        decisions=$(echo "$SUMMARY_LINE"      | sed -n 's/.*decisions=\([0-9]*\).*/\1/p')
        considered=$(echo "$SUMMARY_LINE"     | sed -n 's/.*considered=\([0-9]*\).*/\1/p')
        nones=$(echo "$SUMMARY_LINE"          | sed -n 's/.*nones=\([0-9]*\).*/\1/p')
        mean_us=$(echo "$SUMMARY_LINE"        | sed -n 's/.*mean_us=\([0-9.]*\).*/\1/p')
        p50_us=$(echo "$SUMMARY_LINE"         | sed -n 's/.*p50_us=\([0-9]*\).*/\1/p')
        p95_us=$(echo "$SUMMARY_LINE"         | sed -n 's/.*p95_us=\([0-9]*\).*/\1/p')
        p99_us=$(echo "$SUMMARY_LINE"         | sed -n 's/.*p99_us=\([0-9]*\).*/\1/p')
        mean_staleness=$(echo "$SUMMARY_LINE" | sed -n 's/.*mean_staleness=\([0-9.]*\).*/\1/p')
        misroute_rate=$(echo "$SUMMARY_LINE"  | sed -n 's/.*misroute_rate=\([0-9.]*\).*/\1/p')

        echo "$mode,$n,$decisions,$considered,$nones,$mean_us,$p50_us,$p95_us,$p99_us,$mean_staleness,$misroute_rate" \
            >> "$SUMMARY_FILE"

        # Brief inter-run pause to let kernel reclaim sockets.
        sleep 2
    done
done

echo ""
echo "════════════════════════════════════════════════════════════════"
echo "Summary written to $SUMMARY_FILE:"
echo "════════════════════════════════════════════════════════════════"
column -t -s, "$SUMMARY_FILE"
