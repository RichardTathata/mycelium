# Contributing

Thank you for helping. Small is good: a change that mends one thing is easy to read. For a new feature, or a change of how things are built, please open an issue first, so that we can talk before you write much.

## First: the agreement

**Before we merge your first pull request, you sign the [contributor agreement](CLA.md).** A bot asks you when you open it.

Mycelium has two licences: AGPL-3.0 for open source, and a commercial one. To offer both, the project needs the right to license your work under both. You keep your copyright. You give the project a permanent, free licence to use, change and
pass on your contribution, under any licence.

## What we like to get

- a mend for a bug, with a way to see the bug;
- a clearer page, or a mistake in one;
- an example of something that Mycelium can do;
- a test for something that has none;
- something made faster, with the measurement.

[The roadmap](ROADMAP.md) shows what we work on. If you would like to do one of these things, ask first, so that it is not done twice.

A weakness in security does not belong in an issue: see [the security policy](SECURITY.md).

## How it goes

1. Fork the repository, and make a branch from `main`.
2. Make your change, with a test. For a bug, write the test first and see it fail.
3. Run `make check`.
4. Write what changed, and why, in `CHANGELOG.md` under `[Unreleased]`.
5. Open the pull request. Its template asks for what the reviewer needs.

## Build and test

`rust-toolchain.toml` picks the right Rust for you. `make check` also needs Python 3.11 or newer.

```sh
cargo build --lib                          # the library
cargo build --bin mycelium                 # the node

make check                                 # before each push: clippy in all forms CI uses, and the checks of the repository
make check-full                            # the same, and all tests
make test                                  # four nodes in containers. Needs Docker
```

For `make check-full` the Python tests want this first, in a virtual environment:

```sh
pip install -e './mycelium-py[typed]' -e langgraph-checkpoint-mycelium pytest pytest-asyncio langgraph httpx-sse
```

If you changed how nodes connect, write or store, also run `make test-scale`, with 100 nodes, and `make test-scale-resilience`. They need much memory and about ten minutes.

### How we check a change

We check a change against all that it touches, and not against its description. [The five rules](docs/wiki/dev/testing/verification-policy.md), in short:

- **List every place** that reads or writes the same thing before you mend one of them, and test each.
- **Show the proof.** Something counts as done when a test or the code is quoted beside it.
- **CI finds the tests by itself.** Nobody keeps a list of them.
- **Somebody else tries to break it** before it is merged.
- **The page changes with the feature.** Each feature has a page under [`docs/features/`](docs/features/README.md) and an entry in its `registry.toml`. If your change leaves the page true, say why.

### Adding a test or an example so CI runs it

CI collects tests by discovery, and `make check` fails on either omission below — `check-test-inventory.py`
for tests, `check-example-matrix.py` for examples.

- **A Rust integration test** goes in `tests/` (or the crate's own `tests/`); CI runs `--test '*'`, so never
  add it to a list.
- **A test that needs `gateway` or `tls` off** goes in `mycelium-gateway-free-tests` or
  `mycelium-tls-free-tests`: the root crate's dev-dependencies turn both features back on in every other test
  build, so a `#[cfg(not(feature = "gateway"))]` test in the root crate never runs.
- **A test that needs a live node** skips itself without one and reads its `*_LIVE_REQUIRED` guard
  (`MYCELIUM_LIVE_REQUIRED`, `MYCELIUM_REASON_LIVE_REQUIRED`); set the guard in the CI step that starts the
  node, so a missing node fails there instead of skipping.
- **A script-style suite** answers `--list` with one `@@case-list@@ <suite>::<case>` line per case and prints
  `@@case@@ <suite>::<case>` as each case starts — the `test-coverage` job reads those lines.
- **An example CI runs** is written `scripts/example-case.sh cargo run --example NAME` in the workflow, and its
  CI cell in [`examples/README.md`](examples/README.md) is ✓ (an every-change workflow), ✓ᵖ
  (`cluster-suites.yml`, path-filtered) or · (not run).
- **A deliberate exclusion** goes in `scripts/test-coverage-exceptions.txt`, with its reason.

### How to write a test

- **Wait for the thing, and not for a time.** Look again and again until it is there: `for _ in 0..40 { if condition { break; } sleep(50ms) }`. A fixed `sleep(500ms)` fails on a slow machine, and tells nobody why.
- **For a vote, every node needs a listener.** Without one, a node does not answer, and the vote runs out of time. [The pattern to copy](docs/wiki/dev/testing/testing.md#multi-node-consensus-tests-need-listeners-everywhere).
- **A unit test opens no real connections.** If it does, it belongs in `tests/`.

## How we write code

- **A comment says why**, where that is not plain to see: a hidden limit, a trap, a way around a bug. What the code does, its names should say. No TODO: open an issue.
- **No `unwrap()` outside tests.** Return an error with `?`. If it can truly never fail, write `.expect("infallible: <reason>")`, with the reason.
- **No `unsafe`.** The crate forbids it.
- **Use the error type of the part you work in**, such as `ConsistencyError` or `RpcError`, with a variant of its own for each case. A caller must not have to read a text to know what happened.
- **Atomics:** follow [the rules for memory ordering](docs/wiki/dev/concurrency/lock-free-and-atomics.md#memory-ordering-policy-for-atomics). `SeqCst` needs a named data race as its reason.

## Layer rules

Mycelium is built in three layers. Each layer writes to its own key prefix in the gossip
KV store — the namespace table in `src/lib.rs` is canon; this table summarises it. Respect this separation:

| Layer | Key prefix | Notes |
|-------|-----------|-------|
| I — KV | raw user keys | Substrate; no signal mesh, no consensus |
| II — Signals | none of its own | Signals travel as wire messages, not KV keys; reads Layer I |
| III — Consensus | `consensus/` | Builds on both layers |
| Capability | `cap/`, `gcap/`, `sys/load/` | Reads and writes its own prefix only |

We do not merge a change that writes a `cap/` key from the code of Layer I.

## Wire protocol

A node speaks one version of the mesh's frames. When a frame's bytes may change, and when that takes a new number, is
written at `WIRE_VERSION` in `mycelium-core/src/framing.rs`: read it first.

1. Change `tests/fixtures/wire/generate.py`, which lays out every frame, datagram, consensus message and caller envelope without using
   Mycelium's code, and run it. It prints the digest for `WIRE_DIGEST`, beside `WIRE_VERSION`; run it too after a change to
   `tests/fixtures/sig-v3/`, whose signed bytes the digest covers. The encoding is not
   self-describing: a field's order and type are the format.
2. Change the code until the tests that read `tests/fixtures/wire/13.txt` pass:
   `cargo test -p mycelium-core --lib -- pinned_bytes` and `cargo test --lib -- pinned_bytes`.
3. If the version before was released, add a test that it is refused, as in `src/wire_refusal_tests.rs`.

## Licence

What you contribute is under AGPL-3.0 and under the commercial licence, as [the agreement](CLA.md) says. If you have a question about that, write to the maintainers.

Everybody here keeps to the [code of conduct](CODE_OF_CONDUCT.md).
