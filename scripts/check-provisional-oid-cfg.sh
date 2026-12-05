#!/usr/bin/env bash
# The provisional OID features cannot be enabled by accident (the maintainer's decision of 2026-12-04, which narrowed
# the release blocker of decision (e), 2026-11-15; RELEASING.md § 2).
#
# WHY IT EXISTS
#   `provisional-consent-grade` (identity-and-lifecycle I7) and `provisional-ca-generation` (I2) let a build issue and
#   read certificates under a documentation-PEN placeholder OID. Mycelium is a library: a downstream crate can turn
#   either feature on. So mycelium-core refuses to compile with either feature unless the build also passes
#   `--cfg mycelium_unstable_provisional_oids` (a `compile_error!` in mycelium-core/src/lib.rs that names the cfg).
#   This script shows that refusal and its way out, for each feature:
#     - `cargo check -p mycelium-core --features <f>` without the cfg fails, and its error names the cfg;
#     - the same with the cfg succeeds.
#   Cargo runs with `--color never`, so the error is matched as text whatever CARGO_TERM_COLOR says (CI sets
#   `always`). The cfg is stripped from, or appended to, whatever RUSTFLAGS the caller has (CI's jobs set it), never replacing
#   other flags. A target directory of its own keeps the two flag sets out of the caller's build cache.
#
# USAGE
#   scripts/check-provisional-oid-cfg.sh
set -euo pipefail
cd "$(dirname "$0")/.."

cfg=mycelium_unstable_provisional_oids
# The caller's flags without the cfg (CI's jobs that build the provisional lines carry it).
without=" ${RUSTFLAGS:-} "
without=${without// --cfg $cfg / }
without=$(echo "$without" | sed -e 's/^ *//' -e 's/ *$//')
with="${without:+$without }--cfg $cfg"
target="${CARGO_TARGET_DIR:-target}/provisional-oid-cfg"

ok=1
for f in provisional-consent-grade provisional-ca-generation; do
  if out=$(RUSTFLAGS="$without" cargo check -q --color never -p mycelium-core --features "$f" --target-dir "$target" 2>&1); then
    echo "::error::check-provisional-oid-cfg: mycelium-core compiled with \`$f\` and without \`--cfg $cfg\`"
    ok=0
  elif ! grep -q "^error: .*$cfg" <<<"$out"; then
    echo "::error::check-provisional-oid-cfg: mycelium-core with \`$f\` and without the cfg failed, but not by the compile_error naming \`$cfg\`:"
    echo "$out" | tail -20
    ok=0
  else
    echo "check-provisional-oid-cfg: \`$f\` without the cfg is refused by name"
  fi
done
for f in provisional-consent-grade provisional-ca-generation; do
  if out=$(RUSTFLAGS="$with" cargo check -q --color never -p mycelium-core --features "$f" --target-dir "$target" 2>&1); then
    echo "check-provisional-oid-cfg: \`$f\` with \`--cfg $cfg\` compiles"
  else
    echo "::error::check-provisional-oid-cfg: mycelium-core with \`$f\` and \`--cfg $cfg\` did not compile:"
    echo "$out" | tail -20
    ok=0
  fi
done
if [[ $ok == 1 ]]; then echo "check-provisional-oid-cfg: ok (4 builds)"; else exit 1; fi
