#!/usr/bin/env bash
# Starts two nodes on this machine, runs the command it is given, and stops the nodes again.
#
#   examples/sdk_quickstart/with_two_nodes.sh python3 examples/sdk_quickstart/quickstart.py
#
# The command finds the nodes' gateways in BAKERY and PANTRY. MYCELIUM_BIN names the node program
# (default target/debug/mycelium). It must be built with the `compliance` feature: a node
# without it does not start with the tokens below.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
bin="${MYCELIUM_BIN:-${CARGO_TARGET_DIR:-target}/debug/mycelium}"
[[ -x "$bin" ]] || { echo "no node program at $bin: cargo build --bin mycelium --features compliance" >&2; exit 2; }
base="${QUICKSTART_BASE_PORT:-9620}"
for port in $((base + 10)) $((base + 11)); do
  if curl -s -o /dev/null "http://127.0.0.1:$port/health"; then
    echo "something answers at port $port already: stop it, or set QUICKSTART_BASE_PORT" >&2; exit 2
  fi
done
logs="$(mktemp -d)"
pids=()
stop() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
}
trap stop EXIT

# ANCHOR: tokens
# name|token|scopes: the bakery offers and serves, the pantry writes, listens and calls.
bakery_token="bakery|bakery-token|kv:read,cap:write,mesh:serve,mesh:write"
pantry_token="pantry|pantry-token|kv:read,kv:write,cap:read,mesh:read,mesh:write"
# ANCHOR_END: tokens

# ANCHOR: nodes
GOSSIP_HTTP_PORT=$((base + 10)) GOSSIP_GATEWAY_NAMED_TOKENS="$bakery_token" \
  "$bin" --host 127.0.0.1 --port "$base" > "$logs/bakery.log" 2>&1 &
pids+=($!)
GOSSIP_HTTP_PORT=$((base + 11)) GOSSIP_GATEWAY_NAMED_TOKENS="$pantry_token" \
  "$bin" --host 127.0.0.1 --port $((base + 1)) --peers "127.0.0.1:$base" > "$logs/pantry.log" 2>&1 &
pids+=($!)
# ANCHOR_END: nodes

export BAKERY="127.0.0.1:$((base + 10))" PANTRY="127.0.0.1:$((base + 11))"
for address in "$BAKERY" "$PANTRY"; do
  for try in $(seq 1 60); do
    curl -sf "http://$address/health" > /dev/null && break
    if [[ "$try" == 60 ]]; then echo "no node answers at $address"; tail -n 20 "$logs"/*.log; exit 1; fi
    sleep 0.5
  done
done

if ! "$@"; then
  tail -n 20 "$logs"/*.log
  exit 1
fi
