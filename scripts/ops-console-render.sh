#!/usr/bin/env bash
# Adopter-surface Y3's exit, run: the Ops Console — a static page — rendered by a real browser against a
# three-node fleet (`examples/observed_fleet.rs`), each panel from the routes `examples/ops_console/README.md`
# names, every node read directly by the browser with no server of the console's own.
#
#   scripts/ops-console-render.sh            run every case, against target/debug/examples/observed_fleet
#                                            (cargo build --example observed_fleet --features metrics,compliance)
#   scripts/ops-console-render.sh --list     name the cases, run nothing
#
# Cases (`@@case@@ scripts/ops-console-render.sh::<case>` as each starts):
#   tab-<Tab>       one per row of the README's table: the page, served from a listed origin with the
#                   fleet's bearer, renders that tab with every node `ok` from exactly the routes the row names
#                   (scripts/check-ops-console-render.py reads the README and the dumped DOM);
#   unlisted-origin the same page served from an origin no node lists: the browser withholds every answer,
#                   every node `blocked` — CORS enforced end to end, not only in the gateway's tests;
#   no-bearer       the listed origin without the bearer, on a gated tab (Fleet): every node `unauthorized` —
#                   the setting never stands in for the credential;
#   typed-bearer    a link naming the nodes and an empty `#token=`, then a bearer typed and the question declined
#                   (`#typed=`): every node on the gated tab is `unauthorized` — a link cannot name the nodes a
#                   typed bearer goes to;
#   viz-link-refused a node advertising `ui/viz = javascript:…`: the page makes no link of it;
#   viz-link-shown  the same key set to an http: URL: the page links it.
#   values-fleet    what the panels say, not only that they rendered: on every node of the live fleet, the Fleet tab's
#                   staleness is an age in ms (each node hears its peers) and the Integrity tab counts the three members;
#   values-stub     the same tabs against a stub node (scripts/ops-console-stub-node.py) that hears no peer and holds a
#                   store hash past 2^53: the staleness reads unknown, never `0 ms`, the hash keeps every digit, and the
#                   member count is the stub's roster plus itself.
# The fleet binary is built with `metrics` and `compliance`, so the Metrics and Audit tabs read a mounted route.
# The browser is $CHROME, else the first of google-chrome, chromium, chromium-browser, or macOS's Chrome.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/.." && pwd)"
readme="$root/examples/ops_console/README.md"
suite="scripts/ops-console-render.sh"
tabs() { python3 "$here/check-ops-console-render.py" --tabs "$readme"; }

if [[ "${1:-}" == "--list" ]]; then
  for t in $(tabs); do echo "@@case-list@@ $suite::tab-$t"; done
  echo "@@case-list@@ $suite::unlisted-origin"
  echo "@@case-list@@ $suite::no-bearer"
  echo "@@case-list@@ $suite::typed-bearer"
  echo "@@case-list@@ $suite::viz-link-refused"
  echo "@@case-list@@ $suite::viz-link-shown"
  echo "@@case-list@@ $suite::values-fleet"
  echo "@@case-list@@ $suite::values-stub"
  exit 0
fi

cd "$root"
[[ -x target/debug/examples/observed_fleet ]] || {
  echo "ops-console-render: build the fleet first: cargo build --example observed_fleet --features metrics,compliance" >&2
  exit 1
}
chrome="${CHROME:-}"
if [[ -z "$chrome" ]]; then
  for c in google-chrome chromium chromium-browser "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"; do
    if command -v "$c" >/dev/null 2>&1 || [[ -x "$c" ]]; then chrome="$c"; break; fi
  done
fi
[[ -n "$chrome" ]] || { echo "ops-console-render: no Chrome or Chromium found (set CHROME)" >&2; exit 1; }

work="$(mktemp -d "${TMPDIR:-/tmp}/ops-console-render.XXXXXX")"
pids=()
cleanup() {
  for p in "${pids[@]:-}"; do [[ -n "$p" ]] && kill "$p" 2>/dev/null || true; done
  [[ -n "$work" && -d "$work" && "$work" == */ops-console-render.* ]] && rm -rf -- "$work"
}
trap cleanup EXIT

# The page's two origins on ports free now (a console someone already serves on :8099 must not stand in for
# this one): the listed origin, which the fleet names, and an unlisted one.
# <n> distinct loopback ports, free now, below the OS ephemeral range (16000..32000, as `test_util::alloc_port`). Not
# bind `:0` then close: that port is in the ephemeral range, where any outbound connection on the host can take it as
# its source port before the node binds it (#897).
free_ports() {
  python3 -c 'import os,socket,sys
n,out=int(sys.argv[1]),[]
for i in range(16000):
    p=16000+(os.getpid()+i)%16000; s=socket.socket()
    try: s.bind(("127.0.0.1",p)); out.append(p)
    except OSError: pass
    finally: s.close()
    if len(out)==n: break
print(*out)' "$1"
}
ports=$(free_ports 3) || ports=""
read -r listed_port unlisted_port stub_port <<<"$ports"  # the stub node (values-stub) takes the third
[[ -n "${stub_port:-}" ]] || { echo "ops-console-render: no three free loopback ports" >&2; exit 2; }
listed="http://127.0.0.1:$listed_port"
token="ops-console-ci"
OBSERVED_FLEET_CORS="$listed" OBSERVED_FLEET_TOKEN="$token" target/debug/examples/observed_fleet >"$work/fleet.log" 2>&1 &
pids+=($!)
python3 -m http.server "$listed_port" --bind 127.0.0.1 --directory "$root/examples/ops_console" >"$work/listed.log" 2>&1 &
pids+=($!)
python3 -m http.server "$unlisted_port" --bind 127.0.0.1 --directory "$root/examples/ops_console" >"$work/unlisted.log" 2>&1 &
pids+=($!)
for _ in $(seq 1 120); do grep -q "observed-fleet: ready" "$work/fleet.log" && break; sleep 0.5; done
grep -q "observed-fleet: ready" "$work/fleet.log" || { cat "$work/fleet.log"; echo "ops-console-render: the fleet did not start" >&2; exit 1; }
for port in "$listed_port" "$unlisted_port"; do
  for _ in $(seq 1 40); do curl -sf -o /dev/null "http://127.0.0.1:$port/index.html" && break; sleep 0.25; done
done
# The tuple space's advertisement and the fleet's membership reach every node by gossip.
nodes="127.0.0.1:9061,127.0.0.1:9062,127.0.0.1:9063"
for _ in $(seq 1 120); do
  n=0
  for p in 9061 9062 9063; do
    grep -q '"stage":"intake"' <<<"$(curl -sf -H "Authorization: Bearer $token" "http://127.0.0.1:$p/gateway/tuple/overview")" && n=$((n+1))
  done
  [[ $n -eq 3 ]] && break; sleep 0.5
done
[[ $n -eq 3 ]] || { cat "$work/fleet.log"; echo "ops-console-render: the tuple space reached $n of 3 nodes' views" >&2; exit 1; }

render() {  # <origin> <query> <fragment> <out>
  "$chrome" --headless=new --disable-gpu --no-first-run --no-default-browser-check ${CI:+--no-sandbox} \
    --user-data-dir="$work/profile-$RANDOM" --virtual-time-budget=15000 \
    --dump-dom "$1/?$2#$3" >"$4" 2>"$4.err" || { cat "$4.err" >&2; return 1; }
}

fail=0
for t in $(tabs); do
  echo "@@case@@ $suite::tab-$t"
  render "$listed" "once&nodes=$nodes&tab=$t" "token=$token" "$work/$t.html"
  python3 "$here/check-ops-console-render.py" --check "$readme" "$t" ok "$nodes" "$work/$t.html" || fail=1
done
echo "@@case@@ $suite::unlisted-origin"
render "http://127.0.0.1:$unlisted_port" "once&nodes=$nodes&tab=Overview" "token=$token" "$work/unlisted.html"
python3 "$here/check-ops-console-render.py" --check "$readme" Overview blocked "$nodes" "$work/unlisted.html" || fail=1
echo "@@case@@ $suite::no-bearer"
render "$listed" "once&nodes=$nodes&tab=Fleet" "" "$work/no-bearer.html"
python3 "$here/check-ops-console-render.py" --check "$readme" Fleet unauthorized "$nodes" "$work/no-bearer.html" || fail=1
echo "@@case@@ $suite::typed-bearer"
render "$listed" "once&nodes=$nodes&tab=Fleet" "token=&typed=$token" "$work/typed-bearer.html"
python3 "$here/check-ops-console-render.py" --check "$readme" Fleet unauthorized "$nodes" "$work/typed-bearer.html" || fail=1
set_viz() {  # the `ui/viz` key, written through node 1's gateway as any KV writer could
  curl -sf -X POST -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
    -d "{\"key\":\"ui/viz\",\"value_b64\":\"$(printf '%s' "$1" | base64 | tr -d '\n')\"}" \
    http://127.0.0.1:9061/gateway/kv >/dev/null
}
echo "@@case@@ $suite::viz-link-refused"
set_viz "javascript:alert(document.domain)"
render "$listed" "once&nodes=$nodes&tab=Overview" "token=$token" "$work/viz-refused.html"
python3 "$here/check-ops-console-render.py" --viz "$work/viz-refused.html" none || fail=1
echo "@@case@@ $suite::viz-link-shown"
set_viz "http://127.0.0.1:9999/viz"
render "$listed" "once&nodes=$nodes&tab=Overview" "token=$token" "$work/viz-shown.html"
python3 "$here/check-ops-console-render.py" --viz "$work/viz-shown.html" "http://127.0.0.1:9999/viz" || fail=1
echo "@@case@@ $suite::values-fleet"
for n in ${nodes//,/ }; do
  python3 "$here/check-ops-console-render.py" --values "$work/Fleet.html" Fleet "$n" 'max_staleness~[0-9]+ ms' || fail=1
  python3 "$here/check-ops-console-render.py" --values "$work/Integrity.html" Integrity "$n" 'fleet_members=3' || fail=1
done
echo "@@case@@ $suite::values-stub"
python3 "$here/ops-console-stub-node.py" "$stub_port" "$listed" >"$work/stub.log" 2>&1 &
pids+=($!)
for _ in $(seq 1 40); do curl -sf -o /dev/null "http://127.0.0.1:$stub_port/stats" && break; sleep 0.25; done
stub="127.0.0.1:$stub_port"
render "$listed" "once&nodes=$stub&tab=Fleet" "" "$work/stub-Fleet.html"
python3 "$here/check-ops-console-render.py" --check "$readme" Fleet ok "$stub" "$work/stub-Fleet.html" || fail=1
python3 "$here/check-ops-console-render.py" --values "$work/stub-Fleet.html" Fleet "$stub" \
  'max_staleness=unknown (no peer heard)' 'store_hash=18446744073709551557' || fail=1
render "$listed" "once&nodes=$stub&tab=Integrity" "" "$work/stub-Integrity.html"
python3 "$here/check-ops-console-render.py" --check "$readme" Integrity ok "$stub" "$work/stub-Integrity.html" || fail=1
python3 "$here/check-ops-console-render.py" --values "$work/stub-Integrity.html" Integrity "$stub" 'fleet_members=5' || fail=1
exit $fail
