#!/usr/bin/env bash
# Build the sample component of the first example. CI builds it again and compares, so the committed file is this source:
# the compiler is named, the lock file is committed, and no path of the machine that builds it stays in the bytes.
#
#   build.sh            write ../seeds_lookup_component.wasm. Then bring the catalogue line in templates/seed-library/library/
#                       manifest up to date: the test the_seed_library_scaffold_names_the_sample_component… prints it
#   build.sh --check    build, and fail if the bytes differ from the committed file
set -euo pipefail
case "$#:${1:-}" in 0:|1:--check) ;; *) echo "usage: build.sh [--check]" >&2; exit 2 ;; esac
cd "$(dirname "$0")"
TOOLCHAIN=1.97.0
rustup target add --toolchain "$TOOLCHAIN" wasm32-wasip2
unset CARGO_TARGET_DIR CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS
sysroot=$(rustc "+$TOOLCHAIN" --print sysroot)
export CARGO_INCREMENTAL=0
export RUSTFLAGS="--remap-path-prefix=$PWD=/src --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$sysroot=/rust"
cargo "+$TOOLCHAIN" build --release --locked --target wasm32-wasip2 --target-dir target   # here, whatever a cargo configuration says
built=target/wasm32-wasip2/release/seeds_lookup_component.wasm
if [ "${1:-}" = --check ]; then
  cmp "$built" ../seeds_lookup_component.wasm || { echo "the committed component is not what its source builds"; exit 1; }
  echo "the committed component is what its source builds"
else
  cp "$built" ../seeds_lookup_component.wasm
  echo "wrote ../seeds_lookup_component.wasm ($(wc -c < ../seeds_lookup_component.wasm) bytes)"
fi
