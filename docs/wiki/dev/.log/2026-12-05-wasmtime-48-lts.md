## [2026-12-05] ingest | wasmtime 49.0.7 → 48.0.11, the LTS line (RUSTSEC-2026-0633 to -0648)

- Fourteen wasmtime advisories published 2026-12-04 (RUSTSEC-2026-0633 to -0643, -0646 to -0648) turned
  `Dependency audit (RUSTSEC)` red on every PR. None has a 49.x fix: the fixed releases are 51.0.1, 50.0.4, 48.0.11
  and 36.0.24.
- 50.x and 51.x declare `rust-version = 1.97.0`, above the workspace's pinned 1.96.0 (`rust-toolchain.toml`, bumped
  only in its own PR). 48 is wasmtime's LTS line (`rust-version = 1.95.0`), so the host moved down a major to
  48.0.11, with no source change. 51.0.1 also built the host unchanged, on 1.97.0, so moving to the current line
  later needs only the toolchain bump.
- The `default` feature set of 48.0.11, 50.0.4 and 51.0.1 equals 49.0.7's, so the explicit list (every default but
  `cache`) is unchanged. The four zstd advisories the manifest called unfixed are fixed upstream; CI never ignored
  them (`cache` off keeps zstd out of the tree), so there was no ignore entry to remove.
- Six reachable or treated as reachable: the Cranelift miscompiles -0634 and -0637, the fuel bypass -0638 (metered
  hosts), the Spectre gap -0639 (through memory64), and two guest-triggered panics, -0646 and -0647, which abort a
  release build (`panic = "abort"`). The other eight need a call hook, a host re-entry, a host resource destructor,
  a GC host API, a non-exported module instantiated by the embedder, a WASI 0.3 stream consumer or a zero-sized
  WIT list type, and the host has none of these. The table is in `CHANGELOG.md`, Unreleased, Security.

Lesson: wasmtime's MSRV moves up with each major, and the toolchain is pinned. A security fix can then exist only above
the pinned toolchain. The LTS line (every twelfth major: 24, 36, 48) gets the same fixes without a toolchain bump.
Check `rust-version` in the crates index before choosing the target release.

Pages: none. Repo: `mycelium-wasm-host/Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`,
`docs/plans/rust-ecosystem-watch.md` (W4).
