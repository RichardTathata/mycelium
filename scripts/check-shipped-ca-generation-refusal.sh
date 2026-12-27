#!/usr/bin/env bash
# A binary built as it ships reads and writes the `caGeneration` extension under the registered arc, and refuses, by
# name, a CA carrying it under the retired documentation-PEN arc (identity-and-lifecycle I2; the maintainer's decision
# (e); the registered IANA PEN 67762, 2026-11-24 — docs/reference/oid-arcs.md). The rules are unit-tested
# (`a_ca_under_the_retired_arc_is_not_read_as_a_generation`, `the_registered_ca_generation_oid_and_its_encoding_are_pinned`),
# but a test build is a test build: only a binary built without `provisional-ca-generation` shows what ships. CI's Eve
# fleet job runs this against the release's NODE_FEATURES binary.
#
# Until 2026-11-24 the extension's OID was the provisional 1.3.6.1.4.1.32473.2.1 and this script checked that the
# shipped binary refused it everywhere. Now:
#   1. A CA carrying the extension under the retired arc 1.3.6.1.4.1.32473.2.1 — as a test build minted before the
#      registration, or anyone holding a CA key with openssl — is refused by name when the binary issues under it (the
#      issuer reads its CA as every node reads its roots, `ca_cert_to_der`), and nothing is written: never read as
#      generation 0, which would leave legacy open (R1).
#   2. `mycelium tls commit` commits: it writes the successor and the old CA's `ca-commit.pem`, and the successor carries
#      the extension under 1.3.6.1.4.1.67762.2.1, generation 1, and nothing under the retired arc.
#   3. The binary issues a node certificate under that successor (it reads its own generation-1 CA).
#
# Since 3.0 a CA must also carry the fleet marker (1.3.6.1.4.1.67762.2.2), so refusing a CA without one could hide that
# the retired arc is no longer refused. So:
#   4. The fleet CA this binary minted, made again with openssl over the same key and with the same marker, is taken: the
#      binary issues under it. The same with the retired arc beside the marker is refused by name, and the same without
#      the marker is refused as a CA not made for Mycelium 3.0. Nothing is written for either.
#
# USAGE: scripts/check-shipped-ca-generation-refusal.sh <path to a mycelium binary built without provisional-ca-generation>
set -euo pipefail
bin="${1:?usage: $0 <mycelium binary>}"
if ! grep -qE '^pub const CA_GENERATION_OID_IS_PROVISIONAL: bool = false;' mycelium-core/src/tls.rs; then
  echo "::error::check-shipped-ca-generation-refusal: CA_GENERATION_OID_IS_PROVISIONAL is not false in mycelium-core/src/tls.rs; this script checks the registered arc"
  exit 1
fi
work=$(mktemp -d)
cleanup() { rm -rf -- "${work:?}/ca" "${work:?}/out" "${work:?}/fleet" "${work:?}/successor" "${work:?}/out2" "${work:?}/again"; rm -f -- "${work:?}/err" "${work:?}/text"; rmdir -- "$work"; }
trap cleanup EXIT

# 1. The retired arc, written with openssl.
mkdir -p "$work/ca"
openssl genpkey -algorithm ed25519 -out "$work/ca/ca-key.pem" 2>/dev/null
openssl req -x509 -new -key "$work/ca/ca-key.pem" -subj "/CN=Mycelium fleet 0000000000000007 CA generation 1" -days 3650 \
  -addext "basicConstraints=critical,CA:TRUE" -addext "1.3.6.1.4.1.32473.2.1=DER:02:01:01" -out "$work/ca/ca-cert.pem" 2>/dev/null
set +e
"$bin" tls issue --ca-dir "$work/ca" --node 127.0.0.1:7960 --out "$work/out" 2>"$work/err" >/dev/null
code=$?
set -e
if [[ $code -eq 0 ]] || ! grep -q "1.3.6.1.4.1.32473.2.1" "$work/err" || ! grep -q "retired" "$work/err" || [[ -e "$work/out" ]]; then
  echo "::error::a shipped-configuration binary issued under, or did not refuse by name, a CA carrying caGeneration under the retired arc (exit $code): $(cat "$work/err")"
  exit 1
fi
echo "check-shipped-ca-generation-refusal: the retired arc refused by name, exit $code, nothing written: $(cat "$work/err")"

# 2. `tls commit`: the fleet CA this binary mints (generation 0) commits to a successor (generation 1).
"$bin" tls ca --out "$work/fleet" >/dev/null 2>"$work/err" || { echo "::error::tls ca failed: $(cat "$work/err")"; exit 1; }
set +e
"$bin" tls commit --ca-dir "$work/fleet" --successor "$work/successor" 2>"$work/err" >/dev/null
code=$?
set -e
if [[ $code -ne 0 ]] || [[ ! -e "$work/successor/ca-cert.pem" ]] || [[ ! -e "$work/fleet/ca-commit.pem" ]]; then
  echo "::error::a shipped-configuration binary did not commit to a successor (exit $code): $(cat "$work/err")"
  exit 1
fi
openssl x509 -in "$work/successor/ca-cert.pem" -noout -text >"$work/text" 2>&1
if ! grep -q "1.3.6.1.4.1.67762.2.1" "$work/text" || grep -q "32473" "$work/text"; then
  echo "::error::the successor does not carry caGeneration under the registered arc 1.3.6.1.4.1.67762.2.1 alone: $(grep -A1 '1.3.6.1.4.1' "$work/text")"
  exit 1
fi
echo "check-shipped-ca-generation-refusal: tls commit committed; the successor carries $(grep -m1 -o '1.3.6.1.4.1.67762.2.1' "$work/text")"

# 3. The successor issues.
"$bin" tls issue --ca-dir "$work/successor" --node 127.0.0.1:7961 --out "$work/out2" >/dev/null 2>"$work/err" \
  || { echo "::error::a shipped-configuration binary did not issue under its generation-1 successor: $(cat "$work/err")"; exit 1; }
[[ -e "$work/out2/127_0_0_1_7961.cert.pem" ]] || { echo "::error::no node certificate under the successor"; exit 1; }
echo "check-shipped-ca-generation-refusal: issued under the generation-1 successor"

# 4. The fleet CA again, from openssl: the marker is read, and each refusal is for its own reason.
again() { # again <name> <extra -addext arguments…>: the certificate over the fleet CA's key, and that key file beside it
  mkdir -p "$work/again/$1"
  cp "$work/fleet/ca-key.pem" "$work/again/$1/ca-key.pem"
  openssl req -x509 -new -key "$work/fleet/ca-key.pem" -subj "/CN=$subject" -days 3650 \
    -addext "basicConstraints=critical,CA:TRUE" "${@:2}" -out "$work/again/$1/ca-cert.pem" 2>"$work/err" \
    || { echo "::error::openssl did not make the CA again ($1): $(cat "$work/err")"; exit 1; }
}
issue_again() { "$bin" tls issue --ca-dir "$work/again/$1" --node 127.0.0.1:7962 --out "$work/again/$1-out" 2>"$work/err" >/dev/null; }
subject=$(openssl x509 -in "$work/fleet/ca-cert.pem" -noout -subject -nameopt multiline | sed -n 's/^ *commonName *= //p')
der=$(openssl x509 -in "$work/fleet/ca-cert.pem" -outform DER | od -An -v -tx1 | tr -d ' \n')
# The OID, then its OCTET STRING: 0x07cd = 1997 bytes, the marker's one length.
marker=${der#*060a2b060104018491320202048207cd}
[[ "$marker" != "$der" ]] || { echo "::error::the minted fleet CA carries no 1.3.6.1.4.1.67762.2.2 of the expected length"; exit 1; }
marker=${marker:0:3994}
again marked -addext "1.3.6.1.4.1.67762.2.2=DER:$marker"
issue_again marked || { echo "::error::plant: the binary did not issue under its own CA made again with openssl: $(cat "$work/err")"; exit 1; }
again retired -addext "1.3.6.1.4.1.67762.2.2=DER:$marker" -addext "1.3.6.1.4.1.32473.2.1=DER:02:01:01"
if issue_again retired || ! grep -q "1.3.6.1.4.1.32473.2.1" "$work/err" || ! grep -q "retired" "$work/err" || [[ -e "$work/again/retired-out" ]]; then
  echo "::error::a shipped-configuration binary issued under, or did not refuse by name, a marked CA carrying the retired arc: $(cat "$work/err")"
  exit 1
fi
again unmarked
if issue_again unmarked || ! grep -q "not made for Mycelium 3.0" "$work/err" || [[ -e "$work/again/unmarked-out" ]]; then
  echo "::error::a shipped-configuration binary issued under, or did not refuse by name, a CA without the fleet marker: $(cat "$work/err")"
  exit 1
fi
echo "check-shipped-ca-generation-refusal: the fleet CA made again with openssl issues; with the retired arc, and without the marker, each is refused by name"
