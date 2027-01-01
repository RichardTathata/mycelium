#!/usr/bin/env bash
# A binary built as it ships issues and reads consent certificates under the registered arc (identity-and-lifecycle
# I7; the registered IANA PEN 67762 — docs/reference/oid-arcs.md). Until then the grade extension's OID was the
# provisional 1.3.6.1.4.1.32473.7.1, and this script checked that the shipped binary refused each of four paths by
# name (`consent_grade_oid_provisional`; #800's review, check 4 and finding 2). The name is kept, for the plan's and
# the deprecations' references; what it checks now is that none of the four refuses for the OID:
#   1. `tls issue --consent`: a consent certificate is issued, carrying the grade under 1.3.6.1.4.1.67762.7.1 and
#      nothing under the retired arc;
#   2. `gateway_consent_principals`: `mycelium doctor` — which says what `start()` would — exits 0 and prints
#      `start(): would start` for a configuration holding the table;
#   3. the grant decision door: a running node answers a consent principal's decision `403 not_the_decider`. The body
#      is well formed (it names its grade and what was shown) and its key and signature are filler, so the door reads
#      the P-256 key and checks the signature — reached only with the gate open; a closed gate answers
#      `422 consent_grade_oid_provisional` before the key is read (`grant_decision::verify`);
#   4. `dev consent key` (I7's PR 3a): a consent key is created under the home it was given.
# The rules are unit-tested (`the_grade_extensions_oid_and_each_grades_der_are_pinned`,
# `a_consent_certificate_under_the_retired_arc_is_not_read_as_a_grade`); only a binary built without
# `provisional-consent-grade` shows what ships. CI's Eve fleet job runs this against the release's NODE_FEATURES
# binary. The third starts a node on two loopback ports (CONSENT_CHECK_PORT, default 14461, and the next one up) and
# stops it by its PID.
#
# USAGE: scripts/check-shipped-consent-refusal.sh <path to a mycelium binary built without provisional-consent-grade>
set -euo pipefail
bin="${1:?usage: $0 <mycelium binary>}"
if ! grep -qE '^pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;' mycelium-core/src/tls.rs; then
  echo "::error::check-shipped-consent-refusal: CONSENT_GRADE_OID_IS_PROVISIONAL is not false in mycelium-core/src/tls.rs; this script checks the registered arc"
  exit 1
fi
work=$(mktemp -d)
node_pid=""
cleanup() {
  if [[ -n "$node_pid" ]]; then kill "$node_pid" 2>/dev/null || true; wait "$node_pid" 2>/dev/null || true; fi
  rm -rf -- "${work:?}/ca" "${work:?}/out" "${work:?}/home" "${work:?}/certs" "${work:?}/data"
  rm -f -- "${work:?}/k.pem" "${work:?}/pub.pem" "${work:?}/err" "${work:?}/table.toml" "${work:?}/doctor" \
    "${work:?}/node.toml" "${work:?}/node.log" "${work:?}/answer" "${work:?}/dev.err" "${work:?}/text"
  rmdir -- "$work"
}
trap cleanup EXIT
"$bin" tls ca --out "$work/ca" >/dev/null 2>&1
openssl ecparam -name prime256v1 -genkey -noout -out "$work/k.pem" 2>/dev/null
openssl ec -in "$work/k.pem" -pubout -out "$work/pub.pem" 2>/dev/null
set +e
"$bin" tls issue --ca-dir "$work/ca" --client dev --consent --public-key "$work/pub.pem" --grade tty \
  --issuer fleet --out "$work/out" 2>"$work/err" >/dev/null
code=$?
set -e
cert="$work/out/consent-fleet-dev.cert.pem"
if [[ $code -ne 0 ]] || [[ ! -e "$cert" ]]; then
  echo "::error::a shipped-configuration binary did not issue a consent certificate (exit $code): $(cat "$work/err")"
  exit 1
fi
openssl x509 -in "$cert" -noout -text >"$work/text" 2>&1
if ! grep -q "1.3.6.1.4.1.67762.7.1" "$work/text" || grep -q "32473" "$work/text"; then
  echo "::error::the consent certificate does not carry its grade under the registered arc 1.3.6.1.4.1.67762.7.1 alone: $(grep -A1 '1.3.6.1.4.1' "$work/text")"
  exit 1
fi
echo "check-shipped-consent-refusal: issued, exit 0, the grade under $(grep -m1 -o '1.3.6.1.4.1.67762.7.1' "$work/text")"

# 2. The consent principals table: `doctor` runs `start()`'s preflight and prints its refusal. The entry is a valid
#    one (it names its grade, as `validate()` requires), so the refusal is the build's, not a malformed table's.
port="${CONSENT_CHECK_PORT:-14461}"  # below 16000 (testing.md § Ports)
http=$((port + 1))
printf 'bind_port = %s\nhttp_port = %s\n[[gateway_consent_principals]]\nname = "dev"\nscopes = ["grant:issue"]\nsigned_with = "tty"\n[persistence]\nbase_path = "%s"\n' "$port" "$http" "$work/data" > "$work/table.toml"
set +e
"$bin" doctor "$work/table.toml" > "$work/doctor" 2>&1
code=$?
set -e
if [[ $code -ne 0 ]] || ! grep -qx "start(): would start" "$work/doctor"; then
  echo "::error::a shipped-configuration binary would not start with a gateway_consent_principals table (doctor exit $code): $(cat "$work/doctor")"
  exit 1
fi
echo "check-shipped-consent-refusal: doctor exit 0, start(): would start, with a gateway_consent_principals table"

# 3. The decision door. The decider is a consent principal; the body names this node's fleet, its grade and a `shown` block, the
#    key is step 1's and the signature filler of a possible length, so the door gets past the gate and the
#    body's checks, reads the P-256 key, and refuses the signature: `403 not_the_decider`. The node has a [tls] identity,
#    without which the door would answer `unverifiable` first.
printf 'bind_port = %s\nhttp_port = %s\ngateway_identity_issuer = "fleet"\n[[gateway_named_tokens]]\nname = "relay"\ntoken = "relay-secret"\nscopes = ["grant:relay"]\n[tls]\nauto_cert_dir = "%s"\n' "$port" "$http" "$work/certs" > "$work/node.toml"
"$bin" -c "$work/node.toml" > "$work/node.log" 2>&1 &
node_pid=$!
echo "check-shipped-consent-refusal: started a node, pid $node_pid, on 127.0.0.1:$port (gateway $http)"
up=0
for _ in $(seq 1 100); do
  if curl -fs -o /dev/null "http://127.0.0.1:$http/health"; then up=1; break; fi
  if ! kill -0 "$node_pid" 2>/dev/null; then break; fi
  sleep 0.2
done
if [[ $up -ne 1 ]]; then
  echo "::error::the node did not serve /health on 127.0.0.1:$http: $(tail -5 "$work/node.log")"
  exit 1
fi
# The key's point, the last 65 bytes of its SPKI; the signature's suite byte (2, P-256), a key hint and 70 bytes of filler.
k=$(openssl ec -in "$work/k.pem" -pubout -outform DER 2>/dev/null | tail -c 65 | base64 | tr -d '\n')
sig=$({ printf '\002'; head -c 78 /dev/zero; } | base64 | tr -d '\n')
fleet=$("$bin" tls show "$work/certs/ca-cert.pem" | sed -n 's/^ *fleet[: ]*\([0-9a-f]\{64\}\).*/\1/p' | head -1)
shown='{"tool":"weather.forecast","resource":"tool:weather.forecast@127.0.0.1","arguments_digest":"00","request_expires_at_ms":1}'
body=$(printf '{"decision":"issue","ttl_secs":60,"signed":{"f":"%s","decider":"consent:fleet/dev","node":"127.0.0.1:%s","agent":"token:fleet/forecaster","request":"r1","t":1,"k":"%s","sig":"%s","grade":"tty","shown":%s}}' "$fleet" "$port" "$k" "$sig" "$shown")
status=$(curl -s -o "$work/answer" -w '%{http_code}' -X POST -H 'Authorization: Bearer relay-secret' -H 'content-type: application/json' \
  --data "$body" "http://127.0.0.1:$http/gateway/grants/token%3Afleet%2Fforecaster/r1")
kill "$node_pid" 2>/dev/null || true
wait "$node_pid" 2>/dev/null || true
echo "check-shipped-consent-refusal: stopped the node, pid $node_pid"
node_pid=""
if [[ "$status" != "403" ]] || ! grep -q '"not_the_decider"' "$work/answer"; then
  echo "::error::a shipped-configuration node did not judge a filler consent decision's P-256 signature (want 403 not_the_decider, got HTTP $status): $(cat "$work/answer")"
  exit 1
fi
echo "check-shipped-consent-refusal: the door read the consent key and refused the filler signature, HTTP 403 not_the_decider: $(cat "$work/answer")"

# 4. `dev consent key`: the developer's side creates a consent key under the home it was given.
set +e
HOME="$work/home" XDG_DATA_HOME="" "$bin" dev consent key --issuer fleet --name dev 2>"$work/dev.err" >/dev/null
code=$?
set -e
if [[ $code -ne 0 ]] || grep -q "consent_grade_oid_provisional" "$work/dev.err" || [[ ! -e "$work/home" ]]; then
  echo "::error::a shipped-configuration binary did not create a consent key with \`dev consent key\` (exit $code): $(cat "$work/dev.err")"
  exit 1
fi
echo "check-shipped-consent-refusal: dev consent key created a key, exit 0"
