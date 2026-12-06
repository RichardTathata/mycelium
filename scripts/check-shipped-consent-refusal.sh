#!/usr/bin/env bash
# A binary built as it ships issues and reads consent certificates under the registered arc (identity-and-lifecycle
# I7; the registered IANA PEN 67762 — docs/reference/oid-arcs.md). Until then the grade extension's OID was the
# provisional 1.3.6.1.4.1.32473.7.1, and this script checked that the shipped binary refused each of four paths by
# name (`consent_grade_oid_provisional`; #800's review, check 4 and finding 2). The name is kept, for the plan's and
# the deprecations' references; what it checks now is that none of the four refuses for the OID:
#   1. `tls issue --consent`: a consent certificate is issued, carrying the grade under 1.3.6.1.4.1.67762.7.1 and
#      nothing under the retired arc;
#   2. `gateway_consent_principals`: `mycelium doctor` — which says what `start()` would — no longer refuses the table
#      for the build;
#   3. the grant decision door: a running node does not answer a consent principal's decision
#      `consent_grade_oid_provisional` (the body's key and signature are filler, so it is refused for another reason);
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
  rm -rf -- "${work:?}/ca" "${work:?}/out" "${work:?}/home"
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
printf 'bind_port = %s\nhttp_port = %s\n[[gateway_consent_principals]]\nname = "dev"\nscopes = ["grant:issue"]\nsigned_with = "tty"\n' "$port" "$http" > "$work/table.toml"
set +e
"$bin" doctor "$work/table.toml" > "$work/doctor" 2>&1
set -e
if grep -q "consent certificates are not read by this build" "$work/doctor"; then
  echo "::error::a shipped-configuration binary refuses a gateway_consent_principals table for the build: $(cat "$work/doctor")"
  exit 1
fi
echo "check-shipped-consent-refusal: gateway_consent_principals not refused for the build"

# 3. The decision door. The decider is a consent principal; the key and signature are filler of the right lengths, so
#    the door refuses it — for the filler (no consent key is published, the body names nothing it was shown), never
#    for the grade's OID, which a shipped build now reads.
printf 'bind_port = %s\nhttp_port = %s\ngateway_identity_issuer = "fleet"\n[[gateway_named_tokens]]\nname = "relay"\ntoken = "relay-secret"\nscopes = ["grant:relay"]\n' "$port" "$http" > "$work/node.toml"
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
k=$(head -c 65 /dev/zero | base64 | tr -d '\n')
sig=$(head -c 70 /dev/zero | base64 | tr -d '\n')
body=$(printf '{"decision":"issue","ttl_secs":60,"signed":{"decider":"consent:fleet/dev","node":"127.0.0.1:%s","agent":"token:fleet/forecaster","request":"r1","t":1,"k":"%s","sig":"%s","grade":"tty"}}' "$port" "$k" "$sig")
status=$(curl -s -o "$work/answer" -w '%{http_code}' -X POST -H 'Authorization: Bearer relay-secret' -H 'content-type: application/json' \
  --data "$body" "http://127.0.0.1:$http/gateway/grants/token%3Afleet%2Fforecaster/r1")
kill "$node_pid" 2>/dev/null || true
wait "$node_pid" 2>/dev/null || true
echo "check-shipped-consent-refusal: stopped the node, pid $node_pid"
node_pid=""
if [[ "$status" != 4* ]] || grep -q 'consent_grade_oid_provisional' "$work/answer"; then
  echo "::error::a shipped-configuration node answered a filler consent decision HTTP $status, or refused it for the grade's OID: $(cat "$work/answer")"
  exit 1
fi
echo "check-shipped-consent-refusal: a filler consent decision refused at the door, not for the OID, HTTP $status: $(cat "$work/answer")"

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
