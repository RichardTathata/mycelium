# Rust ecosystem watch

**Status:** a recurring register, not a build plan (started 2026-11-10). Once a month someone reads the upstream
sources below against `main`, updates each row, and adds a line to the review log at the end. A row that is ready to
build becomes a row in a real plan (or a spike under [`spikes/`](spikes/)), and this file links to it. Nothing here is
a commitment: an upstream date is the upstream's, not ours.

**Why it exists.** Mycelium's distinctive work is governance: authority at every door, evidence, receipts, replay.
Every hour spent following a protocol, a runtime or a toolchain by hand is an hour not spent there. This register asks
one question each month: *has the Rust ecosystem shipped something that lets Mycelium inherit work it does today by
hand, or offer a customer something it cannot today?* It also records what we decided not to adopt, and why, so the
same assessment is not redone from scratch.

## How to run the monthly review

1. For each row, open each link under **Upstream** and note anything released, stabilised or withdrawn since the last
   review, with its date. A claim no source supports is marked *unverified* until one does; an announcement that is
   not a release is written *announced*. Add a link for any new source you rely on.
2. Re-check the row's **Where Mycelium is** against `main`: each `file:line`, each version in `Cargo.lock`. Code is
   canon: if the line is wrong, fix it before judging the row.
3. Set the row's **State** (below) and its **Next**: what would move it to the following state.
4. Add one line to the [review log](#review-log): the date, who reviewed, and what changed. *No change* is a valid
   line, and it is what a skipped month cannot claim.
5. Upgrades of a dependency for a security advisory are **not** this register's business: `cargo audit` in CI (the
   `audit` job, over every tracked `Cargo.lock`, `.github/workflows/ci.yml`, job `audit`) and the security PATCH releases
   handle those.

**States.** `watch`: nothing to do until upstream moves. `spike`: a dated note in [`spikes/`](spikes/) would settle
it. `plan`: ready to become a plan row; once the row exists, link it here. `adopted`: shipped; cite the PR.
`declined`: decided against, with the reason.

## The rows

Ordered by the priority agreed with the maintainer on 2026-11-11. Each row gives its upstream sources, where Mycelium
is, what adopting it would buy, what it would cost or risk, its state, and what moves it on.

### W1. Build provenance for the node and its capabilities

- **State:** `plan`, with its plan row: [security-operations SO3](security-operations.md#so3)
  (built 2026-11-22; `adopted` once the first `v*` tag's run attests and verifies).
- **Upstream:** GitHub artifact attestations, SLSA build provenance
  ([docs](https://docs.github.com/en/actions/security-for-github-actions/using-artifact-attestations), available
  now); Cargo's SBOM precursor, `-Zsbom`, unstable
  ([Cargo unstable features](https://doc.rust-lang.org/cargo/reference/unstable.html)); the crates.io
  registry-hardening goal (verifiable mirroring, quarantine), *unverified* end date, see the
  [Rust project goals](https://rust-lang.github.io/rust-project-goals/).
- **Where Mycelium is:** `.github/workflows/release.yml` publishes `SHA256SUMS` and, since SO3, attests each tarball,
  the sums and the image, verifying every attestation before upload (`scripts/verify-release-attestation.sh`). `cargo audit` runs over every tracked lockfile (`ci.yml`, job `audit`). On the capability side, the
  artifact library already has signed manifests, fuel by publisher (D19) and proposed → shadow → accept (D20).
- **What it buys:** a customer can check what produced the binary or image they run, from which commit, with which
  dependencies, and (for a capability) which approval admitted it. It makes the customer-control claim checkable.
- **Cost and risk:** low for attestations on the release binaries and the `ghcr.io` image. Linking an installed
  capability to its build record is design work in the artifact library.
- **Next:** `adopted`, citing SO3's PR, when the first `v*` tag after it attests every asset and verifies it
  (`gh attestation verify`, RELEASING.md § 8). The capability half (linking an installed capability to its build
  record) stays open as artifact-library design work.

### W2. The official Rust MCP SDK (`rmcp`)

- **State:** `spike`.
- **Upstream:** [`rmcp`](https://github.com/modelcontextprotocol/rust-sdk), the official SDK: client and server,
  version negotiation, streamable HTTP transport. Long-running task support: *unverified*.
- **Where Mycelium is:** a custom bridge with no `rmcp` dependency:
  - `src/agent/mcp.rs`: the server and client roles;
  - `src/agent/mcp_handle.rs`: the `McpHandle` API;
  - `src/agent/http/mcp_bridge.rs`: the `/mcp` door;
  - the SDKs' clients, `mycelium-py/src/mycelium/mcp.py` and `mycelium-ts/src/mcp.ts`.
- **What it buys:** protocol conformance inherited rather than maintained; easier connection to customers' existing
  MCP clients and servers.
- **Cost and risk:** most of Mycelium's own logic sits at that boundary: the action evaluator, the grant claim and
  its give-back, the caller envelope, `_meta.correlation`/`_meta.parent`, and the evidence record. The question is
  whether `rmcp` can sit under those without moving them. A dependency on a fast-moving protocol crate also widens
  the advisory surface.
- **Next:** a spike: run a conformance suite against both implementations behind the existing boundary, and list
  every door check that would have to move. Then `plan` or `declined`. Swap nothing before that note exists.

### W3. Telemetry beyond the record spans

- **State:** `watch`.
- **Upstream:** [OpenTelemetry Rust](https://opentelemetry.io/docs/languages/rust/): metrics and logs stable, traces
  beta (its status page, read 2026-11-10); Tokio runtime diagnostics. A Tokio flight recorder called *dial9* was
  proposed to us on 2026-11-10; we could not find a source for it, so it stays *unverified* until one is.
- **Where Mycelium is:** the record spans already ship (adopter-surface Y4, v2.39.0).
  - Under feature `otel`, `src/span_export.rs` exports each decision record and evidence record as an OTLP span
    (`otlp::export`, `src/span_export.rs:422`). The span carries the X4 correlation id, the parent, the record's
    content hash, the rule, its revision and the outcome.
  - The spans are expressly not evidence: guarantee `trace.spans_not_evidence`, and the page
    [`docs/features/span-export.md`](../features/span-export.md).
  - The embedder drives the export (`SpanCollector`, `src/span_export.rs:270`). The node binary does not.
  - There are no request, dispatch or scheduler spans.
  - `opentelemetry` is 0.27 (`Cargo.toml:157-159`), several versions behind.
- **What it buys:** the remaining gap is the other half: an operator following one call through the doors, the
  dispatch and the scheduler in the tools they already run, and finding queueing delays that aggregate metrics hide.
- **Cost and risk:** the bump from 0.27 is an API migration. **The line we keep:** telemetry is sampled and lossy, so
  it never substitutes for the evidence journal or the execution record; a span cites a record, it is not the record.
- **Next:** `spike` when an adopter asks for door- or dispatch-level spans, or the node binary should export by
  itself; the 0.27 bump goes with either.

### W4. WASI 0.3 and asynchronous components

- **State:** `watch`.
- **Upstream:**
  - WASI 0.3.0, ratified 2026-06-11 ([wasi.dev](https://wasi.dev/releases/wasi-p3),
    [Bytecode Alliance](https://bytecodealliance.org/articles/WASI-0.3)): native `async func`, `stream<T>` and
    `future<T>`, with `wasi:io` gone. Wasmtime 46 ships 0.3 with component-model async on by default.
  - 0.3.1 (`map<K, V>`), said to be adopted 2026-08-06: *unverified*.
  - The Rust goal to bring `wasm32-wasip3` to tier 2 ([goal](https://goals.rust-lang.org/2026/wasm-components.html)):
    not confirmed stable as of 2026-11-10.
- **Where Mycelium is:**
  - The host links WASI 0.2 synchronously (`mycelium-wasm-host/src/host.rs:526`,
    `wasmtime_wasi::p2::add_to_linker_sync`), on wasmtime 51.0.2, the current line (`mycelium-wasm-host/Cargo.toml`),
    since 2026-12-06 (51.0.1; 51.0.2 since 2026-12-18). It was on 48.0.11, the LTS line, from 2026-12-05 (v2.41.0, and v2.41.1), because 50.x and 51.x need Rust
    1.97.0 and the toolchain was then 1.96.0. `wasmtime-wasi` is built with `p1` and `p2` only: WASI 0.3 (`p3`, in 51's
    default) is not compiled in.
  - On 51, component-model async and wide arithmetic are at wasmtime's Tier 1 (`docs/stability-tiers.md` at v51.0.1);
    on 48 neither was. Wide arithmetic compiles again (`deprecations.md` §200, lifting §187); it is Tier 1 on
    x86_64, and the aarch64 targets are Tier 2. The threads proposal (Tier 2) is turned off, the memory cap is the
    instance's total across its memories, and tables are bounded (§200).
  - Guest calls run off the async workers, under fuel, a call deadline and a memory cap.
- **What it buys:** capabilities that stream through several components while Mycelium controls their permitted
  external actions; portable, composable capability packages.
- **Cost and risk:**
  - wasmtime has driven more of Mycelium's security releases than any other dependency. Its advisories are behind
    v2.4.1, v2.18.2, v2.36.1 and v2.38.3, and behind v2.38.1 through wasmtime's `cache` feature; the MINORs v2.4.0,
    v2.17.0 and v2.34.0 carried more (CHANGELOG).
  - Of v2.38.3's RUSTSEC-2026-0420, -0422, -0423 and -0424, one (-0420) affects only WASI 0.3 sockets.
  - Nine more, RUSTSEC-2026-0566 to -0573 (published 2026-11-16, fixed in wasmtime 49.0.6) and -0587
    (`wasmtime-wasi`, dated 2026-11-19, a WASI filesystem sandbox escape on Windows, fixed in 49.0.7), are answered
    by the bump to 49.0.7 (#815), which shipped in the v2.40.1 PATCH beside #819: none is reachable through the host
    as configured (CHANGELOG, [2.40.1], Security; -0587 is Windows-only and the host preopens no directory). One of
    them (-0572) is in component-model async, which is already compiled in and on in the engine; what this row would
    add is the host's use of it.
  - Fourteen more, RUSTSEC-2026-0633 to -0643 and -0646 to -0648 (published 2026-12-04, no 49.x fix), are answered by
    moving to the 48 LTS line, 48.0.11, released in v2.41.0. Six are reachable by a hosted component or treated as
    reachable (CHANGELOG, 2.41.0, Security), and two of those (-0646, -0647) are guest-triggered panics, one of them in
    component-model async. Staying on an LTS line keeps security fixes coming without a toolchain bump for each. Agreed 2026-12-05: the toolchain move to
    1.97 and the move to wasmtime 51 are each their own PR, after the v2.41.0 release. Both merged 2026-12-07 (#923 `93817316`, #928 `f2c5cad5`) and released in v2.42.0.
  - **The cost of the current line:** each wasmtime major can raise its `rust-version` (49 needed 1.96, 50 and 51 need
    1.97, 52.0.0-rc.1 declares 1.98). An advisory fixed only on a line above the pinned toolchain needs a toolchain
    bump first, or a return to the 48 LTS line (supported to about 2028-08). Check the crates index's `rust-version`
    before choosing the target release.
  - Async components change the confinement model: streams that cross components need new answers for the fuel
    budget, the call deadline and the memory cap. This is interface and host design, not a dependency bump.
- **Next:** `spike` when `wasm32-wasip3` is tier 2 on stable. The spike's question: what fuel, deadline and memory
  mean for a stream that outlives the call that opened it.

### W5. Hybrid post-quantum key exchange in TLS

- **State:** `adopted` — row [PQ1](post-quantum.md#pq1) of [`post-quantum.md`](post-quantum.md) (2026-12-08), built
  in #940 and released in v2.42.0. The plan also holds the design row for
  crypto agility (PQ2) and the blocked row for hybrid signatures (PQ3).
- **Upstream:** rustls offers `X25519MLKEM768` through its `aws-lc-rs` provider (in core rustls since 0.23.22; the
  `prefer-post-quantum` feature makes it the preferred group rather than enabling it) —
  [provider source](https://docs.rs/crate/rustls/latest/source/src/crypto/aws_lc_rs/mod.rs). The `ring` provider does
  not have it (rustls 0.23.46's `ring` module offers X25519, P-256 and P-384 only).
- **Where Mycelium was** (before PQ1, `main` at `580dcb50`):
  - `ring` was the provider Mycelium installed: `mycelium-core/Cargo.toml` (rustls `features = ["ring"]`) and
    `ensure_crypto_provider` in `mycelium-core/src/tls.rs`.
  - But `aws-lc-rs` was already compiled into every TLS build — the minimal `mycelium-core --features tls` build too,
    through tokio-rustls's default features; the node binary also through reqwest and `metrics-exporter-prometheus`,
    the stem also through `object_store` (`aws-lc-rs 1.18.1` in `Cargo.lock`).
  - The mesh and gateway configs used the process-default provider, which a host that installs one first decides.
  - `src/agent/bulk.rs` and `src/federation/pinning.rs` named `ring` directly.
- **Where Mycelium is** (PQ1): every config is built on `mycelium_core::tls::crypto_provider()` (aws-lc-rs, the hybrid
  group first), never the process default; the hybrid group is negotiated on the mesh, the gateway, the bulk fetch and
  the federation edge, tested by in-memory handshakes; classical peers still connect on X25519.
- **What it buys:** protection against recording traffic now and decrypting it later, for customers whose data must
  stay confidential for a long time; on the mesh, at the gateway and on the federation edge.
- **Cost and risk:** no new C build (it was there already). **The claim stays exact:** post-quantum key exchange
  protects session establishment; it does not make the Ed25519 identity signatures, or the system, quantum-resistant
  ([PQ3](post-quantum.md#pq3)).
- **Next:** PQ1b's root-store decision; D8's negotiated-group counter before any required-hybrid mode.

### W6. Async memory and dynamically dispatched async traits

- **State:** `watch`.
- **Upstream:** the Rust project goals to shrink async futures and simplify their state machines, and native `dyn`
  async traits ([Rust project goals](https://rust-lang.github.io/rust-project-goals/)). These are goals, not releases.
- **Where Mycelium is:** `rust-toolchain.toml:11` pins 1.97.0 (since 2026-12-06); `rust-version` is 1.89 (`Cargo.toml:5`).
- **What it buys:** less memory per concurrent operation; simpler provider interfaces.
- **Cost and risk:** none until a stable compiler ships one. Nothing here replaces the explicit recovery after process
  loss or an uncertain external action.
- **Next:** `spike` when a stable release ships one: benchmark it against the scale suites before changing any
  interface.

### W7. Faster compilation and linking

- **State:** `watch`.
- **Upstream:** the compiler build-performance goals: front-end parallelism, faster development backends, and
  *relink, don't rebuild*, its stabilisation said to be prepared for 2027 (*unverified*;
  [Rust project goals](https://rust-lang.github.io/rust-project-goals/)).
- **Where Mycelium is:** a many-crate workspace; `make check` runs about 3 min, and a cold `make check-full` much
  longer.
- **What it buys:** shorter local and CI cycles. Engineering capacity, not a customer feature.
- **Cost and risk:** a development-only change; production toolchains stay pinned.
- **Next:** `spike` when one ships on stable: measure it on `make check` in a development build.

### W8. papaya 0.2.x, the concurrent map under most shared state

- **State:** `plan`. Build it right after the wave 1b release (agreed with the maintainer 2026-11-16). It moves ahead
  of that release if step 1 below finds a fixed soundness bug in a method Mycelium calls.
- **Upstream:** [papaya on crates.io](https://crates.io/crates/papaya) and its
  [repository](https://github.com/ibraheemdev/papaya) (changelog and releases). 0.2.1 and 0.2.5 are released.
- **Where Mycelium is:** `papaya = "0.1"` in `Cargo.toml:90`, `mycelium-core/Cargo.toml:46` and
  `mycelium-tuple-space/Cargo.toml:30`. `Cargo.lock` resolves 0.1.9. 46 source files use it: 32 in `src/`, 13 in
  `mycelium-core/src/` and 1 in `mycelium-tuple-space/src/`. The rules for using it are
  [lock-free-and-atomics](../wiki/dev/concurrency/lock-free-and-atomics.md).
- **Why now:** papaya 0.1.9's `HashMap::retain` dereferences an entry pointer that still carries its tag bits
  (`raw/mod.rs:1212`, `&*entry.raw`, where `iter` and `compute` use the masked `entry.ptr`).
  - After an incremental resize (the default mode), copied entries carry the `BORROWED` tag, so the closure reads the
    wrong bytes: from about 40 entries in a release build, and in a debug build a "misaligned pointer dereference"
    abort.
  - It was found in #799's review, at the one library call site, `call_issuer::collect` from #794. It was unreleased,
    and minting is off by default.
  - The bug does not reproduce on 0.2.1 or 0.2.5: there `retain` dereferences the masked `entry.ptr`. Every other
    dereference in 0.1.9's `raw/mod.rs` uses the masked pointer, so `retain` is the only affected method (#803's
    review). Which 0.2.x release first carries the fix is not yet known; step 1 below finds it.
  - #799 removes that call and bans `papaya::HashMap::retain` through clippy's `disallowed-methods`, so the known
    exposure is closed and cannot return before this row is built.
- **What it buys:** the fix upstream rather than a ban, and the maintained line.
- **Cost and risk:** papaya is the backbone of the concurrency design: the `compute` retry-safety rule, the stale-read
  rule and most shared maps. A move from 0.1 to 0.2 can change semantics as well as signatures.
- **Next (the row, when built):**
  1. Read papaya's changelog and commits from 0.1.9 to the target 0.2.x for every fixed soundness or correctness bug,
     and check each against the methods Mycelium calls.
  2. Check every call site against 0.2's semantics, `compute` closures and guards especially.
  3. Re-verify the lock-free-and-atomics page, which is the doc-versus-code check.
  4. Run the full suites, the model job, and `make test-scale-resilience`.
  5. Lift the `retain` ban only if 0.2's `retain` is shown correct by the repro.

### W9. `object_store` and its unmaintained dependencies

- **State:** `watch`, **mechanically** (the table, the script and the job: #915): one watched advisory left (below),
  with an exit, a check and an issue. The maintainer's rule (2026-12-06): *update the same week the exit lands.*
  `humantime`'s exit opened with `object_store` 0.14.3 (published 2026-12-13) and was taken the same day (#909 closed);
  `chrono` remains.
- **Upstream:** [object_store on crates.io](https://crates.io/crates/object_store);
  [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) (`chrono` unmaintained) and
  [RUSTSEC-2026-0542](https://rustsec.org/advisories/RUSTSEC-2026-0542) (`humantime` unmaintained). The advisory files are dated
  2026-09-14; they first failed CI's audit on 2026-11-17. Neither names a defect or a fixed version (`patched = []`).
- **Why it is here, given rule 5:** rule 5 leaves security-advisory *upgrades* to the audit job. These two have no
  defect and no fixed version, so there is nothing to upgrade to. This row tracks the exit instead: `object_store`
  dropping or replacing the two crates.
- **Where Mycelium is:** `object_store = "0.14.3"` is an optional dependency of `mycelium-wasm-host`
  (`mycelium-wasm-host/Cargo.toml:94`, feature `object_store`; 0.14.3 is the floor, the first release without
  `humantime`); `Cargo.lock` resolves 0.14.3, which pulls `chrono` 0.4.45. `humantime` is no longer in `Cargo.lock`.
  The published stem is built with the feature (`release.yml`, `STEM_FEATURES`); no node binary contains `chrono`.
  Mycelium does not call it itself.
- **What was decided (the maintainer, 2026-11-17):** CI's audit step ignores those two advisory ids for the root
  `Cargo.lock`, with a dated comment (`.github/workflows/ci.yml`, the `audit` job). The ignore names the ids only:
  a defect in either crate would be a new advisory and still fail the step. Since 2026-12-13 it names RUSTSEC-2026-0543
  alone.
- **Cost and risk:** an unmaintained crate gets no fixes. The exposure is the stem's object-store path.

#### Watched advisories

Each accepted advisory id in ci.yml's `audit` job has a row in `scripts/check-advisory-exits.py`, which checks its exit
against RustSec and crates.io. The CI job `advisory-exits` runs it on every push to `main` and on the weekly schedule
(never on a pull request: its answer depends on upstream, not on the change). It fails, with a warning naming the
advisory, **when an exit opens**, and also when ci.yml ignores an id that has no row, or a row's id is no longer
ignored. Run it by hand with `python3 scripts/check-advisory-exits.py` (`--list` prints the rows, no network).

| Advisory | Crate (locked) | Via | Exit condition | Upstream to follow | Ours | When it opens |
|---|---|---|---|---|---|---|
| [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) | `chrono` 0.4.45 | `object_store` 0.14.3 | an `object_store` release that no longer depends on `chrono`, or a patched `chrono`. `chrono` is in `object_store`'s public API (`ObjectMeta::last_modified`, `GetOptions::if_modified_since`), so this needs upstream's next **breaking** release | [apache/arrow-rs-object-store#909](https://github.com/apache/arrow-rs-object-store/issues/909) (open; upstream prefers `jiff` and taking time types out of the API) | [#908](https://github.com/RichardTathata/mycelium/issues/908) | update the same week it lands |

**Check command** (every row): `python3 scripts/check-advisory-exits.py` — for each row it reads the advisory's
`patched` list from the RustSec advisory database and the dependencies of the newest stable `object_store` on
crates.io, and prints the locked and newest versions. Exit status 0: still blocked; 1: an exit is open (or ci.yml and
the rows disagree); 2: it could not check.

**Exit taken: RUSTSEC-2026-0542** (`humantime` 2.4.0, via `object_store` 0.14.2; [#909](https://github.com/RichardTathata/mycelium/issues/909)).
Its exit was [apache/arrow-rs-object-store#938](https://github.com/apache/arrow-rs-object-store/pull/938) (*replace
unmaintained humantime dependency with a copy*, merged 2026-12-05), released in `object_store` 0.14.3 on 2026-12-13
(MSRV 1.95, under the wasm host's 1.97). The `advisory-exits` job went red on `main` as designed; the same day the
floor moved to 0.14.3, the lock dropped `humantime`, and its ignore and its row were removed.

**When an exit opens:** upgrade `object_store` in `mycelium-wasm-host/Cargo.toml` (and `cargo update -p
object_store`), run the wasm host's suites with `--features object_store`, remove the `--ignore` from ci.yml and the row
from the script, update this row, close the issue. If either crate gets a defect advisory first, this row becomes a
security PATCH, not a watch.

### W10. `curve25519-dalek` 4 and its AVX-512 advisory

- **State:** `adopted` — closed by the ed25519-dalek 3 upgrade (2026-12-06; #915, merged `25de7b1d`, released in v2.42.0).
- **Upstream:** [RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620) (2026-11-29): a scalar-multiplication
  arithmetic bug in `curve25519-dalek`'s AVX-512 backend; patched in >= 5.1.0. `ed25519-dalek` 3.0.0 (2026-07-06, MSRV
  1.85) is built on `curve25519-dalek` 5.
- **The exit, as it was written here on 2026-11-29:** *"check for an `ed25519-dalek` release on `curve25519-dalek` >= 5.1;
  then upgrade (signing across the tree: the full suites, the golden fixtures, the cross-language vectors) and remove the
  ignore."* Each promise, with what delivers it:
  - *an `ed25519-dalek` release on `curve25519-dalek` >= 5.1:* `ed25519-dalek` 3.0.0 requires `curve25519-dalek` ^5.0.0;
    `Cargo.lock` and `fuzz/Cargo.lock` now resolve `ed25519-dalek` 3.0.0 and `curve25519-dalek` 5.1.0. No 4.x remains in
    either lockfile (`grep -A1 'name = "curve25519-dalek"' Cargo.lock fuzz/Cargo.lock`).
  - *the golden fixtures:* `tests/fixtures/ed25519/vectors.json`, written by 2.2.0 before the upgrade, holds the RFC 8032
    vectors, signatures over fixed seeds and messages, the verifying keys, the PKCS#8 key encoding, an acceptance table,
    and the records of twelve signing sites, while the other sites (the KV update (`framing.rs`), `CaCommitment::sign`, the revocation records, the identity proof, the OIDC exchange, the federation edge's `signed`, the grant records, the knowledge heads and the wasm host's rights head) sign through the same pinned
    primitive and are not pinned record by record (`mycelium-core/src/ed25519_golden_tests.rs`, `src/ed25519_golden_tests.rs`, and
    the `ed25519_golden` modules of `mycelium-commitment`, `mycelium-agentfacts` and `mycelium-wasm-host`'s catalog);
    on 3.0.0 every entry is byte-identical. The persistence fixtures (`tests/fixtures/persistence/`) replay unchanged.
  - *the cross-language vectors:* `tests/fixtures/{cs,decision,possession}/vector.json` still verify and reproduce in
    Rust (`client_sig_tests`, `client_grant_tests`); the Python and TypeScript SDKs do not use dalek.
  - *the full suites:* the CLAUDE.md test lines and `make check` (the PR records each run).
  - *remove the ignore:* RUSTSEC-2026-0620 is gone from ci.yml's `audit` job for both lockfiles, with its comments;
    `cargo audit --deny warnings` passes on every tracked lockfile with only W9's two ids ignored.
- **Acceptance:** unchanged. The 914 C2SP/CCTV edge-case vectors (dalek's `VALIDATIONVECTORS`) give the same
  parse / weak / `verify_strict` / `verify` answer on 2.2.0 and 3.0.0, and the acceptance table in the golden fixture
  pins eight of those shapes for CI.

### W11. `paste`, unmaintained, in the GPU demo through wgpu's Metal backend

- **State:** `adopted` — closed by the same PR as W10 (#915, 2026-12-06), because its exit had already opened.
- **Upstream:** [RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436) (`paste` unmaintained). It reached
  `examples/conway-gpu/Cargo.lock` through `metal` 0.29 (`wgpu-hal` 22's Metal backend; its own issue
  [gfx-rs/metal-rs#403](https://github.com/gfx-rs/metal-rs/issues/403) is open). wgpu moved its Metal backend to
  `objc2-metal` in [gfx-rs/wgpu#5641](https://github.com/gfx-rs/wgpu/pull/5641) (merged 2026-01-28, first released in
  wgpu 29): `wgpu-hal` 29 and later depend on `objc2-metal`, not `metal`.
- **What changed:** `examples/conway-gpu` moves from wgpu 22 to wgpu 31; its lockfile holds no `paste`, and the ignore is
  gone from ci.yml. The excluded demo crate is in no shipped build; CI's `conway-gpu` job builds it.

### W12. `rcgen` 0.14, the library that writes every certificate

- **State:** `adopted` (2026-12-26, on `main` for 3.0.0): 0.13.2 → 0.14.12.
- **Upstream:** [rcgen releases](https://github.com/rustls/rcgen/releases). 0.14 separates the issuer (`Issuer`) from the
  certificate, and declares `rust-version` 1.88, under this tree's 1.89.
- **Where Mycelium is:** `mycelium-core/src/tls.rs` issues every certificate through it: a node's own CA, a fleet CA and
  its successor, node, client and consent certificates. Its default features are unchanged (`crypto`, `pem`, `ring`).
- **What decided it:** the certificates must not move. `mycelium-core/tests/fixtures/certs/` pins the exact DER of each
  shape over fixed keys, serials and times, written by 0.13.2 first; 0.14.12 reproduces every byte
  (`mycelium-core/src/tls/cert_golden_tests.rs`). The same fixtures stand for an earlier version's certificates: the chain
  check, the handshake, the SPKI pin and the certificate records accept them.
- **Watch for:** a default that moves under us, in a patch release too. Since 0.14.11 `KeyPair::generate()` makes a P-384
  key, where it made P-256; nothing Mycelium ships calls it (each key names its algorithm). Tests that called it name
  P-256; two that call `generate_simple_self_signed` moved to P-384 with it. The declared floor is 0.14.12, the version the
  fixtures ran on (before 0.14.5 this tree does not compile). `pem` 4 reads a key file with a stray leading dash, which
  `pem` 3 refused. ML-DSA
  signing is behind `aws_lc_rs`: enabling that feature belongs to [PQ3](post-quantum.md#pq3), not to an upgrade.
- **Lockfile:** `x509-parser` and its dependencies are listed because rcgen's `ring` feature names it weakly
  (`x509-parser?/verify`); no build compiles it (`cargo tree -i x509-parser --target all` prints nothing).

## Review log

| Date | Reviewer | What changed |
|---|---|---|
| 2026-11-10 | maintainer + Claude | Register started from an external roadmap note, its code claims checked against `main` at `634f655f`. *dial9* unverified. Priority proposed: W1–W7. |
| 2026-11-11 | maintainer | Priority agreed as proposed (W1–W7 in order). |
| 2026-11-11 | independent review (#755) | Two of the first draft's own claims corrected. **W3:** record spans with correlation ids already ship (`src/span_export.rs`, Y4), so its proposed spike was already built; it is now about door and dispatch spans. **W5:** `aws-lc-rs` is already compiled in, so post-quantum TLS needs no new C build. W4's advisory list, the procedure's sources and `file:line`s, and the states made consistent. |
| 2026-11-16 | maintainer + Claude | **W8 added** (papaya 0.2.x), state `plan`, to be built after the wave 1b release. Its cause: papaya 0.1.9's `retain` reads a tagged pointer after a resize, found in #799's review and banned there. |
| 2026-11-17 | maintainer + Claude | **W9 added** (`object_store`'s `chrono` and `humantime`, both newly *unmaintained*), state `watch`. CI's audit ignores the two advisory ids, dated; removed when `object_store` drops them. |
| 2026-11-19 | Claude | **W4:** wasmtime 49.0.5 → 49.0.7 for RUSTSEC-2026-0566 to -0573 (eight advisories of 2026-11-16, which CI's audit was failing on); none reachable through the host as configured; on `main`, unreleased. No state change. |
| 2026-11-21 | Claude | **W4:** the wasmtime 49.0.7 bump shipped in v2.40.1; the count is nine, not eight — it also fixes RUSTSEC-2026-0587 (`wasmtime-wasi`, Windows only, 2026-11-19), not reachable: no published binary is built for Windows and the host preopens no directory. No state change. |
| 2026-11-22 | Claude | No row: `url` 2.5.8 → 2.5.9 for RUSTSEC-2026-0592 (`Url::origin()` recursion on nested `blob:` URLs, published 2026-11-22, which CI's audit was failing on), a security bump that rule 5 leaves to the audit job; not reachable (no crate in the tree calls `Url::origin` or `url::quirks::origin`; CHANGELOG, Unreleased, Security); on `main`, unreleased. No state change. |
| 2026-11-22 | maintainer + Claude | **W1:** `plan` now has its row, [security-operations SO3](security-operations.md) (release attestations, verified in the workflow before upload; D10). Built in SO3's PR; `adopted` at the first attested tag. |
| 2026-11-29 | maintainer + Claude | **W10 added** (`curve25519-dalek` 4.1.3, RUSTSEC-2026-0620, AVX-512 backend), state `watch`. Not reachable in any shipped build (nightly-only path); CI's audit ignores the id for the root and fuzz lockfiles, dated; removed when `ed25519-dalek` moves to dalek 5. |
| 2026-12-05 | Claude | **W4:** wasmtime 49.0.7 → 48.0.11 (the LTS line) for fourteen advisories of 2026-12-04 with no 49.x fix, which CI's audit was failing every PR on; 50.x and 51.x declare `rust-version = 1.97.0`, above the pinned toolchain, and 51.0.1 builds the host unchanged on 1.97.0. Six reachable or treated as reachable; released in v2.41.0. No state change. |
| 2026-12-06 | maintainer + Claude | The maintainer: *update those that can be updated now; flag the others as needing watching so they are updated as soon as possible.* **W10 `adopted`** (#915) (ed25519-dalek 3.0.0 / curve25519-dalek 5.1.0; golden vectors pinned on 2.2.0 hold byte for byte; RUSTSEC-2026-0620's ignore removed from both lockfiles). **W11 added and `adopted`** (`paste` through wgpu 22's `metal`: its exit had been open since wgpu 29; the GPU demo moves to wgpu 31 and its ignore is removed). **W9** stays `watch`, now mechanical: a *Watched advisories* table, `scripts/check-advisory-exits.py` and the CI job `advisory-exits` (main and weekly), issues #908 (chrono) and #909 (humantime); upstream has merged humantime's removal (apache/arrow-rs-object-store#938), unreleased. |
| 2026-12-06 | Claude | **W4, W6:** the pinned toolchain moves 1.96.0 → 1.97.0 (`rust-toolchain.toml`, every CI and release pin, three Dockerfiles' builders, `Dockerfile.node`'s by the full `1.97.0` tag and digest), the first of the two PRs agreed on 2026-12-05 (#923); `rust-version` unchanged (1.89; 1.95 for the wasm host). The move to wasmtime 51 is the second. No state change. |
| 2026-12-06 | Claude | **W4:** wasmtime 48.0.11 → 51.0.1, the second of the two PRs agreed on 2026-12-05 (#928), on the 1.97.0 toolchain. `cargo audit` clean before and after; every wasmtime (91) and wasmtime-wasi (11) advisory in RustSec lists 51.0.1 as patched; none is open against 51. Release notes for 49–51 read against the host: wide arithmetic compiles again (Tier 1 on 51 on x86_64; §200 lifts §187), `memory.grow` costs fuel per page (after a successful grow for a run-time count; a constant count of 128 or fewer is charged before). The review of the bump closed three older sandbox gaps: threads (Tier 2) off, the memory cap made the instance's total, tables bounded, `wasmtime-wasi` built without 51's new default `p3`. State stays `watch`: the row's subject, the host's use of WASI 0.3 and async components, has not moved. |
| 2026-12-08 | maintainer + Claude | **W5 `plan`:** the maintainer agreed a post-quantum plan, [`post-quantum.md`](post-quantum.md): PQ1 (the hybrid key exchange on every TLS path, built in its first PR), PQ2 (crypto agility, a design ADR), PQ3 (hybrid signatures, blocked upstream). W5's spike question answered while building PQ1: an embedder-installed aws-lc-rs default would have reached the mesh and gateway (they read the process default), but not the bulk fetch or federation edge (they named `ring`); and the minimal core TLS build already compiled aws-lc-rs. |
| 2026-12-09 | Claude | **W5 `adopted`:** PQ1 (#940) released in v2.42.0; W4's wasmtime 51 (#928) and Rust 1.97 (#923) and W10/W11 (#915) released in the same tag. |
| 2026-12-13 | Claude | **W9:** `humantime`'s exit opened (`object_store` 0.14.3, published 2026-12-13, carries apache/arrow-rs-object-store#938; the `advisory-exits` job failed on `main` naming RUSTSEC-2026-0542) and was taken the same day: the wasm host's floor is `object_store` 0.14.3, `humantime` is out of `Cargo.lock`, and RUSTSEC-2026-0542's ignore and watch row are removed (#909 closed). State stays `watch` for `chrono` (RUSTSEC-2026-0543, #908), which needs upstream's next breaking release. |
| 2026-12-18 | Claude | **W4:** wasmtime 51.0.1 → 51.0.2 for RUSTSEC-2026-0691, -0692 and -0693 (published 2026-12-17; CI's audit was failing every PR on them). Same `rust-version` (1.97.0) and `default` features; no source change; the requirement is now `51.0.2`. None reachable as configured: the host never enters a guest on an async fiber (0691), Winch is not compiled in (0692), and the GC proposal is on but no host import receives a `Caller` or `Store` to move to another thread (0693). No state change. |
| 2026-12-26 | Claude | **W12 added and `adopted`:** rcgen 0.13.2 → 0.14.12, on `main` for 3.0.0. Every certificate shape Mycelium issues is byte-identical (DER goldens written on 0.13.2). PQ3's blocker is restated: rcgen now issues ML-DSA certificates behind its `aws_lc_rs` feature, not composites. |
