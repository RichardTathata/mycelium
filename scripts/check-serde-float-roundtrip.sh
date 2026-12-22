#!/usr/bin/env bash
# A shipped build parses JSON numbers exactly: serde_json's `float_roundtrip` feature is on in the normal dependency
# graph, not only in test builds.
#
# WHY IT EXISTS
#   Without `float_roundtrip`, serde_json's fast float path rounds some 17-significant-digit decimals one ulp away from
#   the nearest double: `95728.27934372761` reads as 0x40f75f04783120e6, where Rust's `str::parse`, Python and
#   ECMAScript read 0x40f75f04783120e7. An RFC 8785 arguments digest (identity-and-lifecycle I3) that a Python or
#   TypeScript SDK computed over such a float is then not reproduced by the gateway after it parses the arguments,
#   and the request is refused as a possession mismatch; `dev`'s stored-prompt lookup and the grant issue door, which
#   re-parse stored arguments, refuse a genuine request `arguments_unverified`.
#
# WHY A SCRIPT AND NOT ONLY A TEST
#   Every test build has the feature: the dev-dependency `jsonschema` enables it, and Cargo unifies a dev-dependency's
#   features into the test build. A unit test pinning the parse (`serde_json_parses_floats_to_the_nearest_double` in
#   `src/agent/client_sig.rs`) passes whether or not a shipped build has it. `cargo tree -e normal` resolves the graph a
#   plain `cargo build` uses, without dev-dependencies, so this script sees what ships.
#
# WHAT IT CHECKS
#   For each (package, feature set) below, the normal-edge feature tree of serde_json names `float_roundtrip`. Each
#   package is resolved alone (not `--workspace`, which would unify the members' features and mask one that lacks it).
#   The root-crate lines pass through `mycelium-core`'s entry whatever the root manifest's own entry says: they guard
#   the dependency graph a shipped `mycelium` resolves, not the root entry itself.
#
# USAGE: scripts/check-serde-float-roundtrip.sh
set -euo pipefail
cd "$(dirname "$0")/.."

checks=(
  "mycelium"
  "mycelium --no-default-features"
  "mycelium --all-features"
  "mycelium-core"
  "mycelium-core --no-default-features"
  "mycelium-core --all-features"
  "mycelium-wasm-host"
  "mycelium-wasm-host --all-features"
  # The companions re-render a parsed value to verify it (#933): the AgentFacts verifier renders a fetched document
  # in RFC 8785 and in serde_json's form, and a pre-#933 trace anchor is rehashed over serde_json's rendering of the
  # replayed records, so each must read the writer's double.
  "mycelium-agentfacts"
  "mycelium-reason"
  "mycelium-reason --all-features"
)

fail=0
for c in "${checks[@]}"; do
  read -r -a args <<<"$c"
  pkg="${args[0]}"
  tree=$(cargo tree --locked -p "$pkg" "${args[@]:1}" -e normal,features -i serde_json 2>&1) || {
    echo "::error::check-serde-float-roundtrip: cargo tree failed for '$c': $tree"
    fail=1
    continue
  }
  if grep -q 'serde_json feature "float_roundtrip"' <<<"$tree"; then
    echo "check-serde-float-roundtrip: $c: float_roundtrip on"
  else
    echo "::error::check-serde-float-roundtrip: $c: serde_json is built without float_roundtrip in the normal graph; a shipped build parses some JSON floats one ulp off, and an RFC 8785 arguments digest an SDK computed is not reproduced (identity-and-lifecycle I3)"
    fail=1
  fi
done
exit "$fail"
