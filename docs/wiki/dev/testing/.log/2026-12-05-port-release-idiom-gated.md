## [2026-12-05] ingest | #897: the bind-`:0`-and-release idiom came back in 42 sites; now gated

`tests/causal_closure.rs` failed once in the v2.41.0 release gates with `Io(Os { code: 48, kind: AddrInUse })` at a
node's start. Its `free_port()` bound `127.0.0.1:0`, read the port and dropped the listener; the number is in the OS
ephemeral range, where every outbound connection draws its source port, so something else can hold it before the node
binds. [testing.md](../testing.md) had recorded the idiom as gone from `tests/` (Run 39), but nothing enforced it.

Enumerated (the gate's own scan of origin/main, plus a review of every `bind("127.0.0.1:0")` and `free_port`):
42 release sites — root `tests/` (2), companion tests and unit tests (`mycelium-reason` 16, `mycelium-wiki` 6,
`mycelium-agentfacts` 3, the gateway-free and tls-free crates 2), `mycelium-core`'s dead-port tests (writer 3, swim 1),
examples (6, plus `examples/coop`'s `alloc_ports`), and two shell harnesses' Python one-liners. Listeners a test keeps
and serves on were left alone.

Fixed: `alloc_port` where `test-util` is reachable (the gateway-free and tls-free crates gain it as a dev-dependency
feature; `test-util = []` turns nothing else on); `tests/support/ports.rs`, included by `#[path]`, for the root crate's
tests and the examples; a free port below the ephemeral range for a port that must refuse (`refusing_port`; a
socket held bound and never listening was tried first and fails on macOS, which drops the SYN rather than refusing
it), a held never-read UDP socket for a SWIM node that must not answer; a 16000..32000 bind-verified pick in the two scripts.

Evidence: `scripts/check-port-release.py` names 42 lines on origin/main (41 of the sites — not `examples/coop`'s, a
shape it states it cannot see — and a deliberately held socket in `mycelium-wasm-host/src/stem.rs`, now marked
`port-release: kept`) and none after; its
`--self-test` plants seven shapes. The mechanism test forces the pick the kernel could make — another socket listening
on the released number — and the node's start fails with `AddrInUse`; the unforced race was not reproduced. A first
version planted an outbound connection holding the number as its source port: on macOS the node started anyway (its
listener sets `SO_REUSEADDR` and `SO_REUSEPORT`, which pass a connected socket there), so the macOS `code: 48` in the
release gates was most likely another listener handed the same number; on Linux the outbound case blocks too (#893). Left for #895: the in-process tests that dial fixed dead ports in the ephemeral range
(`src/lib_tests.rs` 40000–41999, `mycelium-reason/tests/reason.rs` 59999) and the writer's self-connect guard.
