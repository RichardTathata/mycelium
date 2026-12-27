#!/usr/bin/env bash
# The whole scope of mycelium_model::store, which is too long for CI: ./mycelium-model/store-scope.sh > out.txt
# COMPLETE: every reachable state. PARTIAL: stopped by the clock (SECS for each line), not a pass.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cargo build -q -p mycelium-model --release --bin store --manifest-path "$here/../Cargo.toml"
bin=${CARGO_TARGET_DIR:-$here/../target}/release/store
export SECS=${SECS:-300}
while read -r line; do
    [[ -z $line || $line = \#* ]] && continue
    read -ra words <<< "$line"
    if [[ ${words[0]} = LIVE ]]; then LIVE=1 "$bin" "${words[@]:1}"; else "$bin" "${words[@]}"; fi
done < "${1:-$here/store-scope.txt}"
