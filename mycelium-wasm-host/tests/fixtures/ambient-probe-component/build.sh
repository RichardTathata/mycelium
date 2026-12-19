#!/usr/bin/env bash
# Regenerate the committed ambient_probe_component.wasm fixture.
# Requires: rustup target add wasm32-wasip2
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --target wasm32-wasip2
cp target/wasm32-wasip2/release/ambient_probe_component.wasm ../ambient_probe_component.wasm
echo "wrote ../ambient_probe_component.wasm ($(wc -c < ../ambient_probe_component.wasm) bytes)"
