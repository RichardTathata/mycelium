# dev/testing — conventions

↑ [dev/](../dev.md) · child pages: [scale-tests.md](scale-tests.md) ·
[cluster-suites.md](cluster-suites.md) · [verification-policy.md](verification-policy.md) ·
[replay.md](replay.md) · [acceptor-model.md](acceptor-model.md)

**Read first: [verification-policy.md](verification-policy.md)** — a change is verified against the surface
it touches, not its own description: enumerate every entry point before fixing, close plan rows on quoted
evidence, CI discovers tests, an independent adversarial review before merge (adopted 2026-10-06), and a
feature's page changes with the feature (rule 5, 2026-11-07).

## Run the full feature matrix before pushing

**`make check` is the one-command pre-push gate** — clippy across the feature matrix CI enforces
(feature-matrix + `--no-default-features` + core), in ~3 min with no wasmtime compile. Run it before
every push. `make check-full` adds the test suites + the (slow) wasm-host clippy; run it before a
release or when you have touched wasm-host / a feature-conditional path.

`make check` expands to CI's clippy set; the full CI gate (for reference) is:

```bash
cargo test --lib --features tls,metrics,a2a,llm,test-frame-filter   # CI's line (ci-retest.sh); test-frame-filter for the lock_lifecycle* tests
cargo test --lib --features test-frame-filter                       # CI's default-feature lib run
cargo clippy --lib --tests -- -D warnings                        # DEFAULT features — the middle of the matrix; an item live only under `tls` is dead here (2026-09-04)
cargo clippy --lib --tests --features tls,metrics,a2a,llm -- -D warnings
cargo clippy --lib --tests --features compliance -- -D warnings   # in make check since 2026-07-22 — WITHOUT this, compliance-gated code went un-linted locally (the guardrails CI job caught it)
cargo test --lib --features compliance,a2a      # WS1 RBAC + WS2 audit + WS4 OIDC + WS5 rotation; CI runs it strict (CI_RETEST_STRICT=1)
cargo test --lib --no-default-features --features gateway   # consensus-free embed
cargo test -p mycelium-core                                 # the substrate suite (codec/framing/hlc/store/swim) — RUNS as of 2026-07-11
cargo clippy -p mycelium-core --lib --tests -- -D warnings  # core's own tests are a separate lint scope
cargo clippy --lib --no-default-features -- -D warnings     # minimal embed — catches feature-gated dead code
cargo clippy --lib --no-default-features --features metrics -- -D warnings  # metrics without gateway: `emergent` half-live, its explain items gateway-only (row J, 2026-10-12)
cargo clippy -p mycelium-wasm-host --all-targets -- -D warnings   # wasm-host embeds mycelium default-features=false
cargo clippy --lib --features otel -- -D warnings                 # `make check-full` + CI's clippy job: the one root feature no other line built (row J, 2026-10-12)
cargo clippy --benches --features gateway,test-util -- -D warnings  # …and both bench targets; `gateway_overhead` needs these features
cargo test -p mycelium-gateway-free-tests                   # the one test build of `mycelium` without `gateway` (or `tls`) — run alone (R8, 2026-10-05)
cargo test -p mycelium-tls-free-tests                       # …and the one with `gateway` and without `tls` — run alone (2026-10-08)
./scripts/check-kv-namespaces.sh                            # D7's forbidden prefixes · every KV prefix in production code has a src/lib.rs row or a declared non-key · the front door's two lists
./scripts/check-kv-namespaces.sh --self-test                # plants rowless prefixes in a scratch copy; the gate must name each (2026-10-10)
make doc-check                                              # rustdoc, warnings denied, public items, per crate made clean (2026-12-17; CI's Clippy job)
```

**rustdoc is a gate, crate by crate** (2026-12-17). `make doc-check` (called by `make check`; the same lines run in
CI's Clippy job) runs `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p <crate>` over **public items only**, for each
crate made clean so far, twice each: the shipped features and CI's test line with the provisional OID switches —
`mycelium-core` (`tls,metrics,compliance`) and, since 2026-12-17's part 4c, the root `mycelium` crate
(`tls,metrics,a2a,llm,compliance`; both lines carry `compliance`, as `AuditRecord` and the audit surface exist only
under it). Each line documents the crate's binaries too (`skillrunner`). Until then nothing ran rustdoc with warnings denied, and the docs had drifted:
66 broken or private intra-doc links in core, 205 distinct in the root lib's public items (226 as rustdoc reports them,
365 with `--document-private-items`), fixed over #1022–#1029 and part 4c.
Three shapes recur. **An outer `///` on a `pub mod` beside the module's own `//!` docs** makes rustdoc resolve every
link in the combined doc from the *parent* scope, so a module's links to its own items break (`consent_key`,
`sim_seam`); keep a module's docs in one place. **A link to an item behind a feature the doc build lacks** — a test
switch, a `test-support` helper, `mycelium_sim`, and a shipped feature the default build lacks (`llm`, `gateway`,
`compliance` in a companion) — is plain backticks naming the feature. A link that works in both builds is possible but not used: after a
blank doc line, ``#![cfg_attr(feature = "x", doc = "[`y`]: crate::y")]`` beside a fallback
``#![cfg_attr(not(feature = "x"), doc = "[`y`]: crate#features")]`` passes `-D warnings` both ways (#1035's review,
2026-12-18, on `mycelium-effects`), at the cost of a link to the crate root in the default build; without the blank
line the definition joins the paragraph and is not read as one, and without the fallback the bare ``[`y`]`` is
unresolved. Plain backticks also serve **a link from a public doc to a private
item** (the published page cannot follow it). **Core cannot link up** to `mycelium`'s items (`GossipAgent`,
`ConsensusHandle`); it names them in backticks. **A module `lib.rs` re-exports from the private `agent`**
(`pub use agent::door;`) is inlined at the crate root, so its `//!` links resolve from the root whatever outer doc it
carries: they need `crate::` paths. Not gated yet: core's *default*-feature build (7 links in `tls.rs`,
the always-compiled shell of a `tls`-only module, to `tls` items) and the root crate's *default* build (22 errors,
to `tls`/`compliance` items absent there) — docs.rs builds core with `tls,metrics,compliance`
(`[package.metadata.docs.rs]`), the gate's first line, and the root crate with `tls,metrics,a2a,llm,compliance`, its
first line — and `--document-private-items` (core is clean that way too; the root crate is not).

**The companions are gated too** (2026-12-17, rustdoc parts 5 and 6). `mycelium-wasm-host` runs under the published
stem's set (`stem,gateway,llm,object_store,compliance`, its `[package.metadata.docs.rs]` too) in `make check-full` and
CI's WASM host job — not in `make check`, which compiles no wasmtime (its default build, no features, is not gated:
building it compiles wasmtime). `mycelium-sim`, `mycelium-tuple-space` and
`mycelium-reason`, which `make check` already compiles, are in `make doc-check`; wiki, guardrails, blackboard,
agentfacts, effects, commitment and the coop examples are in `make doc-check-companions` (`check-full`); CI's Clippy
job runs every companion line. The feature sets: reason `llm,gateway,ollama,knowledge,compliance`, tuple-space and
blackboard `gateway,metrics`, guardrails `compliance,gateway,metrics-export`, effects `metrics,tuple-space,envelope`;
wiki with the **union** of its features (`control-plane,llm,gateway,metrics,git-mirror,git-store,execution-authority`),
a combination no CI job builds; the coop examples with `metrics` only, so their `wasm` binaries are not documented by
the gate (that would compile wasmtime). Every feature-bearing companion but wasm-host also runs with **default
features** (2026-12-18; tuple-space and reason in `doc-check`, the rest in `doc-check-companions`, CI's Clippy job):
reason's, guardrails' and effects' default builds had 9, 3 and 1 errors, each a link to an item behind a feature, now
plain code spans; tuple-space, wiki and blackboard were already clean. Reason's, guardrails' and effects'
`[package.metadata.docs.rs]` tables carry the gate's feature sets. Two shapes from the companions: an outer doc on an inline `pub mod x { … }` resolves its links
from the parent (`route.rs`'s `llm_meta` table needs `llm_meta::X`), and a doc comment's indented command line under
two spaces is Markdown text, so `<placeholder>` arguments read as HTML tags — fence it as `text`.

**The KV namespace table is a gate, not a lint item** (2026-10-10). `check-kv-namespaces.sh` enumerates the
slash-bearing `const`/`static` `&str` literals, `format!("seg/…")` heads and first literals of KV calls in every
library crate's production code, plus every entry of a constant `&str` array or slice (the call set is named in
the script's header), matches each against the rows' patterns (the key before its first `{` — `consensus/decided/`,
not just `consensus/`), and fails on one with no row in `src/lib.rs` § KV namespace ownership unless `scripts/kv-namespaces-nonkeys.txt` declares it a non-key with a reason (seam streams, slot and
ring names, schema tags, git paths, relative segments). A stale or reasonless entry fails too. Why: the wiki
lint missed live prefixes five times, the last four governor keys rowless since June. What it cannot see is in
the script's header (a prefix built from pieces, a literal two lines below its call). Its test-item skip covers
exactly the item a `#[cfg(test)]` attribute applies to (to its `;` or matching `}`, at any indentation) — the
column-0-`}` skip `check-sim-seams.sh` used until 2026-10-12 hid production code after a one-line `#[cfg(test)]
mod x;` or an indented `#[cfg(test)] fn` (the adversarial review of #591). **Closed by post-360 row J** (#608):
the seam gate took the same skip, and the shapes are planted in `scripts/test-check-sim-seams.sh`. What it had
hidden: the `#[cfg(test)]` on `ConsensusEngine::shrink_acceptor_for_test` (#600) swallowed `impl ConsensusEngine`
to its close, five timer sites included — the gate counted 0 against a baseline of 5 and said *progress*. A
baseline that falls when no site moved is the signal; it had been showing since 2.32.0. **And the second lesson:**
both skips first ended only at a `;` or a body, so a `#[cfg(test)]` on a field, variant, match arm or
struct-literal field ran into the next item — `signal.rs`'s `trim_hook` field (#602) hid all of production
`impl SignalLog` from the seam gate, which is why its count had fallen 11 → 8 with no site removed (#608's
adversarial review). Both gates now also end a skip at a trailing `,` or an unbalanced `}`; both headers state
what still fails open.

**`make check-full` is NOT the whole CI gate — a green local run does not prove CI is green.** The
block above is the *Rust lib + clippy* set (CI runs its test lines through `scripts/ci-retest.sh`, the compliance
line as `--features compliance,a2a`, and adds the root crate's integration tests, bins and doctests by discovery —
`--test '*'`, `--bins`, `--doc`; [verification-policy.md](verification-policy.md) rule 3). CI **also** runs **live-node / cross-language integration
jobs** that `make check-full` does not: **Reason (v3.0 Tier-3)** and **Python SDK + LangGraph** (spin
up real `reason_node` binaries and drive them over HTTP/Python), the **Food-Rescue coop demo suite**
(`examples/coop/ci_smoke.sh` — 13 multi-node demos), **Blackboard / WASM-host / AFN** smokes, the
**Docker cluster suites**, and the nightly **fuzz** job. These exercise *runtime behaviour across the
network and across crates* that no `cargo test --lib` reaches.

**The lesson (2026-07-16, cost ~25 red commits reported "green").** A pass-1 audit fix salted the
`kv().append` on-disk key with the node id (`log/{stream}/{hlc:016x}/{node}` — core BUG 4). That
changed a **shared core *contract***, and `mycelium-reason::replay` — a **separate crate** with its
**own** `log/`-key parser — read the HLC from the (now wrong) last segment and silently dropped every
trace event. `make check-full` was green the whole time (reason's unit tests covered only formatting,
never a `record→replay` round-trip); only CI's live reason/Python jobs caught it, and it sat red for
~25 commits while each was reported "green" off the local gate alone. Two durable rules fall out:
- **After pushing, check `gh run list` — CI green is the real bar, not `make check-full`.** The local
  gate is necessary, not sufficient.
- **When you change a shared contract** (an on-disk/wire key layout, a KV-prefix convention, an encode
  format), **grep the *whole workspace* for other consumers** — companion crates and integration
  surfaces parse these too, and their parser may not be in any lib test. (The BUG-4 commit fixed the
  `kv_handle`/http log parsers it knew about; reason's was the blind spot.) Fixed by parsing the HLC
  from the salted layout + adding `mycelium-reason` `trace_record_replay_round_trips` (a real
  round-trip gate that fails on the old parser).

**Corollary — a *correct* substrate change can make a timing-sensitive demo flakier.** Same session:
the stricter (correct) `cross_group_quorum` made a 2-node bloc's quorum unanimous, and TLS-signed
consensus drops a vote until the signer's `sys/identity/` gossips in — together they made the coop
`07 · consensus` demo occasionally `Timeout`. The fix is in the **demo's readiness gate** (wait for
identity propagation before proposing + a little ballot headroom), **not** the substrate. A flaky
example demo can be a *correct* substrate change meeting a demo whose startup gate predates it.

**Second corollary — KV-level gates prove *visibility*, not *deliverability*** (the `01 ·
mailbox_llm` flake, 2026-07-21, `1ffe9ea`): a demo can see peers, capabilities, and all
`sys/identity/` keys and *still* drop its first Individual-scoped RPC leg, because each hop's
active forwarding set is published event-driven in the first seconds (the health monitor's first
reconcile is ~`health_check_interval` out). A demo that asserts on an RPC must **warm-up-probe
the exact round-trip it asserts** (retry a throwaway call until one succeeds — a structural gate
at the layer under test), never let the first asserted call double as the path's first exercise.
Any TLS demo doing early Individual-scoped sends needs **both** gates: identity propagation *and*
the round-trip probe. (`catalog` / `provisioning` / `mcp_toolgrowth` make early Individual sends
with neither — same theoretical exposure, so far unexpressed.)

**Feature-gated dead code is a real trap** (bit the diagnostics work, 2026-07-03): an item used
only under `gateway`/`metrics` is *dead* in a `--no-default-features` build, and `-D warnings` fails
there even though the default and feature-matrix gates pass. **The catcher is `cargo clippy --lib
--no-default-features` — no `--tests`** — run by `make check` and, since 2026-10-06, by CI's "Gateway-free
build" job. Until then that job's only clippy was `--lib --bins --tests` (and its check `--all-targets`), and
the moment a test target is in the invocation the dev-dependencies unify `gateway` and `tls` back on (below;
`cargo tree -e features,normal,dev --no-default-features -i mycelium` shows it), so CI never linted a
gateway-free library; the "WASM host" job builds `mycelium` without default features but lints only its own
crate (lint 2026-10-06). Keep the two lines separate: adding `--tests` to the gateway-free one undoes it.

**`cargo test --no-default-features` is not a gateway-free test build** (found 2026-10-05, realignment
repairs R8). `mycelium`'s dev-dependencies include `mycelium-tuple-space` with its `gateway` feature,
which depends on `mycelium/gateway`, and Cargo unifies features across a test build — so every test
build of `mycelium`, whatever its flags, has `gateway`, and a `#[cfg(not(feature = "gateway"))]` test
inside the crate is never compiled. (`clippy --lib --no-default-features`, with no `--tests`, *is*
gateway-free: no dev-dependencies are built.) The tests that need the build without it live in
**`mycelium-gateway-free-tests`**, a test-only workspace crate depending on `mycelium` with
`default-features = false`; `cargo test -p mycelium-gateway-free-tests` run alone builds it truly
without the gateway, and its first test, `this_build_has_no_gateway`, reads the guarantee report's
compiled features and fails if a shared invocation unified the gateway back in. It is also the first test
build without `tls` — the same mechanism, below (§ *The root test build always has `tls` on*), closed by
the same crate for any non-`tls` path it exercises.

**mycelium-core's suite runs in CI as of 2026-07-11.** Before that it was clippy-*compiled*
(`clippy -p mycelium-core --lib --tests`) but never *run*: `cargo test --lib` tests only the root
`mycelium` package (core is a compiled dependency there, its `#[cfg(test)]` invisible), and there was
no `-p mycelium-core` test job — every *companion* crate had one, core didn't. So the whole substrate
suite (codec/framing/hlc/store/swim, 131 tests), including the wire back-compat tests, was unenforced.
Same class of gap as the decoder mini-fuzz that sat uncaught until M2 Run-20. Now in the CI `Test`
job + `make check-full`.

**Input-fuzz gate (no panic on untrusted input).** The most-repeated bug family across the 2026-07-15
audit series (`docs/analysis/ratings.md`, Runs 50–58) is a *peer- or operator-supplied numeric value*
— a SWIM incarnation, an `is_fresh` interval, an `hlc`/`offset`/rate aggregate, a `fill_ratio`, a live
`TimingIntent` — put through unchecked `+`/`*`/`<<` that overflows → panics (debug/CI; kills the task or
node) or wraps (release; a silent-divergence / limiter-bypass class). **Invariant: arithmetic on any
untrusted (gossiped or config) value must be `saturating`/`checked`/`clamp`ed.** The structural gate is
a suite of proptests that run **under overflow-checks in `cargo test`**, so an unguarded op fails the
build: `store::prop_tests::fuzz_apply_observe_tick_never_panics`,
`config::config_fuzz::fuzz_validate_never_panics`, `capability::tests::fuzz_is_fresh_never_panics`,
`rate::tests::fuzz_reconcile_throttle_never_panics`, `hlc::prop_tests::observe_then_tick_never_wraps`,
`swim_membership::tests::fuzz_apply_never_panics_on_arbitrary_update` — plus the nightly cargo-fuzz
`frame_apply` decode→process target. It is **not yet comprehensive** (rate/opacity/timing internals were
only added in pass 5, after a fifth audit pass found the un-fuzzed `rate.rs` overflow) — the Robustness
dimension in `ratings.md` stays at its floor until a pass validates the sweep by finding nothing.

**Trust-edge fuzz gate (§12.6, 2026-09-20; audited and corrected in v2.11.1, 2026-09-22).** A parser
sits on a **trust edge** when it reads bytes a partner, a client or an operator controls *before
anything about them has been verified*. Eight targets cover the v3 axis' three such surfaces —
`caller_frame` and `caller_envelope` (`src/agent/gateway_caller.rs`), `presented_call` /
`catalog_reply` / `federation_objects` / `trust_bundle` (`src/federation*`), and `replay_trace` /
`replay_bundle` (`mycelium-sim`). Nightly `cargo-fuzz`, plus mutation passes over valid seeds in the
in-suite `mini_fuzz_decoders_survive_adversarial_bytes` on every PR (that line needs
`--features fuzz-internals,tls`, or two of the eight are not compiled and the pass silently covers six).

> **Read the next four lessons as one story.** For the first two days these targets existed they
> found nothing, and the reason was not that the parsers were sound: **four defects were waiting**,
> and the gate could not reach them. v2.11.1 is the correction. A gate that exists is not a gate that
> runs, and a gate that runs is not a gate that checks.

The discipline that distinguishes this from the gate above: **assert the invariant the parser is relied
on for, not that it survived.** A crash is the easy case; a wrong-but-well-formed parse is the one that
ships. Byte conservation for the frame (no input byte lost or invented, whichever way it is classified),
signing-field stability for the objects whose signatures cover bytes rebuilt from the parsed fields.
Three lessons, each paid for:

- **A derived `Deserialize` on a validating newtype validates nothing.** `DomainId::new` enforces
  `[a-z0-9.-]` and 253 bytes; the derive wrote the inner field directly, so the rule held only for
  *constructed* ids while most are *parsed* from partner bytes. Same shape in `PrincipalId` / `TermId`.
  **Check every newtype whose constructor validates: the wire path needs a manual `Deserialize`.**
- **`parse → write → parse` is the weak invariant.** A stably-lossy reader reproduces its own mangling,
  so that round trip passes over already-corrupted text. Start from the **value**, not the text:
  `write → read` fidelity is what found `mycelium-sim`'s bundle codec dropping a newline-bearing field.
- **A seed that does not reach the layer tests nothing.** The first `caller_envelope` seed was merely
  frame-shaped, so every envelope assertion was unreachable; the case count was identical before and
  after adding a whole layer. The same trap caught a `serde_fixint` sweep from the other direction:
  40,000 *random* inputs produced **zero successful decodes**, because noise dies on the first length
  prefix — so "0 panics" measured nothing at all until the sweep mutated a *valid* encoding instead.

  **This lesson was written here and then not applied**, which is the part worth remembering. When
  v2.11.1 finally measured it across the whole set, a 20,000-input noise pass reached the invariant of
  **0 of the 7** assertion-bearing targets — none, not few. `presented_call` had asserted round-trip
  stability since the day it was written and had **never executed that assertion**; `trust_bundle` and
  `catalog_reply` had no valid seed at all. Writing the lesson down is not the same as checking it, so
  the check is now structural: a **reachability registry** in the mini-fuzz names every target beside
  the seed that reaches it and fails by name if one stops arriving. It claims completeness in the same
  sense the [lock-order table](../concurrency/lock-order.md) does — **adding a trust-edge target means
  adding a row**.

- **A sequential gate hides everything behind its first failure.** The CI fuzz job runs its twelve
  targets one after another and stops at the first crash. `presented_call` is fifth, and it began
  failing *in the very commit that added the trust-edge targets*. So targets six through twelve never
  executed at all, and `main` was red for **22 consecutive runs** — through an entire slice of AE work
  and through a tagged release. Each fix merely let the queue advance to the next defect behind it:
  four, one at a time.

  Two consequences. **Check CI on the branch you are releasing *from***, not on what fed it — the fuzz
  job is `main`-only, so a green `make check-full` and a green PR say nothing about it
  (`RELEASING.md` step 2b, which exists because v2.11.0 was tagged on exactly that gap). And when a
  sequential gate is red, treat **every later stage as unrun**, because it is.

- **What a parser accepts, its writer must be able to emit.** Three of the four defects were the same
  shape: the accept-set and the emit-set had drifted apart, so a value this node took in, it could not
  put back out. An `/a2a` credential whose ASCII check read the *encoding* (`"\u0809"` is an ASCII
  header carrying a non-ASCII principal); a replay trace losing a bare `\r`, because `str::lines()`
  strips one only when it precedes `\n`; a bundle value trimmed *inside* its quotes. Each parses, none
  survives being written back — and a peer forwarding what we accepted would refuse it.

  The fourth is the general case: `split_once("\": \"")` searched for a delimiter that also occurs
  **inside an escaped key**, so a key of `"` came back as `\`. That one could not be patched — *a
  literal-substring split cannot tell a real delimiter from one inside a quoted string, because the
  information it needs is not in the substring*. It takes a scanner that knows where a string ends.

- **Search the alphabet, do not sample it.** Two fidelity tests for the bundle codec already existed
  and passed throughout, because they used ordinary strings and ordinary strings round-trip fine. An
  exhaustive sweep over the characters that break flat text formats — quote, backslash, the whitespace
  family, the delimiters, the control bytes, every pair up to length two — found **7,092 of 17,556
  pairs corrupted**, then **1,729 more** behind the first fix. Both defects lived in characters nobody
  writes on purpose, which is exactly what an example-based test cannot reach
  (3,808 decodes, 0 panics). **Noise tests the entry check; only mutation tests the decoder.** Every
  mini-fuzz seed now **asserts its own reachability** before being mutated.
- **A public type is not public until it is re-exported, and only an out-of-crate test can tell you.**
  AE1 added `MandateBinding` / `MandateState` as public types on a public field of `ActionEnvelope`
  and left them out of the crate's `pub use`. Every in-crate test passed — in-crate code resolves
  them through the module path — while an evaluator in another crate could *receive* a mandate and
  had no way to name it, which breaks the seam's whole premise that the evaluator is **replaceable**.
  `tests/ae_external_adapter.rs` exists for exactly this and did not catch it, because its foreign
  adapter never used a mandate. **When a seam's promise is "another crate can implement this", the
  test that proves it must exercise every new surface**, or it certifies the surfaces it happens to
  touch and nothing else. Deleting the `pub use` now fails it with `unresolved imports`.
- **A `tests/` binary that CI compiles and never runs is not a gate, and a freshness rule without an
  expiry test is not covered.** Two public regressions in the same two releases, both found by an
  external review (2026-09-26): `tests/gateway_mandate_external.rs` was added in #399 and broken the
  same day by #417 (attaching an authority now spawns the C10 sweeper, which needs a runtime), and
  nothing noticed through the v2.15.0 tag because `ci.yml` ran only the *other* root integration
  binary — `cargo check --all-targets` proves it compiles, not that it passes. And
  `declared_electorate_min` (#377) compared a Unix-ms stamp against the *monotonic* seam, whose
  origin is a year of nanoseconds, so the saturating subtraction was always `0` and the 30 s TTL
  never fired — a stale intent could wedge a group shut while the governor, reading the same key
  with wall time, had let it evaporate. The rule from both: **every `tests/*.rs` binary has a `run`
  line in `ci.yml`**, and **a documented expiry has a test that crosses it** — written first and
  seen to fail. [log](../.log/2026-09-26-review-f7-f9-doc-drift.md).
- **A test whose name outruns what it can detect is worse than no test.** The journal's allocation
  bound has no failing test: `vec![0u8; want]` goes through `alloc_zeroed`, which the OS satisfies
  with lazy zero pages, so a 4 GiB request succeeds instantly, the next `read_exact` fails, and the
  outcome is *identical* with or without the bound. Deleting the bound was tried; every assertion
  still passed. The rule was extracted into a `record_fits` predicate that **is** falsifiable, the
  behavioural test was renamed to what it shows, and the limit is written in its doc comment. Gating
  the allocation itself would need a counting `#[global_allocator]` across the whole test binary —
  rejected as disproportionate, worth revisiting if the family recurs.

**The four the sweep named, and what measuring them showed.** An unqualified list of "unfuzzed
parsers" reads as a list of vulnerabilities; this one overstated the risk, so each was measured:

| Parser | Outcome |
|---|---|
| `agent/journal.rs` framing | **Real, fixed — twice.** A `u32` length straight into a `vec` (bound checked *after* the read, never for the first record), and `count_records` counting a torn tail because **a seek past EOF succeeds** — so it disagreed with `read_journal_from` about how many records exist, and it drives the next append's seq. That fix (v2.10.0) was *counting only*: the torn frame stayed on disk and the next append was acknowledged behind it, where its claimed length swallowed the new bytes (the 2026-10-04 review's F02). Since realignment repairs R1, `open` truncates the torn tail before the writer exists, takes an exclusive lock on `<path>.lock`, and poisons the writer after a failed append; the witnesses are `journal_repair_tests.rs`. |
| `control/ledger.rs:333` | Reserved surface — returns `Option`, cannot panic, every caller is a `#[test]`. |
| `control/ledger.rs:362` + `serde_fixint` | Live, and **survives**: 20k mutations, 3,808 decodes, 0 panics. The unchecked `remaining()` subtraction is unreachable — reads check length first. Fuzz-targeted anyway, because a hand-rolled binary decoder on disk is the M2 Run-20 shape. |
| `mycelium-commitment/src/lib.rs:482` | `serde_json`, memory-safe. The gap is **provenance, not a decoder bound**: `Offer`/`Award` are unsigned and `award()` picks from them. A design question for an open contract net, still open. |

**The wire's bytes are pinned, and one version is spoken.** `tests/fixtures/wire/13.txt` holds every TCP frame, UDP datagram and
consensus message, written by `generate.py` beside it, which uses no Mycelium code. It also holds a real decision envelope,
leased and permanent, the bulk ticket, and an RPC's caller envelope; the store's values are pinned elsewhere. `WIRE_DIGEST` must be
the digest `generate.py` prints, of the file and of the signed bytes in `tests/fixtures/sig-v3/` (the file's own signatures are filler). Five tests read it, one where each is encoded: `every_frame_is_the_pinned_bytes` (`codec.rs`), `every_datagram_is_the_pinned_bytes` (`swim.rs`),
`every_consensus_message_is_the_pinned_bytes` (`src/consensus.rs`), `every_bulk_ticket_is_the_pinned_bytes` (`src/agent/bulk.rs`),
`every_caller_envelope_is_the_pinned_bytes` (`src/agent/gateway_caller.rs`). The first three fail on a variant that is not in the file. When the
bytes may change is at `WIRE_VERSION` (`framing.rs`).

**Refusal of 2.x** has two tests. `src/wire_refusal_tests.rs` sends a live node the bytes a released 2.46.0 sent
(`tests/fixtures/wire/2.46.0.txt`, a capture) at both doors. `scripts/test-wire-refusal.py` runs the released 2.46.0 binary beside this
build, both directions, and is CI's job `wire-refusal`, alone because it downloads that release: a failure to
download says so. **The datagram door was found by the first one:** the failure detector has a version byte of its own,
so moving the frames' alone left a 2.46 node a member here, over UDP.

## A local gate predicts CI only where it runs the same things (2026-09-22)

Three times in one week a green local gate meant less than it looked like, in three different ways.
The pattern is worth more than any of them:

| Gate said green | What it had not run |
|---|---|
| `make check-full` before tagging v2.11.0 | the **fuzz** job is `push`-to-`main` only — it had been red for 22 runs, and seven of twelve targets had never executed |
| a unit test on `PreflightRefusal::error_data` | the **surface**: `/mcp`'s refusal body was asserted over a socket, `/a2a`'s never was, which is why the two drifted |
| `make check` on the body-binding change | `cargo build --examples` — CI builds them, the gate did not, and a gallery example used the changed signature |

**A gate that does not run what CI runs is not a prediction, it is a hope.** Two fixes came out of it:
`RELEASING.md` step 2b (check CI on the branch you are releasing *from*), and `make check` now
builds the examples. The general rule is the cheap one: when a local gate and CI disagree about
*scope*, the local gate is the one that is wrong, because CI is what decides.

The corollary is about sequential gates. The fuzz job stops at its first crash, so while it was red
**every later target was unrun, not passing** — four defects were queued behind one. Treat a red
sequential stage as a wall, not a single failure.

## A green run is evidence about that run (2026-09-24)

The page above is about gates that did not *run* the thing. This one is about gates that ran and
still told you nothing — two cases on one day, which is what made the shape visible.

| What went green | Why the green was empty |
|---|---|
| every pre-merge gate on the `require_identity_proofs` default flip | nothing was testing the *default* — every test that exercises the flag sets it explicitly. (The flip was then reverted for a failure it turned out **not** to have caused; see the third rule below) |
| `auto_election_is_deterministic` for four days after the rule became rendezvous | the assertion (*lowest id wins*) had become a **coin flip** — kernel-assigned ports, and `hash(ring, node)` favours neither — so two passes on `main` were two heads, not two checks |

**Neither test was wrong about what it asserted. Both were wrong about what their passing implied.**
The first shipped a default nothing was checking. The second passed twice by luck and failed on the
next unrelated branch — an identity-proofs revert — which is the only reason anybody looked.

Three rules come out of it. The third was learned the hard way, hours after the first two were
written:

1. **A config default whose only failure mode is a race between processes is not testable by the
   suite that gates the PR.** Flipping one needs the Docker suites deliberately, before merge, or
   it needs the window designed out. A green `make check` on such a change is not evidence; it is
   the absence of a gate. (The revert and its full account:
   [`../security.md`](../security.md), `.log/2026-09-24-identity-proof-default-revert.md`.)
2. **Assert the property, or compute the expectation from the rule — never restate the rule in the
   assertion.** `assert!(ts1.is_primary())` names an answer the rule happened to give; *exactly one
   primary, and it is the node `mycelium::election::winner` names* is the property, and it stays
   true across a rule change or fails honestly. The wiki's failover assertions
   (`is_curator() ^ is_curator()`) survived the rendezvous change untouched for exactly this reason
   — they never named the rule. The tuple-space one did, and rotted silently.

3. **A red run is evidence about that run too — including about its cause.** The identity-proofs
   flip was reverted on the reasoning *it was the only change in that commit, and the suite went
   red*. That reasoning never checked whether the mechanism could reach the failing test. It could
   not: the flag is inert without TLS, and the overlay suite's nodes configure none. The conclusion
   was written into six documents before anyone looked at `lifecycle.rs`. **Before attributing a
   failure to a change, find the path from the change to the assertion** — "only change in the
   commit" is a prior, not a mechanism. The leader-election intermittency it was blamed on is still
   open.

The failure mode to watch for in rule 2 is specific and easy to name once seen: **an assertion that
a rule change makes probabilistic rather than false.** It does not go red on the PR that breaks it.
It goes red later, somewhere unrelated, and looks like a flake.

## Golden on-disk fixtures replay in CI (V2, contracts axis)

`tests/fixtures/persistence/<format>/{wal.bin,snapshot.bin,expected.json}` are real files written by
the persistence writer of their format; `golden_fixture_replays_every_on_disk_format_of_this_major`
(`mycelium-core/src/persistence.rs`, `durability_tests`) walks the directories of this major, replays each through the
production `replay` + LWW apply path and checks `expected.json`. `fixint-v1` is the form of 1.0 to 2.x, which 3.0 refuses
by name (`deprecations.md` §303); its files are what the refusal is shown on. **A format change within a major adds a
directory; it never edits one** — every released file of that major must keep replaying. Regenerate a family only with its own
writer, by hand: `cargo test -p mycelium-core regenerate_golden_fixture_kv_frames_1 -- --ignored`. The
fixture deliberately holds a WAL-only record *older* than the snapshot watermark (durability
invariant 2) and a tombstone. Record: `docs/design/contracts-receipts.md` §9.

## Coop demos: wasm is opt-in (fast non-wasm builds)

`examples/coop` gates `mycelium-wasm-host` (→ wasmtime/cranelift) behind a `wasm` feature. The bins
that need it (`required-features = ["wasm"]`, eight by the manifest): `provisioning`, `catalog`,
`mcp_toolgrowth`, the two `*_viz` variants `provisioning_viz` and `catalog_viz`, the model demos `model_deploy` and `reheal_deploy` (code runs manual: they need a
local Ollama and `MODEL_GGUF`), and `stem_driver`; the other demos — e.g. `cargo run --bin
diagnostics` — build **without** compiling wasmtime. `ci_smoke.sh` enables `--features wasm` for the
three CI demos that need it; a dev iterating on any non-wasm demo skips the heavy build entirely.

## The stem-examples suite: the same demos, as stem nodes (X2, 2026-09-30 → 10-01)

`make test-stem-examples` (CI: `cluster-suites.yml` job `stem-examples`, path-filtered like the
other Docker suites) runs each artifact-shaped co-op demo as stem nodes from one image
(`docker/Dockerfile.stem`) fed only its declaration directory (`examples/units/<demo>/`), with a
driver (`examples/coop/src/bin/stem_driver.rs`) playing the roles the plan keeps as code and
printing the **same markers** the code run prints — `make examples-both-ways DEMO=…` greps one
contract twice. Profiles: `provisioning` (incl. shadow-then-accept), `catalog` (incl. the peer-cache
late joiner), `mcp_toolgrowth`, and the three that run against a **real model in a pinned Ollama
container** — `model_deploy`, `reheal_deploy` (the origin killed, the survivor answers routed
inference), `llm_agent`. This is where the model demos run in CI at all: their code runs stay manual.
The lessons it taught are dated in `.log/` (`2026-09-30-x2-stem-examples.md` onward): a library on
disk is not a catalogue (a librarian publishes it); a librarian manages only its own key's lines; the
checker accepted a placeholder publisher key the stem refused.

CI additionally gates `tsc --noEmit` + `jest` (mycelium-ts — every file jest's `testMatch` collects, the live ones skipping
themselves there; then `tests/live` again against a `mycelium` node the job starts, with `MYCELIUM_LIVE_REQUIRED` set so a missing node variable
fails the step rather than letting every live test skip green — since 2026-10-05, realignment repairs S4), the AFN smoke (pull+push), the coop
smoke, time-boxed fuzz (skipped on PRs), and `cargo audit` (RUSTSEC). **Don't trust a
memorised test count** — the counts grow every PR; run the suites for the live total (the
CLAUDE.md count bullet drifted twice before this rule).

## The root test build always has `tls` on — a `cfg(not(feature = "tls"))` test never runs (2026-10-02)

`mycelium-effects` is a root dev-dependency with its `envelope` feature, and `envelope` enables
`mycelium/gateway` and `mycelium/tls`. Cargo unifies dev-dependency features into every test build of the
root crate, so `cargo test --lib --no-default-features --features gateway` still compiles the root with `tls`
on. Two consequences, found writing I1's refusal tests (`docs/plans/guarantees-and-rule-catalogue.md` §8):
a test gated `#[cfg(not(feature = "tls"))]` is silently absent from every `--lib` run (the filter matched
three tests and ran two), and **the root's non-`tls` code paths — every `#[cfg(not(feature = "tls"))]` arm
in `lifecycle.rs`, `http/`, `confinement.rs` — are not exercised by the library suite at all.** They are
exercised only by a plain build of the binary (`cargo build --no-default-features --features cli,gateway
--bin mycelium`), which takes no dev-dependencies. That is how `a_tls_table_this_build_cannot_enforce_refuses_to_start`
was verified: the binary started with a `[tls]` table and listened in plaintext before the fix, and refuses
by name after it. The lib test that stated it never ran; since 2026-10-08 it lives in `mycelium-tls-free-tests`
(`mycelium` built with `gateway` and without `tls`, run on its own in CI), and `check-test-inventory.py` refuses a
root test whose gate no test build satisfies — it models dev-dependency unification now.

Does the same hold for `compliance`? No — nothing in the dev-dependencies enables it, so
`not(feature = "compliance")` tests do run. Check `Cargo.toml`'s dev-dependency features before trusting a
negative feature gate.

## Toolchain is pinned — bump it deliberately

`rust-toolchain.toml` pins `channel = "1.97.0"` (was floating `stable` until 2026-07-02; 1.96.0 until 2026-12-06), and
the CI jobs pin `dtolnay/rust-toolchain@1.97.0` (the fuzz job stays on `@nightly` by necessity). This exists
because a new stable ships new clippy lints that redden `-D warnings` on unrelated PRs the
moment a runner picks up a newer stable than a dev has locally — it bit twice in one session
(`int_plus_one`, `manual_is_multiple_of`; analysis Runs 28–29). To upgrade: bump the file
**and** every CI `@1.9x.0` ref together (27 in `ci.yml` as of 2026-12-06), the release job's commit-pinned
`dtolnay/rust-toolchain` (the action's version branch head, `release.yml`), and the builders of the three Dockerfiles
that build shipped or suite binaries. `Dockerfile.node` takes the full `rust:X.Y.Z-slim-bookworm` tag by digest, so the
digest covers the compiler. `Dockerfile.stem` and `Dockerfile.confined-fleet` take the tag. The other Dockerfiles
(`docker/Dockerfile`, `.federation`, `.llm-agent`, `examples/fluid_pipeline/*`) may stay on older `rust:` images. Each
copies the repository, `rust-toolchain.toml` included, so their image only carries rustup, which installs the pinned
toolchain at build time. Bump all of these in their own PR, after running the full
`-D warnings` matrix on the new version — never let it float again.

## Multi-node consensus tests need listeners everywhere

`cluster_propose`/`consistent_set` compute quorum from live peers; peers without
`start_consensus_listener` never vote and every ballot times out. A test omitting this
passes only via accidental single-node quorum. Pattern (and the peer-ready poll) in
`src/lib_tests.rs::consensus_pair`: poll `test_util::peered(&a, &b)` — each holds the other — for every pair the
ballot crosses, not `!a.peers().is_empty()` (see the next section).

### A member can answer after the decision, with a refusal (#951, 2026-12-10)

A proposer counts itself (`voters.insert(self…)`), commits on `⌊g/2⌋` remote votes, and records the decided floor
(`record_decided`) before `group_propose` returns. Every member, the proposer's own listener included, answers the
`PROPOSE` from its listener's queue, so it can hear it after the floor reached its node. That happens through the
proposer's own store, the gossiped `consensus/decided/` key or the commit. Then `claim` (`ballot > floor`) refuses it:
a `PromiseTerm` and a `Nack` to the proposer, no vote. A test that waits for a member's votes after the commit waits
for an answer that may never be a vote. Wait for **an answer**, either the vote or the `Nack`, and assert on the
votes that came. Only the quorum the proposer needed is sure to have voted. `hold_proposals`
(`src/consensus.rs`, test-only) holds a node's listener before its claim and forces the order. Under load,
`vote_sends_in_a_full_mesh_are_the_models` missed its proposer's own two vote frames in 6 of 58 runs. Its settle now
waits for the proposer's own answer, which is counted on the proposer's node (`consensus_vote_cost_tests.rs`,
`answers`), and the result was 199 of 200 runs passing. Waiting for every member's late answer was tried and dropped:
a remote frame lost under load then never settles (#953). Wait for what is counted locally, not for what has to cross
the wire. `Nodes::proposer_heard` in `consensus_votes_to_proposer_tests.rs` had the same wait.

**The proposer's own refusal is not ordered before a remote vote** (2026-12-15). The proposer's claim goes through the
shared acceptor memory, and its listener answers the same `PROPOSE` from its queue. When the listener refuses (a live
record of another value, say), that refusal and a remote member's vote reach `collect_one_ballot` in either order. Its
`select!` is `biased` and polls votes first. A remote vote read first makes a quorum with the proposer's own claim. A
test that pins "the refusal ends the ballot" pins one interleaving. Assert what both keep. CI met the other order once
in `where_the_group_is_not_known_a_recarry_…`. Its refusal path ended *not decided*, and the vote path ended
`Superseded` at the live record, so the migration completed with a conflict. `hold_proposals` on the proposer's own
node forces the vote-first order (`…_whose_own_refusal_is_late_…`). Dropping the remote member's vote frames at the
proposer (a frame filter on `VoteForValue`, letting its promises through) forces the
refusal-first order (`…_whose_own_refusal_is_first_…`). Forcing only one order leaves the other unpinned.

### The ballot key is an LWW liveness aid, not a max-register (#876, 2026-12-22)

`consensus/ballot/{slot}` is written by the proposer's `raise_ballot` (higher-only, against its local copy) and by every
voter after its acceptor fsync, unconditionally (`src/consensus.rs`, the listener's `kv_set_returning` of
`consensus_ns::BALLOT`). Last writer wins, so a late vote from an earlier election can lower the key after a test has
seen it high. A test premise such as "the next draw is above b′" that rests on writing the key and seeing it once is a
flake. Put the premise in node-local state instead: the proposer's own acceptor promising b′ to another proposer
(`prepare_slot`) refuses every own prepare at or below b′, so the draw goes above b′ whatever the key says.
`d1_a_renewal_never_adopts_a_lower_value_over_its_own` (`src/agent/lock_lifecycle_review_tests.rs`) does this, and
lowers the key on purpose after its wait, so it always runs the interleaving that failed. A higher-only check in the
voter would narrow the window but not close it: no node can promise that a shared LWW key is monotonic.

## A local emit is not a delivery (2026-10-08, #568)

`mesh().emit(…, SignalScope::Cluster | Group, …)` delivers to this node's own handlers through the same probabilistic
shed as any other signal: admitted with probability `1 − fill`, where fill is the kind's handler-queue or gossip-shard
fill (`ops::deliver_locally`) — for the handlers, the *least* full open subscriber since 2.32 (row B; it was the max, so
one subscriber that never read held the kind at 1.0 — a test that fills a stalled subscriber must now watch that
subscriber's own depth, as `the_tripwire_holds_under_a_loaded_signal_queue` does). On a started, quiet node fill is 0 and the emit
always arrives. It is not 0 right after traffic: when `cluster_propose` returns, the proposer's own COMMIT still sits in
the listener's 256-slot queue (fill 1/256, a ~0.4% shed), which is how `test_commit_conflict_tripwire` failed once
under the strict compliance gate (#568). Nor on an *unstarted* agent after any KV write: the frame stays in a gossip
shard that never drains (fill 1/1024) — the 2026-10-02 precedent (`.log/2026-10-02-group-quorum-test-shed.md`), and
`test_signal_group_admitted_when_member` had the same latent shed. A test that needs a signal to arrive re-emits until it
observes the effect (the tripwire firing, a second subscriber seeing the frame), bounded; one that checks a signal *had
no* effect first observes that it arrived, or the check passes vacuously. `the_tripwire_holds_under_a_loaded_signal_queue`
drives the COMMIT fill to 0.9 for the forged frame's first emit, and fails the single-emit version three times in three.

A *received* Cluster or Group signal takes the same roll in the reader's `Signal` arm (`connection.rs`, the `admit`
match), and a delivery is itself traffic: the delivered signal waits in the subscriber's queue (1/256) and, for a kind
with a worker, the quorum evidence it writes (`ops::gossip_evidence`) waits on the gossip shard — 1/64 on a test's
64-slot channel. So a reader test that sends two Cluster signals back to back and asserts both delivered fails about
once in 64 (`a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted`, 20 in 1,000 locally; CI on #969).
The structural fix: send the first alone, fence it with a write that is not relayed (TTL 1), drain the shard and the
subscriber, and assert the subscriber's fill reads 0 before the next is sent — `combined == 0.0` admits by
construction. The test drains both queues before the next send. The subscriber's fill is read as a value
(`fill_ratio`); the shard's is read on the shard channel's own receiver, which the test holds: it asserts the
delivery's evidence is queued there before the drain, and the drain (`ttl960_relayed`, `try_recv` until empty) leaves
it at 0 (the housekeeping PR #978; before, a `try_recv` after that drain was the check, and could not fail).

## A record's first copy may come by anti-entropy (2026-12-25)

Two linked nodes have two routes for one write: the gossiped frame, and an anti-entropy pull from whoever holds it. A
node pulls when a peer joins its set and then once per window, so a pull can answer with a record before the frame that
carries it is read. A test that asserts *which* route a record took (the split detector's door, for one) is asserting
the winner of that race. Accept the pull as an answer, offer a fresh key, and require the gossiped copy to win within a
bound; any third answer still fails
(`agent::split_decision_tests::a_relayed_commit_names_its_signer_where_verified_and_a_copier_elsewhere`, failed once in
CI on #1142, a docs-only change). A test of what a record *does* on arrival needs none of this.

## Lag is modelled at the reader, not by emptying the store (2026-12-26, #1113)

"This node has not seen the record" was written as removing the key from the node's store and caches. A copy still on its
way then puts it back: the poll before it waited for the record at three nodes and removed it from two others, which it
had not waited for. The state is only true while nothing arrives, so hold it where records arrive: a frame filter
(`test-frame-filter`) on the node, set before the record exists, dropping every key that carries it, by gossip and by
state pull, and lifted once the step that needs the lag is done. Assert the setup where it is used, so that a filter that
misses a key fails there and not three steps later
(`a_drop_needs_a_retirement_elsewhere_and_a_forced_drop_that_races_a_retirement_is_a_detected_conflict`).

## A bound shorter than the period it waits on (2026-12-26, #1132)

A record written before a node joined reaches it by a state pull, and under SWIM the node pulls on its health tick: 10 s
by default, and from one peer once in three ticks. A test that allowed 10 s allowed one pull. With the first tick before
the peer was known, or that pull unanswered, it read the empty store and named the wrong fault. Lengthening the bound
hides it; shorten the period instead (`health_check_interval_secs = 1`), so that a missed pull is made again well inside
the bound. And assert that the record arrived before asserting what the node made of it.

## A test that needs one clock reading takes it, not races for it (2026-12-26, #1185, #1189)

Setting a clock and then calling the code that reads it leaves room for another reader. A test pushed a node's HLC to one
tick before the one it wanted and asked over HTTP; a background write took the tick. The door now asks
`SpentDecisions::mint_tick`, which a test can answer. The other form is real time: a script's self-test gave stubs 5 s of
wall clock, and a loaded machine spent it starting them. It now runs the script on a clock that only the script's own
sleeps move, so its cases count polls exactly, and the stub ends a loop that forgot to sleep.

## `… | grep -q` under `pipefail` can miss what it found (2026-12-26)

`grep -q` leaves at its first match. A producer that is still writing is then killed by SIGPIPE, the pipe's status is the
producer's, and the match reads as a miss: 5 in 18 000 for 3.5 kB from `printf` on a loaded machine, and every time once
the text is larger than the pipe holds (64 kB). Where a match means failure, the check then passes. Under `pipefail`, read
a value with `grep -q … <<<"$out"`, and capture a command's output before reading it.

## A held hook models the fault, not more than it

A test hook that holds a path must hold what the fault it stands for would hold, and no more (2026-12-17). The M4
tests' `WalHandle::hold_appends_under` stands for a disk that does not acknowledge quorum evidence; it also held any
record a connection reader *received* under that prefix, which no disk does: under §9 O11 a reader waits at the bounded inbound lead or a full writer channel, never on one
record's ack. An
anti-entropy answer that carried a provider's own evidence back stopped its reader for good, and the storm-of-cancels
test's later write never arrived — a flake 1 in 40 under eight parallel runs, invisible in isolation because the pull
rarely fell inside the hold. The hook now holds only the node's own evidence appends (`append_inbound` takes no hold
point; `lib_tests::a_received_record_under_a_held_evidence_prefix_does_not_hold_the_reader`). When a held test fails
at a step the hold should not reach, check what else the hook's predicate matches.

## Structural polling, not fixed sleeps

Assert cluster state with a predicate poll (`poll_until(|| test_util::peered(&a, &b), …)`), not
`sleep(300ms)`. A fixed sleep passes by luck on fast machines and hides the race on slow
ones; the structural poll converts a timing race into a deterministic failure.

**Poll for the peer you need, not for any peer** (2026-12-15). `!a.peers().is_empty()` holds as soon as A has *a*
peer; with a third node in the test, that can be one the operation does not cross while the one it does is still
unknown. `src/test_util.rs::peered(x, y)` is the named-pair form (each holds the other in its peers table); a
multi-node gate polls it over every edge the operation needs (the random-partial-mesh test polls every edge of its dial
graph). In a two-node test the two forms coincide, so the old polls there were not wrong, only weaker than they read;
the consensus pair helpers use `peered` so a third node added later cannot open the gap.

`peered` reads membership's table, not the transport: peer exchange (`known_peers`) and SWIM's `BecameAlive` put a
node there on hearsay, so in a star A→C, B→C it can hold for A and B before either has dialled the other (a review saw
that in 6 of 16 runs). That is the right gate for a ballot, whose quorum is computed from the same table. For a
one-shot Individual send between nodes that share a neighbour, gate on `connected_peers()` or on a delivered marker
exchange (`consensus_votes_to_proposer_tests`' `markers`).
`lib_tests::test_peer_ready_poll_waits_for_the_named_peer_not_any_peer` pins `peered`'s definition (it is false for two
nodes that have never met while each has a peer); it does not guard the call sites, and a site reverted to the any-peer
form would stay green.

**Before a two-node consensus race, prove the transport too** (2026-12-22, #882). A node that dials its peer before
the peer listens has its writer refused and put into the reconnect backoff (half to one and a half of
`reconnect_backoff_secs`, 2.5–7.5 s by default), where it drops every frame it is handed (`mycelium-core/src/writer.rs`).
The peer's SWIM ping or connection makes the pair `peered` meanwhile, and with two nodes there is no other route, so a
ballot started then loses its prepares and promises to a phase-1 timeout. `test_util::linked(x, y)` is `peered` plus a
connected writer each way (`connected_peers()`: a connected writer is not backing off), and `test_util::linked_pair`
builds a pair that never dials an unbound port (A starts with no bootstrap peer, then B with A) and returns once it
is linked. The consensus pair helpers in `overlay_consistent`, `lock_service` and `lib_tests` use it;
`test_util::tests::peered_holds_while_a_writer_backs_off_and_linked_waits_for_it` pins the gap with a refused first
dial. The gap was latent in those helpers, not a shown cause of #882's flake: since the 2026-09-13 marker grace
(`src/agent/lifecycle.rs`) a node's first dial comes about 5 s after its start, so the old order refused it only
when B lagged A by more than that. `linked_pair` makes it structural. Other two-node pairs built in the old order
(each bootstrapping the other, started in turn) remain outside consensus races; `lock_lifecycle*`'s meshes already
dial only nodes started before them.

**A cap on what a node dials is not a cap on what it answers** (2026-12-16). `max_active_connections` (and the auto
fan-out) bounds the peers a node forwards gossip to (and, with SWIM off, pings); a peer that dials it is still answered
on the node's own writer to that peer — the ping-back and pull to a new sender, or with SWIM off the ping-back to a
connection's first Ping (`mycelium-core/src/connection.rs`, the Ping arm's `answer` and `sender_is_new`), the reply to
a `StateRequest` — and that writer idles out after `writer_idle_timeout_secs`. A test that
needs "A has no writer to P" must keep P from dialling A, not only cap A: with SWIM off, P learns A second-hand from a
shared neighbour's `known_peers` and its next health tick (every 10 s by default) pings A and pulls A's state.
`request_room_tests::a_request_with_no_direct_writer_is_relayed_through_the_shard_counted` caps P's table at one peer
(`max_peers = 1`) and asserts P never learns A; before that it failed whenever its line took past P's second tick to
link (CI, PR #1006's run).

**With SWIM off, a link waits out the start-up jitter** (2026-12-23, #1135). No peer learns another before the health
monitor's first Ping (`src/agent/tasks.rs`, `run_health_monitor`: the `health/jitter` wait, then the hello and the
start-up pull), so neither membership nor a link forms before it — a KV write's fan-out can open a TCP connection
earlier (`src/agent/lifecycle.rs`), but peers are learnt only from a Ping. That wait is `[0, health_check_interval_secs × 500)` ms unless
`health_check_max_jitter_ms` caps it: up to 5 s at the default 10 s interval. A peer-ready poll whose budget is not
well above that races the draw. `test_individual_signal_reaches_unpeered_target_via_relay` polled its A → B → C line
for 5 s with the default and failed on a loaded CI run; with the jitter planted at the top of the range it failed every
time. SWIM-off multi-node tests cap it (50 ms is the convention; `consensus_votes_to_proposer_tests::Nodes::start`
does it for every node). Under SWIM the UDP prober forms membership on its own interval and the wait does not gate it.

**After a restart, a negative assertion waits on the frame's own receipt, re-sent until it arrives** (#1084,
2026-12-22). A write to a peer that is down is dropped while the writer backs off, and one written as the peer's process ends goes
with it. A forgery sent once and then read as
`!landed` either flakes (when a control behind it is lost) or passes without having been read. The restart tests in
`lib_tests.rs` (and two live revocation tests) re-send the forgery through `forgery_reaches` until the copy's own nonce
is in the receiving node's seen-set (`ShardedSeen::contains`, test-support): the `SignedData` arm notes the nonce, in test builds, before
it checks the signature, then checks and applies the frame without yielding, so on a current-thread runtime (which the
helper asserts) the verdict on that copy is in the store and counters when the receipt reads true, and no settle sleep
follows. Where the forgery is signed by a revoked key, the test also reads `kv_revoked_key_refused` after the receipt.
Tests with no restart in them have the
same hole without the flake: a forgery lost on the way passes them. `unsigned_forgery_reaches` is the receipt for an
unsigned frame, `poison_identity` asserts that B's store holds the record it plants, and `mycelium test --faults`' revoke
class sends its forgery again until the peer counts a refusal (#1117). A control sent once behind the forgery, on the same shard, is not a
receipt: it can be lost on its own, and a frame keyed for one peer is routed by different rules from a frame for all.

**Poll the predicate you actually depend on.** A structural poll is only as good as what it
proves, and the easy mistake is gating on the readiest signal rather than the needed one. CI's
reason-node job waited for `/health` and then dispatched through the gateway: `/health` proves the
HTTP server is up, while a gateway refuses to route to a provider whose
`sys/caller-context/` marker it cannot see yet (item 7), correctly answering HTTP 412 rather than
running the call as the node. That marker is published lazily and must then gossip, so between
"healthy" and "dispatchable" every call is a 412 — which reddened the Python SDK job on 2026-09-15.
The gate now polls until both markers are visible on the dispatching node. Since #802 a door that chooses its provider
passes over one whose marker it does not hold and answers its "no provider" (`404`, `-32601`, `skill not found`)
rather than 412 — still not "dispatchable", so the poll is unchanged; only a named target (`/gateway/rpc/call`) still
answers 412. Integration scenario 13
had the sibling version of this (a gossiped role record that survives a restart, so "primary" can be
stale), and the client-deadline section below has the third. Before trusting a readiness poll, ask:
*if this predicate is true and the next line still fails, what did I fail to prove?*

**And poll it in both directions.** The tool ad and the caller-context marker are the *gateway's* view of the
provider; a call also needs the *provider's* view of the gateway. Under `tls` the provider verifies the envelope's
signer against `trusted_keys(gateway)` (`src/agent/gateway_caller.rs` `verifying_keys_for`; the public read is
`GossipAgent::trusted_identity_keys`). It learns that key from at least three sources, and this list is the ones
seen, not a proof there are no others: its own outbound handshake to the gateway (`mycelium-core/src/writer.rs`,
`record_anchor`); the gateway's sealed `sys/identity-signed/` record (with the legacy `sys/identity/` and
`sys/identity-proof/` pair), validated by the identity watcher and the start-up prewarm (`src/agent/lifecycle.rs`,
`start_identity_watcher` / `prewarm_peer_keys` → `identity_resync`) into `peer_keys`; and the gateway's
`sys/identity-cert/` record, folded into `key_standing` (`src/agent/revocation.rs`, `refresh`) — which, once it
anchors the gateway, is the only one that counts. None is a precondition of the gateway seeing the provider's records —
those can reach the gateway through a third member while the provider's own writer to it is still in reconnect
backoff — so a call sent in that window is refused `-32022 unknown_signer`, before anything runs. A gateway sends it again for
at most 3.1 s (`gateway_caller::call_until_known`); after that it is the answer (at `/mcp` it gives back a grant it presented,
since #752). The Eve fleet job failed this way once, in run 42752640837 (2026-11-10); a
provider made to learn keys late reproduced it 3/3. The nodes of `examples/eve_fleet_node.rs` and
`examples/strands_fleet_node.rs` now print `ready` only once `trusted_identity_keys` is non-empty for every other member.

**A negative assertion at a node waits for the record it judges** (2026-12-22, #837). "The tripwire counted nothing"
or "the old record did not win here" is true of a record that never arrived, so a sleep before it proves nothing. The
K2 test of a returning owner (`src/agent/fleet_history_tests.rs`, `a_returning_nodes_newer_records_survive_a_collector`)
slept 2 s and read a counter nothing could have moved: the owner's first heartbeat after the restart replaced the
collector's tombstone at the collector, which then had nothing to send, and the owner's next tick re-stamped the key
anyway, so a missing `reassert_own` passed it. The form now: the sender drops the receiver's newer copy (a frame
filter), so it still holds the record under test; the receiver's own writers of the key are held; the receiver waits
on `WalHandle::pause_inbound_after_apply(key)`, which fires after the apply and the tripwire's judgement whatever LWW
made of it (every outcome but `Refused`), and the two ask each other for anti-entropy until it fires, bounded past the
sender's 9 s per-connection cooldown (the sender's pull is what makes its filter load-bearing: without it the pause
never fires). The WAL exists only once `start()` has run, so a filter at the receiver drops the key until
the pause is set; at the pause the sender must still hold its record, which checks the filter's premise. Each
assertion was then shown to fail with its fault planted. The test needs `test-frame-filter`, so it runs strict by name
in its own CI step (a pass on retry fails it), beside the flake-tier run on the full lib line.

The dual of that rule: **verify a new concurrency regression test against the broken code
before trusting it.** A timing-shaped test can pass on the bug it was written to catch — the
2026-09-02 pool-eviction gate's first draft (two threads + a start barrier) passed on the
pre-fix code because the barrier synchronized both first borrows past the buggy path, and even
a staggered start self-damped under real scheduling. The reliable gate asserted the *rule*
deterministically (drive two `asyncio.new_event_loop()`s and check which entries survive a
miss) rather than hoping timing exposes its violation
([.log entry](../.log/2026-09-02-360-review-fixes.md)).

## Env-var tests serialise on a lock

`apply_env_overrides` reads **all** `GOSSIP_*` vars, so any test that mutates one races
every other env test in parallel threads. Hold `config::tests::env_test_lock()` for the
guard's lifetime (added Run 28 after exactly this race).

## Ports

Use `crate::test_util::alloc_port` (process-unique, leased against other test processes since #1061,
bind-verified, confined below the OS ephemeral floor — PR #110 retired the parallel-suite flake family). Never hardcode.

**A shell harness that hard-codes ports keeps them below 16000** (below the ephemeral floor and below
`alloc_port`'s 16000..32000). A port inside the ephemeral range can be taken as the *source* port of any outbound
connection on the host — curl, an SDK's HTTP client, a node's own gossip writer. While that socket is open, and for up
to 60 s in client-side TIME_WAIT after it closes normally, a restarted node's bind fails with `AddrInUse`:
`SO_REUSEADDR` gets a bind past a TIME_WAIT socket only if that socket also had it, and outbound sockets do not. So
the port can stay blocked after every process is dead. Found by the AFN smoke's push-mode restart
(`examples/fluid_pipeline/ci_smoke.sh`, #893; the writer's own self-connect variant is #895).

**The same holds for an example's default port.** Six examples CI's `test-rest` job runs took a fixed default between
57310 and 57901 when `PORT` was unset; `identity_one_record` failed its start with `AddrInUse` on 57500 after the lib
suites had run (#1092). Unset, an example's port now comes from `tests/support/ports.rs`, one call per port (never
`base + 1`); `PORT` still pins it. A demo whose port is a documented address (a peer list, a container's
`-r host:57000`, a browser URL) keeps it: no CI step runs it on a shared host, and a collision where an operator runs
it is the operator's to resolve with the demo's port variable. Since #1092, `scripts/check-port-release.py` R8 refuses
such a literal in any `.rs` under an `examples/` directory; each kept one is baselined with its reason.

**Never pick a port by binding `:0`, reading it and releasing the socket.** Since #897 this is gated by
`scripts/check-port-release.py`, which runs in `make check` and in CI's clippy job and has a `--self-test`. The number
is in the ephemeral range, which every other `bind(:0)` on the host is served from (and, on Linux, every outbound
connection's source port). Another socket can take it before the node binds it. It failed `tests/causal_closure.rs`
in the v2.41.0 release gates, after this page had recorded the idiom as gone from `tests/` (below). By then 42 sites
had come back across tests, companions, examples and scripts.
- **Where `test-util` is not enabled** (the root crate's `tests/*.rs`, `examples/`, `examples/coop`), include
  `tests/support/ports.rs` by `#[path]`. It mirrors `alloc_port`.
- **A socket held on purpose**, for example a busy port planted while the code under test tries it, is listed in
  `scripts/port-release-baseline.txt` as `path:function:rule xN` with its reason. A new site fails until it is listed
  there. So does a count that changes (a second site inside a listed function is new) and a row that matches no site.
  A site the gate cannot place inside a function (top level, a `static`'s initialiser) cannot be listed; fix it.
- **Not scanned:** Python `socket.create_server((h, 0))`, TypeScript `listen({ port: 0 })`, a bind whose zero address
  is a variable, and port literals in any file but `.sh`, `.yml`, `.yaml` (R6) and `.rs` (R7). R7 reads one line at a
  time, except `NodeId::new` and `SocketAddr::new`, which it reads over the next four lines. So in Rust it misses a
  band number given as a bare argument (`start_node(20000)`), in an array or a range (`for p in 20000..20010`), held
  in a name with no `port` and no `u16` on its line, a `port:` field split from its value, or computed at run time.
- **A listener a test keeps** (bind `:0` and serve on it) is fine.
- **The gate also refuses a port literal in 16000..32000** in a shell script, a workflow or a compose file (R6), and,
  since #904, in a `.rs` port context (R7): `NodeId::new(host, N)`, `SocketAddr::new(ip, N)`, a `…port…` name given
  the number by `=` or as a struct field (`bind_port: N`, `http_port: Some(N)`), a `u16` binding,
  a `process::id()`-derived base, `127.0.0.1:N` or a literal formatted into `"…127.0.0.1:{}"`, an env default
  `("PORT_BASE", N)`, an address tuple, `--port N`; underscored literals count. In Rust:
  - a port a test **listens on** comes from `alloc_port` (one per listener, not `base + 1`);
  - a ghost or dead peer it **dials** comes from `test_util::refusing_port` (the root crate; `writer.rs` keeps the
    core's copy);
  - a `NodeId` that is **only an identifier** (a KV key's node segment, a member that is never dialled) takes a
    literal in the refusing band, so a dial to it, should one ever happen, is refused rather than reaching a test's
    listener. Before #904 several sat in 25000–27600, where a live test's own `alloc_port` number could equal one.
- **The mechanism is pinned** by
  `test_util::tests::a_port_another_socket_listens_on_fails_the_node_start_with_addr_in_use`.
- **On macOS an outbound connection's source port does *not* block the node.** The node's listener sets
  `SO_REUSEADDR` and `SO_REUSEPORT`, and those get past a connected socket there. On Linux it does block (#893).

**The fixed bands below 16000.** Before taking a new number, grep for it.

| Ports | Used by |
|---|---|
| 7101–9343 | CI's live suites |
| 10100–11399 | `coordinator_comparison_runner.sh` (the default sweep uses 10100–11141; a sweep past 11399 is refused) |
| 11500–13499 | `three_arm_runner.sh`, walked; `examples/three_arm_workdist.rs`'s `PORT_BASE` default (11500) |
| 14090 | CI's Keycloak |
| 14434 | the community smoke's mock LLM |
| 14461–14462 | `check-shipped-consent-refusal.sh` |
| 15400–15502 | the AFN smoke |
| **15700–15799** | **reserved for refusing ports**; identifier-only `NodeId`s in `.rs` tests (never listened on) |

11434 is avoided on purpose: a developer's Ollama may be listening there.

**A port that must refuse connects** comes from the refusing band, through `test_util::refusing_port` (the root
crate) or `mycelium-core/src/writer.rs::refusing_port` (the core's tests). Both skip a port anything listens on, on
any address. The probe binds `0.0.0.0` and `[::]` *without* `SO_REUSEADDR` (socket2). A `std` bind of 127.0.0.1 sets
`SO_REUSEADDR` and on macOS succeeds beside a `0.0.0.0` listener, which would then accept the "refused" connect
(#914's review; pinned by `a_port_a_wildcard_listener_holds_is_not_refusing` in both crates). Nothing listens there:
- no allocator walks the band and no harness hard-codes a listener in it;
- it is below every ephemeral floor, so neither a `bind(:0)` nor a source port lands on it, and a dial there cannot
  self-connect (#895).

Two other ways to get a refusing port do not work:
- **A released `:0` port:** another test can turn it live.
- **A socket held bound and never listening:** macOS drops the SYN, so the connect times out instead of being
  refused.

A UDP node that must not answer is a socket held and never read (`swim.rs::dead_node`).

**`alloc_port` is exclusive across processes, by lease (#1061).** Its 16000..32000 windows are seeded by pid, and two
concurrent test processes (CI's parallel steps, or a local run beside another worktree's) could land on the same
number: the number is free between the bind-verify and the node's bind, which for a multi-node harness spans every
earlier node's whole start. The node's listener sets `SO_REUSEADDR` *and* `SO_REUSEPORT`
(`src/agent/tasks.rs::new_listener`), so **both binds succeeded** and incoming connections reached either node; and
every test directory keyed by the port alone (`mycelium-votes2p-{port}`, `k2-fleet-{port}`, …) was shared, so one
process's `remove_dir_all` or WAL ownership lock refused the other's `start()` with `field 'persistence'` (#1061's
two `consensus_votes_to_proposer_tests` failures). Now the band is leased in 250 blocks of 64
(`tests/support/port_lease.rs`, the one copy, included by `src/test_util.rs::alloc_port` and `tests/support/ports.rs`):
- a process hands out a number only from a block it holds an OS lock on (`<temp>/mycelium-port-leases/block-N.lock`,
  held until it exits), and **each number of a block once** — a used-up block is never re-entered;
- when its blocks are used up it leases another, retrying every block another process held before (it may have
  exited);
- when no block is left it **panics, naming the counts** (its own blocks, the others held), rather than reissue a
  number. **The limit:** a full root-crate lib run leases about 36 blocks (measured 2026-12-20), so about six full
  suites fit on one host at once; a seventh may hit the panic. Run fewer;
- a lease file that cannot be opened or locked for any reason but another holder leaves that block unleased
  (bind-verify alone, as before), logged once on stderr;
- on a shared `/tmp` (#1065's review): the lease directory is used only if it is a real directory of mode `1777`
  (a process that creates or owns it makes it so). Another user's directory that is not `1777`, a symlink in its
  place, or a lease file that is not a regular file leaves the block unleased and logged. An existing lease file is
  opened read-only, so another user's block files still serve; a missing one is created with `O_CREAT | O_EXCL`, so a
  symlink planted at its name is never followed (`a_symlink_planted_at_a_lease_file_is_not_followed`);
- on a network filesystem the locks do not exclude other hosts (and on Linux NFS they are per process), which does
  not matter for loopback ports.

Pinned by `a_port_block_another_process_leases_is_never_handed_out` and
`a_process_never_reissues_a_port_and_retries_a_released_block` (`src/test_util.rs`). A port-keyed test directory is therefore this
process's. Not covered: an allocator that takes no lease (`src/faults.rs`'s production `free_ports`, an unrelated
program).

## Replay — its own page

Determinism, the nondeterminism inventory, the seams, scenarios A/B/C, the checked-in corpus and
the scheduler seam are [testing/replay.md](replay.md). They moved there when this page's replay
material outgrew a section: the lore is one subject, and it is the subject a session reaches for
when a recorded run does not reproduce.

## The federation transport's two-mesh test (item 2 PR 8, 2026-09-18)

`src/lib_tests.rs` → `federation_transport` (features `gateway` + `tls` + `a2a`, so it runs in the main
`cargo test --lib --features tls,metrics,a2a,llm` job). Two real meshes in one process, bootstrapped only within
themselves; domain A's first node also runs a gateway with `with_a2a()` and `with_federation_edge(...)`; domain
B talks to it only through a `FederationClient` over `reqwest`. The PR 1 harness's `assert_never_merged` was
lifted to a free function over `&[&GossipAgent]` so a node held in an `Arc` (the provider task needs
`request_principal`) can be checked by the same code.

What it proves, and how it is kept non-vacuous:

- **Bytes crossed.** A counter on the provider: exactly two dispatches in the whole run — the federated call
  and one anonymous A2A call (the unchanged path) — and *zero* from the eight plants at the gateway.
- **Never merged, with bytes crossing.** The harness assertions run last, after the call; the gateway node's
  peer table has exactly its own mesh.
- **Refused before any byte** is asserted by the error variant (`Link(Down)`, `Resolve`), not by absence of a
  dispatch alone.
- **A silent gateway is a real one:** a second client lists a dead port first; at-most-once is
  `DeliveryUnknown { attempted_via: ["gw-dead"] }`, repeatable fails over to the live one.

**Readiness, not sleeps.** The gateway's listener binds after `start()` returns. The tests wait on the
capability key (as the A2A caller test does) or, for a bare gateway with no capability, on a bounded
connect loop — the first draft probed too early and failed on `ConnectionRefused` (recorded here so the next
gateway test does not repeat it).

**What it does not prove:** the traces leg of the release gate; anything about TLS (plain HTTP on loopback);
policy change *mid-partition* (a revocation mid-session is exercised, a partition is not). *(PR 10a added the
signed catalogue: the first test's client requires alpha's key, and a client holding the wrong key is refused
`BadSignature` before anything is relied on; the second test's unkeyed edge is refused `Unsigned` by a requiring
client.)*

## The release gate's choreography (item 2 PR 9, 2026-09-18)

`lib_tests::federation_transport::the_release_gates_choreography_over_the_transport`, same features as above.
Every node runs the **enforced domain profile** (`DomainProfile::Enforced`: TLS, SWIM off) and the two meshes
use two different `auto_cert_dir`s, so two auto-generated CAs — which is what "independently admitted" reduces
to in one process. The provider lives on a plain node; the gateways only route, which is what makes one
replaceable. Steps: discover, invoke, a consensus round in each mesh, lose the only gateway, keep working
locally (gossip and consensus on both sides), change the grant mid-partition, bring up the replacement
gateway (its ports allocated up front — the client must know ≥ 2 gateways from the start), reconnect, retire
the dead gateway, present a credential issued before the partition and an expired one, then the harness's
three legs (below), then a rogue node holding B's CA bootstrapped at A.

The harness (`assert_never_merged`, now a free function over `&[&GossipAgent]`) has **three legs**: the
membership tables; the `cap/ grp/ sys/ consensus/` namespaces over keys *and* values; and the **connection
tables** — the *traces* leg: `GossipAgent::connected_peers`, the writers that hold a connection now, and the crate-internal
`writer_peers`, every writer — whom the node tried to reach, connected or not (since ER36, `deprecations.md` §217).
Its non-vacuity test (a deliberately merged pair must fail) now also checks the merged pair shows up in the
connection table, so leg 3 is checking a record a merge actually writes. The choreography adds explicit
`consensus_get` cross-checks of each mesh's slots on the other mesh's nodes, because the generic namespace
scan only recognises node ids, not foreign slots.

**Three things this test taught, so the next gateway test does not relearn them:**
- **TLS formation needs fast pings.** Peer registration happens on Ping receipt; under TLS with default
  intervals the meshes did not form inside an 8 s poll. `reconnect_backoff_secs = 1` and
  `health_check_interval_secs = 1`, as the WS1 TLS test sets them.
- **A gateway dispatches only to a provider whose `sys/caller-context` marker it has seen**
  (item 7), and the marker reaches it by gossip like the capability does. Poll for both before the first call;
  the first draft polled only for the capability and got `-32021` (since #802, `skill not found`: the door passes
  over an unpromised provider — `gateway_sends_to` is the predicate to poll).
- **An export needs a skill behind it.** A grant added mid-partition is only callable if the provider
  advertises that skill; the gateway answers `-32001 skill not found` otherwise. Not a federation refusal —
  the test now advertises both exports and the pre-call poll checks both.

**What it does not prove:** process isolation and a real network severance (the Docker suite's claim: here the
severed link is a shut-down gateway, and the meshes share an address space); the catalogue's integrity in *this*
test (its edge is unkeyed and its client does not require a signature — the signed path is covered in the two
tests above); anything under the `sim` kernel (the choreography is wall-clock, with structural polls); the rogue-CA plant is a
timing-bounded negative (1.5 s), with gw2's join as its positive control.

## The two-mesh Docker suite (item 2 PR 10b, 2026-09-18)

```bash
make test-federation          # ~4 min after the image build; CI job `federation`
make test-federation-clean    # tear down, including the plant
make federation-keys          # derive the suite's public keys from its fixed seeds
```

The same choreography as the in-process test above, with the two caveats that test could not
remove: **process isolation** (one container per node) and a **real network severance**
(`docker network disconnect`). This is the only place item 2's release gate is claimed without a
caveat. Files: `examples/federation_node.rs` (one binary, four roles — `member`, `gateway`,
`probe`, `keys`), `docker/docker-compose.federation.yml`, `docker/Dockerfile.federation`,
`tests/integration/run_federation.sh`.

**Four networks, and why the fourth is not optional.** `alpha-net` and `beta-net` carry each mesh;
`edge` carries the federation path (alpha's two gateways, beta's probe); `control` carries the
runner's commands to the probe. The runner severs the link by disconnecting the probe from `edge` —
if it drove the probe over `edge` it would cut its own control channel in the same instant, and the
test would hang instead of observing. The runner is deliberately **not** on `edge`.

**Everything is asserted from a table, never a log line.** Each node serves `/fed-admin/tables`
(membership, the `cap/ grp/ sys/ consensus/` entries with keys *and* values, and
`connected_peers`), plus propose / committed / kv / policy / revoke. Those routes mount through
`with_http_routes` **outside** `/gateway/`, so they are unauthenticated by the library's documented
rule for merged routers — they are test-only, on a private network, and nothing in `src/` depends
on them.

**What it found, which is why it exists.** With the edge network disconnected the client **hung**
instead of returning. A *refusing* partner sends a TCP reset and fails fast; a **blackholed** one —
interface gone, default route still present — sends nothing, and an unbounded connect waits
forever. Since PR 5 promises `DeliveryUnknown` for a silent gateway, a client that never returns
cannot deliver that verdict: a contract defect, not a test artefact. Fixed with a bounded HTTP
client (`FederationClient::with_timeouts`, defaults 5 s connect / 30 s request) and pinned
in-process by `a_blackholed_gateway_is_unknown_within_a_bound_rather_than_hanging`, which points a
client at `192.0.2.1` (RFC 5737 TEST-NET-1) and asserts the **bound**, not the error — on a host
that answers `ENETUNREACH` the call fails fast and the bound still holds. **The in-process test
could not have found this:** its "severance" is a shut-down gateway, and a refusal fails fast.

**Four things the first drafts got wrong, recorded so the next Docker suite does not repeat them:**
- *The harness cannot share the path it severs* (the four-network point above).
- *A bind mount of the repo is empty* on any host whose checkout is outside Docker Desktop's
  file-sharing list — the runner exited 127 on a script that was plainly there. The script is baked
  into the runner image instead, and its Dockerfile sits in `tests/integration/` because the
  repo-root `.dockerignore` excludes that directory from the root context on purpose.
- *The runner image has `docker-cli`, not the compose plugin*, and no compose file is mounted into
  it. The admission plant therefore starts with `docker run`, which is why the image and the CA
  volumes carry pinned names (`mycelium-federation-node:test`, `mycelium-fed-{alpha,beta}-ca`).
- *Two shell bugs cost a full run each.* `${2:-{}}` closes the expansion at the first `}` and
  appends a stray one, silently corrupting every request carrying a body — which is why `connect`
  passed while `call` did not. And `sh -c "post …"` spawns a shell where the helper function does
  not exist: 26 checks failed for that reason alone while the code under test was fine. Every check
  now calls a function **in the runner's own shell**, and `check` prints the last probe body on
  failure.

**Non-vacuity.** The plant asserts the rogue container is *up* before asserting it has no peers, so
"beta's CA cannot join alpha" is about admission rather than about a container that failed to
start; the capability polls before the first call make "the call crossed" a statement about
federation rather than about a race with gossip.

**What it does not prove:** TLS on the federation edge (intra-mesh traffic is TLS under each
domain's CA, as the enforced profile requires; the gateways' HTTP is plain inside the compose
network); a hostile network between domains; more than two domains; anything under the `sim` kernel.

## A per-partner claim is unfalsifiable with one partner (2026-09-23)

Item 2's record states a dozen guarantees about **a partner**: this partner sees only its grants, this
partner's credential authorises this export, revoking this partner stops only this partner. Every one of
them was tested, and every test configured **one** partner.

With one partner in the bundle, "the key for the claimed origin" and "the only key there is" are the same
key, so a whole family of defects is invisible. The decisive plant: make `TrustBundle::acceptable_keys`
return **every** non-revoked key in the bundle instead of the claimed domain's.

| | Result under the plant |
|---|---|
| 24 pre-existing federation tests | **all green** |
| the impersonation gate (two trusted partners) | fails: beta's key authenticates a credential naming gamma |
| the three-domain end-to-end gate | fails: the forged call returns **200**, so it *ran* |

That defect is a complete authentication bypass between partners, and the existing suite would have shipped
it. The same shape caught a union catalogue (beta learns gamma's export exists) and an over-broad revoke.

**The rule: a claim quantified over X needs two Xs to be a test.** One partner, one domain, one tenant, one
gateway: a suite built at cardinality one cannot distinguish *per-X* behaviour from *global* behaviour, and
the failure it misses is usually the one where X's authority leaks to Y. It is cheap to fix and easy to
forget, because a cardinality-one suite is green and looks complete.

The companion claim needs three: **a common neighbour must not be a bridge.** Two domains that never spoke,
both federated with a third, must not appear in each other's membership, native namespaces or connection
tables. `lib_tests.rs` → `three_domains_one_edge_and_the_middle_domain_is_not_a_bridge`.

## Loom: permutation model-checking of the atomic patterns

Deterministic unit tests and stress loops surface a lock-free bug only by luck — the buggy
interleaving is a narrow window. The `loom-spike` crate model-checks the project's recurring
"act on a stale read" bug family (the one the calibration ledger keeps re-recording) by
exhaustively exploring **every** thread interleaving and weak-memory execution, turning a
probabilistic race into a deterministic, reproducible failure with a printed schedule.

**Why a sibling crate.** `--cfg loom` is global to a build, and tokio gates its `net`/`fs`
modules behind `#![cfg(not(loom))]`, so any tokio-linked crate (`mycelium-core`, `mycelium`)
fails to compile under it. `loom-spike` is deliberately tokio-/papaya-/mycelium-free so loom
can actually run; the models re-implement the pattern with loom's instrumented atomics
(production code is intentionally NOT retrofitted — it isn't loom-instrumentable). Without
`--cfg loom` the crate compiles to an empty crate with zero dependencies, so it is invisible
to a normal `cargo build`/`test`.

**Patterns modelled** (`loom-spike/tests/`, each `#![cfg(loom)]`, each citing the real code):
- `once_guard.rs` — the exactly-once `AtomicBool` init guard (`FilterOpacityRegistry::spawned`
  `swap`/CAS; `capability_handle.rs:265`).
- `unique_id.rs` — the monotonic `fetch_add` unique-ID allocator (`next_pred_watcher_id`;
  `mycelium-core/src/ops.rs:237`, `kv_handle.rs:183`).
- `publish.rs` — publish-then-observe release/acquire (`soft_state_advertised.store(true,
  Release)` at `kv_persist.rs:57` paired with the `Acquire` load in `is_ready()`,
  `introspect.rs:125`). loom's weak-memory model **does** surface the all-`Relaxed` variant:
  the reader sees the flag set while reading stale data.

**Run it:**

```bash
RUSTFLAGS="--cfg loom" cargo test -p loom-spike --release   # CI's `loom:` job (LOOM_MAX_PREEMPTIONS: 3)
```

This runs only the CORRECT tests, which pass — so the `loom:` CI job is green. Each model also
ships a `#[ignore]`d **broken twin** (a `load`-then-`store` allocator, an all-`Relaxed`
publish) kept as **executable proof loom catches the race**: run one with `-- --ignored` and it
FAILS with the offending schedule. `#[ignore]` keeps the default run green while the bug-catch
stays one command away.

## Stateright: the acceptor's design at a bound

Loom checks thread interleavings of an atomic idiom; it says nothing about a protocol. The consensus
acceptor — slot reuse, the lease's wall-clock end, the electorate migration — is checked by a second model,
`mycelium-model`, which calls the engine's own decision functions and explores every interleaving of a small,
finite configuration. It has its own page: **[acceptor-model.md](acceptor-model.md)** — what is shared with the
code, what is written again, the bound, and what to do when a pinned state count moves.

## A pull request's older CI run is cancelled by its newer one (2026-12-15)

`ci.yml` and `cluster-suites.yml` carry a workflow-level `concurrency` group keyed by the pull request's number,
with `cancel-in-progress` on pull requests only: a new commit cancels that PR's run of the superseded commit. Every
other event — a push to `main`, the schedule, a dispatch — gets a group of its own (`github.run_id`), so none is
cancelled or held pending behind another (the `scale-nightly.yml` lesson, scale-tests page, 2026-09-16). **Why:** on
2026-12-15, 5 of the 12 queued or running CI runs were for commits already replaced by review fixes, each holding
about 31 jobs, while only about 5 jobs ran at once; the PRs whose heads mattered waited hours, and macOS jobs expired
unassigned. The coverage jobs (`test-coverage`, `case-coverage`) run `if: ${{ !cancelled() }}`, not `always()`: still after a
failed or skipped need, but not in a cancelled run, where `always()` started them on the old commit to fail and to
take a runner slot. So a superseded run ends cancelled, not red, and the merge gate reads only the head's checks.

## How CI's jobs are cut, and what a change of pages runs (2027-01-01)

**Tests run in five jobs beside each other:** `test-default`, `test-full`, `test-strict` (library suites by feature set), `test-single` (the library
lines of one feature) and `test-rest` (core, binaries, integration, examples). Each is about as long as the longest suite. A new step goes to the
job whose features it shares, or to the shortest. `test` answers for all five under the old name (`scripts/ci-gate.py`): GitHub counts a skipped
job as passed, so it runs whatever became of them and fails unless each succeeded. `clippy` compiles; `checks` holds the scripts that
compile nothing. The two long self-tests (`test-check-test-inventory.py`, `test-check-feature-pages.py`) run their cases on every core.

**A pull request of pages alone runs `documentation`, `checks` and `changes`, and no compile or test job.** `scripts/ci-changes.py` says what a page is:
Markdown under `docs/` or in the root, or `mkdocs.yml`, added or changed in place, that no code names as a path. It reads the tree for such names each time
(`--readers` lists them), so a page that is compiled in, or read by a test, runs everything. So does `docs/reference/`, a page deleted or renamed, any other
file, and a diff that cannot be read. A push to main and the weekly run always run everything. `test-coverage` is left out with the tests, and only
then: with no answer from `changes` it runs and fails.

**Build caches are written on main only**, and a pull request reads main's. Jobs that build the same dependencies share one (`shared-key`: `test`, `node`,
`companions`), which the job with the most of them writes: a cache for each job came to about 14 GB, and GitHub keeps 10 for a repository.

**What it does not see:** a path that code builds from pieces (`"guide/" + name`). A directory whose files are read that way belongs in
`READ_DIRS`. Main's run is the net behind it.

## The CI flake tier (structural, Run-38 floor fix)

Socket-binding / multi-node suites run in CI through `scripts/ci-retest.sh`, not bare
`cargo test`: on failure the wrapper re-runs **only the failed tests, individually, once**. A
test that fails twice is a real failure and reds the build; a test that passes on isolated
retry keeps the build green **but emits a loud per-test flake annotation + step-summary line**.
**Except on the security gate:** the `compliance,a2a` lib suite (the audit chain and both gateway
enforcement points) runs with `CI_RETEST_STRICT=1`, under which a pass-on-retry is a **failure** —
the rerun still happens, because it is diagnostic, and is still annotated, but the job reds. An
external review (2026-09-26) put it plainly: an intermittent *correctness* failure passes on the
second try just as a port race does, and for a gate that carries a security claim "eventually
green" is not deterministic correctness. The other suites keep the flake tier as designed.
The policy that makes this safe against the Run-37 masking failure mode: **a flake annotation
is a bug report** — recurring annotations get a root-cause dig (the wiki port race and the
opacity shed bug were both found that way), and "fixing" a flake by widening a timeout is
forbidden. Deterministic unit gates stay on bare `cargo test`. This is the class-level
prevention Run 37 asked for: a wall-clock flake can no longer red main *or* hide silently.

**A counter on the far node, read once after the near node's answer, is an unordered read** (#929). An answer
reaching the caller orders nothing that the answering node does after sending it. In the cancel-forward tests, a
joined exact repeat is counted by a task the lead's answer wakes (`ExactRepeats::take_repeat`,
`src/agent/exact_repeats.rs`), and `rpc::respond` emits that answer as it wakes it. A re-send still queued when the
lead answered is counted when the receive loop takes it. So the gateway's receipt can arrive before the provider's
count, and a test that reads the count once reads 0 under load. Poll the count with `until`, a structural condition
with a bound. Do not sleep, and do not read it once. A repeat is counted before its *own* reply is sent, on both paths
(from a stored reply, and once a joined repeat's wait ends: `note_answered`, then `rpc_respond_ctx`), so a test that
awaits the repeat's own reply reads an ordered count. What leaves this test's read unordered is that it awaits the
*lead's* reply, not the repeat's.

Companion integration tests now reach the same allocator: `alloc_port` is exposed under the
core's `test-util` cargo feature (Run-39 floor fix), and every companion with a real-agent
`tests/` suite pulls `mycelium = { path = "..", features = ["test-util"] }` as a **dev-dependency**
and calls `mycelium::test_util::alloc_port()` in place of its old `free_port()`. That was meant as the
class-level prevention, but nothing enforced it and the idiom came back in later files (#897); the
gate that now enforces it is `scripts/check-port-release.py` (§Ports).

The bind retry stays as defense-in-depth for the residual case — an agent under test binds a port
`alloc_port` returned but a foreign process grabbed it first: **retry the bind, never bare-`unwrap`
it**. The old bind-`:0`-read-drop idiom (`free_port()`) opened a TOCTOU window against parallel
test binaries (`AddrInUse` flaked `mycelium-wiki/tests/failover.rs` in CI, 2026-07-07). Retry at
the granularity the topology
forces: per-agent with fresh ports when nodes join one at a time (the wasm-host tests'
16-attempt loop), **per-pair** when mutual bootstrap fixes both ports before either agent
starts (`start_pair()` in the wiki tests — shut the half-started survivor down before
re-attempting, and shut a discarded `Wiki` down explicitly, the Run-32 task-leak lesson).


**`--no-fail-fast` on the first pass (2026-10-07).** Without it cargo stopped at the first failing test binary,
and the retry re-ran only the failed test — so one flake left every later binary in that step unexecuted while
the step went green. The test-coverage job (verification policy rule 3) found it on its first real run:
`mycelium-reason`'s `tests/ollama.rs` had not executed. `scripts/ci-retest.sh` passes `--no-fail-fast` now — and,
because a binary that **crashes** (a signal, or an exit other than libtest's 101) prints no failure list, it
fails the step on any such exit rather than retrying around it; a failed test's name is the whole line (a
doctest's has spaces, and `$1` retried `src/lib.rs`, which ran nothing and passed as a flake); and a retry
passes only if it ran a test. `scripts/test-ci-retest.sh` holds each case.

**A length a test needs is built from a clock, not from work** (2026-11-17). A test that needs an operation to last
at least so long — so that something else can be seen happening during it — must make it last that long by
construction. The row D heartbeat test gave its guest 3 000 000 000 units of fuel and asserted the call took 300 ms;
a runner did it in 298.69 ms. Fuel, iterations and payload sizes are counts, and how long a count takes belongs to
the machine. The guest now runs until a wall-clock call deadline stops it, and the minimum-length assertion, which is
what gives the heartbeat assertion its meaning, stayed.

**A script that restarts a process onto the same log empties the log before the launch** (2026-11-17). In
`cmd > log &` the truncation is the background shell's, done whenever it is scheduled; a poll of `log` that follows
can read the previous run's readiness line. `templates/two-domains/fleet.sh start` did, and with two reads of the
file in its loop the second could find it emptied, ending the script under `set -e` with exit 1 and no output. The
shape that is safe: `: > log` in the foreground, the process appending (`>> log`), and one read per poll whose result
is what is printed.

**To find who depends on something being fast, make it slow and run everything** (2026-11-17). The history index is
read from the evidence journal on its own thread; a 3 s sleep planted in `HistoryIndex::load` and run over the whole
lib suite named, beside the test that had flaked, one more that called a limited rule before the read had finished.
Reading the tests would have taken longer and missed it. **Run the plant more than once:** a second test failed under
it only some of the time (a 25 ms poll for a state that lasts until the owner's next tick), passed in the author's one
run and was found by the reviewer's. One run enumerates what the plant breaks every time, and no more. Restore a
plant by copying the snapshot back and touching the file.

**A test that holds a stream open sends on a client that keeps no connection** (2026-11-20). `an_ordinary_kind_passes_every_door`
opened the gateway's event streams and sent on the same pooled `reqwest` client; once in a while a send was never
written, and the test waited out its 20 s bound naming a door that had done nothing wrong. The gateway never saw the
request (a counter in its auth layer read one fewer than the test sent); the client's pool trace showed a connection
put back before its request was answered, so a later request was handed a connection carrying a stream. A client with
`pool_max_idle_per_host(0)` failed 0 in 200 runs under load where the pooled one failed 17. When a door "gives no
response", count what reached the server before suspecting the server. The other test files that stream and send on
one client are listed in `docs/plans/post-360-hardening.md` §3.6; none has flaked.

**Wait for the side that answers** (2026-11-20). The `governed-call` scaffold waited for `b.connected_peers()` — B's
own writer, which exists before A has heard of B — and then called A. A, with no bootstrap peers, sends a reply only to
a peer in its table, and a reply dropped for want of one is not sent again, so the call timed out. The readiness poll
must hold the caller's view *and* the callee's (here, both `peers()` tables), as the [structural-polling](#structural-polling-not-fixed-sleeps)
section's "poll it in both directions" says for keys.

**A flake can be the product's failure detector, starved** (2026-12-07, #868). The mints test's 12.8 s stop was SWIM
declaring a healthy peer `Dead` on a runtime its own flood had saturated, which evicts the control lane the cancel rides.
The test-only half is done: the provider runs on a runtime of its own, and the test caps how long it queues its burst.
**This does not close #868:** a gateway starved by its own flood can still declare a healthy provider `Dead`; the open
product fix is a failure detector aware of its own node's health (Lifeguard's local health multiplier) or a runtime of
its own for the control plane. See [the section below](#two-in-process-nodes-on-one-runtime-share-its-starvation-868-2026-12-07).

## A client deadline below the server's budget is a defect, not a flake

"Never fix a flake by widening a timeout" (above) has a sharp exception that is easy to
misapply it to, and the 2026-09-15 scenario-13 failures are the worked example. Ask which of
two things the deadline is:

- **A tolerance for slowness.** The operation would have answered correctly, just later than
  the test was willing to wait. Widening it hides a real latency regression. Forbidden.
- **The window in which the answer is allowed to arrive at all.** Set below the server's own
  budget, the assertion is *unobservable by construction*: the client can only ever report that
  it gave up first, never the verdict it was written to check. Raising it does not weaken the
  test — it is what makes the test a test.

Scenario 13 was the second kind. A tuple put cost up to 16 s server-side (it waited
3 × `cap_refresh` for a primary, then one `rpc_call` at 10 s; a take's RPC deadline is `timeout_secs + 5`),
and the scenario allowed the client 5 s for a put and exactly 10 for a take. It passed for weeks
because the first attempt usually succeeds; it failed twice in three runs once scenarios 03/04/05
started leaving an outbound writer in reconnect backoff, where a dropped request frame makes the
caller wait out the full RPC deadline. **Before adjusting any deadline, write down the callee's
budget and compare.** If the client's is smaller, that is the bug.

Two diagnostic rules fell out of the same dig, both cheap and both worth copying:

- **Never pipe `curl -sf` into a parser in an assertion.** It reports a lost request as
  `jq exited 28` — no iteration, no status code, no body. Capture `%{http_code}` and the body and
  say which iteration failed and what the server actually answered. The take loop learned this in
  #150; the put loop beside it did not, and stayed blind for a year.
- **Truncate the `-o` file before every request.** curl leaves it untouched when no response
  arrives, so the failure report prints the *previous* iteration's body. The failing run reported
  `take #9 ... body='{"id":8,…}'`, which reads as a wrong-id bug and is actually a timeout — a
  diagnostic that invents a second, fictional defect is worse than none.

The deeper rhyme with the contracts axis: each of these is a **record claiming more than the
underlying event established** — curl's impatience reported as the server's answer, one
iteration's body reported as another's. Same defect class as the receipts work, in the test
harness rather than the product ([contracts-receipts](../../../design/contracts-receipts.md)).

## A soak over two in-process nodes: what it has to arrange (I4's soak, 2026-11-20)

`src/agent/call_soak_tests.rs` runs 10³ cancellable calls in CI and 10⁵ by hand (`#[ignore]`, dated on
[what-is-proven](../../../operations/what-is-proven.md#call-soak)). What it had to learn, each cheap to copy and
each a way to write a soak that passes while showing nothing:

- **A registered MCP tool runs one call at a time** (`run_mcp_tool_task`, `src/agent/mcp.rs`: the handler is awaited
  in the tool's own loop). Fifty concurrent `tools/call`s to one tool are one running call and forty-nine waiting in
  its queue, so "cancelled while running" needs a tool per call in flight — and every tool's task reads every
  `mcp.invoke` signal, so a few dozen tools is the practical ceiling. An `rpc_rx` receiver that spawns a task per
  request (a skill, as `/a2a` reaches it) is the door with real concurrency.
- **Read `running_count` only once every call of the batch has been seen running** (its handler has started) and
  before anything ends one. It counts registrations, not calls: a call under a grant and a `call:` mandate is two.
- **Time a bound from the event it is stated from.** Bound 1 runs from the gateway's revocation to the provider's
  stop. The first version timed from the client's cancel to the client's answer and failed at 2.03 s against
  *F* = 2 s while the provider had stopped within tens of milliseconds: the answer waits on each node's evidence
  journal and the gateway's WAL, one fsync at a time. The soak reads the revoking checkpoint's `issued_at_ms` and the
  provider's stop record for the bound, and reports the caller's wait beside it, by phase.
- **A failure at the same call count on every run is not necessarily a count.** The durable soak failed at call 2 600
  three times running, in different phases of the batch. It was a clock: the gateway's collector runs each minute,
  and at the soak's rate the second pass fell there. Varying the batch size (50, 100, 200) and turning one thing off
  at a time (the gateway's persistence) found it in three short runs; a state dump at the failure (`diagnose`) and
  the slowest batch per phase, printed with every progress line, are what made the runs comparable.
- **A measured size that depends on a signature's bytes is not a constant.** A `Vec<u8>` signature is a JSON array of
  decimals, 129 to 257 bytes for 64; the envelope test searched for the largest token that fits over frames whose
  size moved by tens of bytes, and failed four runs in ten. Compute the most and the least and assert against those.
- **An assertion about a defect should fail for the defect's reason.** The pinned test first asserted a wall-clock
  2 s; a fast disk passes that unfixed. It asserts the cancel's latency against the same write with the WAL quiet.
- **A test that calls a periodic pass itself shares it with the node's own.** The soak called `collect` and asserted
  the collector's counter exactly; the node's minute pass can overlap and count a key twice. Assert the state (the
  KV), and the counter as a floor.
- **Do not let a known defect decide a CI test by the runner's speed.** With the gateway's `[persistence]` under
  `sync_mode = "flush"`, a run still minting at the collector's pass stalls ([the finding](../../../operations/what-is-proven.md#call-cancel-behind-collector));
  a 10³ run reaches that pass or not by how fast the machine is. The CI soak therefore runs without it, says so, and
  the durable case is one focused test that fails today, ignored and listed with its reason.
- **A receipt of `DeliveryUnknown` is counted, not failed on.** It is "no answer to the forward in 5 s", never a
  negative; the soak requires the call to have stopped inside bound 1 whatever the receipt said, and prints the
  call's timeline when it sees one.

The nodes' own log can be read beside a failed run: `I4_SOAK_TRACE=mycelium=warn,mycelium_core=warn` (the `cli`
feature's `tracing-subscriber`); `I4_SOAK_N`, `I4_SOAK_BATCH`, `I4_SOAK_TTL` and `I4_SOAK_PERSIST=1` reshape the
ignored run.

## A `Strict` evidence journal makes a test's verdict depend on the disk (#920, 2026-12-06)

An evidence journal acknowledges an append only after `sync_data` (`src/agent/journal.rs`). An append not acknowledged
within `ACK_TIMEOUT` (5 s) is `DeliveryUnknown`. Under `EvidenceProfile::Strict`, `ae_record`
(`src/agent/http/authz.rs`) then refuses the decision as `evidence_not_recorded`. This applies on every rung, the
shadow rung included, as `docs/features/exposure-policy.md` states.

**Which runtimes.** The writer syncs on the blocking pool (#1160), so the caller's timeout fires under either runtime, and a
disk that stalls for 5 s refuses the decision. **In a test build on a current-thread runtime the bound is a minute instead**
(`mycelium_core::local_wait::bound_outside_one_thread_tests`, for the journals and for the KV log's default
`wal_ack_timeout_ms`): that is what makes such a test independent of the disk. It used to follow from the writer blocking
the one thread the timeout needed. A test **about** the bound runs on two workers, or sets its own. That is why `tests/causal_closure.rs` (a
`#[tokio::test]`) and `the_shadow_profile_counts_and_holds_nothing` in `src/agent/exposure_tests.rs` are not exposed.

**An example has no test build's minute.** `cargo run --example composed_commit` was refused in CI 5.02 s after its first call
(2026-12-26, #1160). The process then took 4.6 s more to exit after its panic: the runtime was joining a thread still in a
blocking call, and on that path the journal's write and sync are the only one. So the disk is the likely holder; a starved
timer or writer would have let it exit at once. Every example and template that opens a `Strict` journal now names a longer
`evidence_ack_timeout_ms`, and `every_strict_journal_an_example_opens_names_a_bound_a_slow_disk_does_not_reach`
(`src/init.rs`) finds a new one that does not. The slow-append line says `held by the disk` or `held by the process`.

**The failure.** A CI job hit a general I/O stall: `declaration_schema` took 1.50 s (0.02 s when passing),
`causal_closure` 6.11 s (2.03 s in a passing main run), and `exposure_doors` 23.5 s (about 7.2 s). In that job, both
shadow tests in `tests/exposure_doors.rs` (multi-thread, two workers) were refused. A planted 6 s writer stall
reproduces this, and also fails the enforcing `every_door_holds…`.

**What `tests/exposure_doors.rs` does now.** It opens its journal `Lenient`, so a door's decision does not depend on
the disk. It reads records through `Node::records`, which first appends its own record and waits for the ack. The
barrier rests on an ordering argument, not on a demonstration: the journal has a single writer that writes in order,
so once the barrier is acknowledged, every record ahead of it is on disk. The planted stall does not exercise it,
because the harness passes with the barrier removed and the plant in. The `Strict` refusal itself is tested with
`EvidenceJournal::stalled`, which drops every acknowledgement at once and waits on no disk
(`a_shadow_door_refuses_what_a_strict_journal_cannot_record`, `src/agent/exposure_tests.rs`). A test that asserts
only an *empty* journal does not depend on the disk and may stay `Strict`.

**The rule, and its four answers** (#926: the first three 2026-12-13, the fourth 2026-12-22 for the
`fleet_history` history-limited tests). A test that opens a real-disk journal and asserts that permitted work proceeds
takes one of four shapes. (1) Its subject is not evidence durability: open
the journal `Lenient` and read records behind a barrier — `EvidenceJournal::settled_for_test` in `src/`, the
`settled_records` helper in `mycelium-reason/tests/gateway.rs`, `Node::records` in `tests/exposure_doors.rs` — which
appends a `barrier` record and waits for its ack, so every record queued before it is on disk; readers skip the barrier
as a record that is not evidence. (2) The journal must stay `Strict` (a guide's snippet, a declared authority, which
`declared_authority::attach` always opens `Strict`): run on one thread. (3) A history-limited verdict: the history is
the journal's acknowledged records, and `Lenient` turns a lost ack into a history lost through that instant
(`HistoryIndex::note_lost`), so the call decides `Indeterminate` — neither profile takes the disk out. (4) Such a
verdict whose subject is not durability takes the journal off disk: `EvidenceJournal::in_memory_for_test`
(`src/agent/evidence_journal.rs`, over `Journal::in_memory` in `src/agent/journal.rs`) acknowledges each append at once,
in order, keeps the profile — `Strict` still refuses whatever answer is not an `Ok` — and reads its records back with
`records_for_test`. The `fleet_history_tests` nodes (`node_with`, the door test's `start`, `k2-bounds`) use it, and the
two tests that read `node_with`'s records (`an_abandoned_check_…`, `an_abort_after_the_record_…`) read them there. Its
`OnDisk` acknowledgement is a stand-in: never use it where durability, on-disk order or a lost acknowledgement is the
subject — those stay on real files in `journal.rs`'s tests and with `EvidenceJournal::stalled`. What is left on disk in
that file is not this race: the KV WAL of the `persist`/`SyncMode::Flush` tests (a different invariant), `stalled`, the
`Lenient` wrapper test that asserts a refusal, and a scratch journal never appended to. Under a 6 s stall planted
before each real journal's first append, 31 of the module's 54 tests failed before and all passed after, in six runs;
the two record readers still fail on their own subjects (the abort test with the permit disarmed after the record
instead of before it, the abandoned-check test with `DeferredChecks::abandon` detaching its checks instead of aborting
them). The sooner answer exposed one ordering race in a test:
`a_forged_time_in_a_live_members_entry_…` forged before the owner's entry had reached the forger, so the forgery
could lose LWW to it at both nodes — both ended holding the owner's entry, never the forgery (1 of 4 module runs; the
inferred mechanism: a forger that has not yet observed the owner's stamp can stamp its write no later than it); it now waits for the owner's entry at the forger, a state only the forgery replaces. Current-thread tests (`a2a.rs`'s, the C7 matrix and the profile tests in
`lib_tests.rs`) were never exposed, and passed under the plant below unchanged: **they rely on the one-thread bound above**,
and answer (2) with them. A scratch journal no test appends to
(`a_claim_waiting_on_a_quorum_…`) is empty and may stay `Strict`.

**The plant** (temporary, never committed): in `journal.rs`'s writer, `std::thread::sleep` for 6 s before a stream's
n-th append or before its rewrite, chosen by environment variables, so one build serves every run. Under a stall
before each evidence journal's first append: `call_admission_tests` and `llm_door_tests` failed 33 of 44 before and
pass 44 of 44 after; `mycelium-reason`'s gateway suite failed 8 of 32 and passes; `mycelium-wasm-host`'s two
enforcement tests failed both and pass. The issuer-down test failed under a 3 s stall (*outside the mandate's window*)
and passes: it now runs with no evidence journal — **a 2 s window cannot have a 5 s ack wait on its path, whichever
profile** — and measures its stop from the checkpoint's `issued_at_ms` to the stop record's `requested_ms`.

**The first one seen to flake: the I4 soak** (2026-12-13, CI run 49096523411, job 151024695752, on #980, whose change
could not reach it). `a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` answered calls
`evidence_not_recorded` when the job's disk stalled. `soak_node` in `src/agent/call_soak_tests.rs` now opens its journal
`Lenient`: its tests are of cancellation, none reads the journal, and every record is still appended and fsynced. A
6 s stall planted before the evidence journal's fifth append fails the soak at its first batch (*"4 of 20 handlers
started … evidence_not_recorded"*); with `Lenient` it passes under the same plant. `node` in
`src/agent/call_mint_tests.rs` had the same exposure (21 multi-thread tests, none reading the journal) and is `Lenient`
too: a stall before its journal's first append failed 8 of them under `Strict` and 1 under `Lenient`.
`with_the_issuer_down_a_running_call_ends_at_its_mandates_window` stayed exposed: `Lenient` still waits out the 5 s
ack before the call proceeds, which is past that test's 2 s window. **`Lenient` removes the refusal, not the wait.**
The rest of #926 (that test, `call_admission_tests`, `llm_door_tests`, `fleet_history_tests`, `lib_tests`, `a2a.rs`,
`mycelium-reason`, `mycelium-wasm-host`) is answered in the paragraph above.

**Not only the evidence journal: every `journal::Journal` caller reads a lost ack as a failure.** The same 5 s
`ACK_TIMEOUT` holds for the identity ledger's kept-anchor journal, so a stalled disk makes an anchor append or a
compaction count as failed (`anchor_append_failed`, `compaction.failed`), and `change_roots` answers `Ok` with a kept
anchor not journaled. `a_change_of_roots_compacts_the_anchor_journal_before_it_answers` (`src/agent/succession_tests.rs`)
failed that way in the same job. **Fixed by a current-thread runtime**, which is open to it: the fold is synchronous
on the caller (`refresh_answers` runs it through `fold.run_for`), so it needs no second worker. On one thread a test
build's bound is a minute. It passes under a
planted 6 s stall in the writer's rewrite (5 of 5), which failed it on two workers, and still fails with the
compaction skipped in `change_roots`. Four siblings in the file that wait on the anchor journal and whose subject is not
concurrency moved to one thread too. Under a planted 6 s stall before the identity journal's first append, three of
them failed on two workers (the fourth, `a_kept_anchor_survives_…`, passed there too), and all four pass on one. `an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget` stays on two workers: its
subject includes the identity watcher's fold running beside the test's (the 2026-11-21 livelock) and the budget's
spawned compaction. A stalled disk failed it two ways, both fixed 2026-12-13: **a product defect** — appends held in
flight while the peer rotated past them counted against its budget, the compaction sees only journaled records, and the
budget refused eight anchors of a peer keeping sixteen (`journal_anchor` now refuses only on a fresh count of the kept
certificates journaled or in flight; `an_anchor_dropped_while_its_append_is_in_flight_refuses_nothing`,
`an_append_settling_between_the_budget_reads_refuses_nothing`; the bound, the budget plus one per concurrent fold
journaled and in flight per peer, is pinned by `a_peer_rotating_past_a_held_append_never_holds_more_than_the_budget`) —
and a test that read `compaction.removed`, which counts only a rewrite whose answer came back in 5 s (it now counts the
dropped anchors in the file, allowing one per append whose answer was lost, which the node by design does not count as
journaled). It passes under a 6 s stall before the identity journal's first, twentieth or thirty-third append and
before its rewrite. Every one of these durability assertions prints the ledger's
journal counters, so a failure names a lost ack apart from a defect. Whether `change_roots` should answer `Ok` while a
kept anchor is not durable is open, for I2's PR 2b.

**A test that collects "now" collects what a slow phase aged.** `a_cancel_is_on_disk_inside_bound_1_while_the_collector_deletes_a_backlog`
waited until its 500-call backlog (TTL 1 s) was past its floor, minted five quiet calls, then collected at `n.now()`.
A quiet phase slowed past 2.2 s by the same stall put the quiet calls past their floors too (*left 1002, right 1000*).
It now collects at the instant captured when the wait ends, before the quiet calls are minted. A planted 2.5 s sleep
after the quiet revokes failed it (1010 against 1000) and passes it now.

### A held write needs no disk under it (PR #1000's CI, 2026-12-15)

**The flake.** `a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept`
(`src/agent/call_cancel_tests.rs`) panicked *"the cancel is answered: Elapsed(())"* in the strict `compliance,a2a` lib
run of run 49552826569 (job 152571390633), on a branch that changed no Rust; first sighting in the last 200 failed CI
runs. The test holds the gateway's revoke write (`hold_revoke_writes`), releases it, and bounds the `tasks/cancel`
answer at 15 s. After the release the answer waits on one thing that can take long: the WAL's required-sync write
(`finish_revoke` → `kv_set_requiring_sync` → `append_sync`), whose `fdatasync` has no bound by design (`CallSink::decided`'s
doc). The forward's answer was already noted, so `forwarded_class` returned at once.

**Consistent with a disk stall, not a hang.** The four tests in flight then (this one, `a2a_a_repeated_cancel_against_a_predating_provider_…`,
`a_cancel_forward_from_another_node_…`, `a_cancel_forward_stops_a_running_call_without_the_kv`) reported within 150 ms
of each other after 18 s with no result from any test; the last two take 1–2 s alone, have no WAL, and could have
waited only on their `Lenient` evidence journals (up to 5 s an append) or on setup's file writes. The failure was
reported 0.6 ms before the next test's `ok`, which a timeout firing on its own clock does not explain. A
`#[tokio::test]` drops its runtime while it unwinds, and the drop waits for the runtime's blocking tasks — here the
WAL's `sync_data` (`tokio::fs`, a blocking task) — so under a disk stall the timeout fires mid-stall and the failure is
reported only once the disk comes back and releases every test at once. **A VM freeze would look the same** (the
overdue timer fires on resume, beside everything else); the fix is harmless there too. Locally the test passed 3 of 3
alone and the `agent::call_cancel` module 6 of 6 at eight threads; no product path after the release waits on
anything but that write.

**The rule.** A test that holds the revoke write to order a cancel's answer, and bounds the answer once released,
runs its gateway without `[persistence]` and without an evidence journal (`no_journal`; none of these reads it). The
gate is the stand-in for the write's wait, and the "answered once on disk" and "nothing in the KV before the sync"
assertions read the gate (`before_revoke_write` in `finish_revoke`), not the disk; without a WAL `finish_revoke`
writes through `kv_set_with_receipt`, past the same hooks (`before_revoke_write`, `REFUSE_REVOKE_WRITES`) to the same
KV. Ten tests had the shape, `the_forward_goes_out_while_the_durable_write_is_held_at_every_door` among them (#1006's
review), and dropped `persist: true`; a 16 s sleep planted in `finish_revoke` when a WAL is attached failed all ten
(each at its bounded wait after the release; the every-door test at *"answered once on disk: Elapsed"*) and passes
them now. A required-sync write's ordering (nothing applied before the sync) is pinned in core, by
`a_refused_required_sync_write_leaves_nothing_visible` and
`a_synced_write_keeps_its_slot_and_a_crash_restores_exactly_what_was_acknowledged` (`hold_after_sync_under`) in
`src/lib_tests.rs`; **no test pins it for the revoke write itself.** `a_gateway_crash_between_the_forward_and_the_sync_…`
aborts the cancel at the gate, before `write_durable` reaches the WAL, so it pins only that a crash before the write
leaves no record (it would pass with apply-then-persist too, #1006's second review). **Kept on the WAL:** the two `…_while_the_revoke_write_is_held` modes, whose
`mode` is the WAL's sync mode; their 30 s bound after the release passed under the same 16 s plant, so a stall past
about 30 s would still fail them.

**A held revoke write is not an empty KV** (PR #1050's CI, run 50539545674, 2026-12-19).
`a_call_cancelled_before_sent_answers_within_the_bound` asserted "not yet on record" — the term absent from the
gateway's KV — while its revoke write was held, and found it there. The writer was the re-assertion
(`call_issuer::reassert`, woken by `start_reassertion`'s prefix watch), not `finish_revoke`: the mint's own checkpoint
write queues a wake, and in this test the mint and `begin_revoke` are back to back, so a late drain finds the first
checkpoint in the KV under the revoking one held as issued and writes that over it with `write_owned_kv` — no fsync.
That is the design, not a leak: the re-assertion cannot tell its own stale wake from a member writing the identical
first checkpoint back (#775's H1, where writing at once is the point), and `begin_revoke` says the KV may hold the
revoking checkpoint before its sync (#794's review, K1); only `Issued::durable_seq` says what is on disk. **The rule:**
an assertion that a held revoke is not yet on disk reads `durable_seq`, not the KV, and drives the late drain itself:
`call_issuer::test_hooks::durable_around_a_late_reassertion` reads `(seq, durable_seq)`, calls `reassert`, and reads
it again — `(Some((2, 1)), Some((2, 1)))` for a held revoke — so both orders run every time. Nothing orders the
watcher's drain before the revoke in any test (a running call, or a 1.5 s dispatch, only makes it likely), so all seven
assertions of the old shape moved to it: the cancelled-before-sent test, five "nothing in the gateway's KV before the
sync" assertions in `call_cancel_tests.rs` (the two `…_while_the_revoke_write_is_held` modes, the every-door test,
`a_cancel_whose_record_is_held_past_the_bound_…`, `after_the_bound_the_released_revoke_…` and
`mcp_notifications_cancelled_…`) and `a_not_sent_dispatch_answers_within_the_bound`. #1053's review planted `reassert`
before the old MCP assertion and failed it; `a_cancel_whose_record_is_held_past_the_bound_…` failed the same way.

**After the release, the KV proves nothing about the write either.** The driven re-assertion leaves seq 2 in the KV,
gossiped, so a post-release "revoked on record" check passes with no released write at all (#1053's round 2: with
`finish_revoke` planted to return `NotDurable` at the gate, `a_not_sent_dispatch_…` still passed). Each post-release
check waits for `(2, 2)` first. The re-assertion and the released write carry the same bytes (one checkpoint,
deterministically signed), so "the released write reaches the provider" (#1028's M4) is read by HLC stamp: the
provider must hold the stamp the gateway's KV took from the released write, later than the re-assertion's. That pins
arrival, not route: with the write planted to apply locally and never be forwarded, the MCP test failed but the a2a
test passed, converged by the substrate. **Where the KV itself is the claim, the drain is ordered instead** (#1054):
`a_gateway_crash_between_the_forward_and_the_sync_…` reads the first checkpoint back from the WAL after the crash, and a
late re-assertion would have put seq 2 there by `append_try`. It waits, before the cancel, for
`call_issuer::test_hooks::reassertion_drained(ctx, 1)` — the watcher's queued and taken wake counters equal, at least
one — so the mint's wake is handled before `begin_revoke`. So do `a_cancel_the_disk_refuses_…` ("nothing applied to
the gateway's KV") and the lane test `a_cancel_that_overtakes_its_call_refuses_the_call` (the KV must not carry the
revocation for the lane to be the proof). With the drain planted to wait until a term was revoked, the old crash and
disk-refusal tests failed; with a 1.5 s planted delay, the old crash test failed and the new forms passed.

**A restart in the same process waits for the old context, not a sleep** (#1064's review). `shutdown` joins the
node's own tasks and closes its WAL and four journals, but not the evidence journal (the adopter attaches it and may
hold it), whose lock goes with the last `Arc<TaskCtx>`; detached loops (`call_cancel::serve`, `replica_sync::serve`)
hold that until their `rpc_rx` ends. A restart over the same directory then failed at `evidence.log is owned by another
handle` when such a loop was planted to hold the context 200 ms past shutdown. `call_mint_tests::released(weak)` polls
`Weak<TaskCtx>::strong_count() == 0`, bounded, which covers ports, WAL and every journal: the crash test and
`a_cancelled_call_presented_again_after_a_wal_only_restart_…` use it.

**The harness's directories** (#1006's review). `node` and `pair_with` named their directories by port alone
(`i4-mint-{port}`, `i4-mint-ca-{port}`) and removed them before use; ports are unique within a test process, not across
the test binaries one machine runs at once, so another process could delete a live node's directory. They are named
by process id too now (`call_mint_tests::test_dir`).

## Two in-process nodes on one runtime share its starvation (#868, 2026-12-07)

**The flake.** `under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`
(`src/agent/call_cancel_tests.rs`) failed on CI twice in one day: once the provider's stop came 12.8 s after the cancel
(*F* = 2 s), and once the client's `cancelled` answer never came. The lane's counters in the first named the shape: three
copies dropped with no failed connect, then a 3.76 s reconnect.

**The root cause is SWIM, not the lane.** The gateway's mint flood (10⁴ tasks) left each node's SWIM listener and
prober waiting seconds for a worker. A probe's 300 ms timeout then lapsed, and two nodes have no relay to ask
(`swim.rs`, `relay_candidates`, `probe_indirect`). So each node suspected the other dozens of times a run, and when
a suspicion outlived the 4 s timeout, `BecameDead` removed the peer and evicted **both** its data writer and its control
lane (`swim.rs`, `apply_effect`). The cancel's copies on both were dropped. They reached the provider only after SWIM
re-admitted it, a reconnect, and the forward's next re-send. Probed locally (debug, 6 copies of the test under 20 busy
loops): 80–146 suspicions a run, and a mid-run `Dead` of the provider declared by the gateway, which evicted 3 132 frames.
CI ran no SWIM probes; the attribution there is inferred from the counters.

**What the test does now.** In every test in `call_cancel_tests.rs` built on `pair`, the provider runs on a runtime of
its own (`pair_on_own_runtimes`, `src/agent/call_mint_tests.rs`), as it does on a host of its own in production: the
gateway's flood no longer queues the provider's tasks.

**The mints test's call-to-cancel time, made structural.** Queuing the burst (every mint begun) took 20–30 s on an
oversubscribed machine, long enough for the 30 s `slow` tool to end on its own or `/mcp` to time the client out before the
cancel's answer came back. Now the burst is spawned 256 mints at a time, with at most a window of spawned mints not
yet begun (two chunks in round 0, one more each round after), until every mint has begun or half the tool's run less *F*
has passed since the client's call, whichever comes first. The mints not spawned by then are **never spawned**. What
holds the revocation's durable write is the WAL's queue of the begun mints' records ahead of it; nothing spawned after
the cancel may compete with the cancel's own path for the runtime. Two earlier shapes taught that: spawning every mint
up front and merely stopping the wait left them ahead of the cancel in the runtime's queue (its task's first poll waited
11–20 s locally); spawning the rest after the cancel starved the cancel's path instead (#931's review, 12 runs a side
alternated: stops at a median of ~350 ms and a maximum of 1.998 s, the lane's TLS connect up to 1.98 s, against ~60 ms,
264 ms and 219 ms without them; a 2.097 s bound-1 miss with `connect 1944 ms, dropped 0`, so not SWIM). Round 0's
inconclusiveness without them came from the window, not from the dropped mints: a one-chunk window paces the mints to
the WAL's own rate, so no queue forms ahead of the revocation's write (round 0 conclusive in 3 of 12 runs under light
load); a two-chunk window keeps one ahead (12 of 12, the longest stop 424 ms, #931's third review). The round goes on
with at least *F*'s worth of mints begun (by its own calibration), and fails naming the starvation only below that floor;
a burst that did not hold the revocation's write to the stop is rejected as inconclusive, as before. A starvation failure
is otherwise made only after the fact: when the receipt is `NotRunning`, or `/mcp` timed the client out, with the cancel
asked within *F* of the 30 s, the message names the race and the call-to-cancel time (counted to the cancel actually asked,
the first poll's wait included). A `/mcp` timeout with the cancel asked well inside the race is named as what it is: the
stop's answer to the client lost or held behind the flood, #868's own product failure (CI job 146290588941), not
starvation. The bound-1 plant test, whose planted wait is its subject, is exempt from that,
and so is the forced round (#864), which asserts neither bound 1 nor the receipt. An earlier draft of this (#931's first
head) failed any round whose cancel came 15 s or more after the call; its own measurements had rounds at 15–27 s that
held bound 1, so it would have failed runs that pass.

**What the change was measured to do, and not do.** Same probe build, same load (6 copies, 20 busy loops, CI's round-1
path forced), shared runtime against the provider's own, six runs each, counted up to the last round's drain:
- the gateway's suspicions of the provider fell from 23–66 a run to 7–28: the provider now answers its probes promptly;
- the provider's suspicions of the gateway did not fall (20–65 before, 22–61 after). They come from the *gateway's*
  starved SWIM listener answering late, which a runtime for the provider cannot change;
- no provider-side `Dead` was seen in either batch, so the batch neither shows that one was removed nor that one
  remains. One gateway-side `Dead` was seen before the change, and none after. Six runs a side cannot tell those apart.
- three of the six runs after the change hit the 30 s race above (before the burst's deadline existed): `NotRunning` at
  29.4–29.9 s from call to cancel, and once a burst that never finished beginning. With the provider unloaded the
  calibration measures a faster mint, sizes a larger burst, and queuing all of it takes longer on an oversubscribed
  machine — which is what the deadline on the burst is for.

**This does not close #868.** A gateway starved by its own flood still runs its own SWIM on the starved runtime, so it
can still declare a healthy provider `Dead` and evict the lane the cancel rides. That is a product defect, and the
test's rounds can still meet it, as can the provider's own view of a gateway too starved to answer its probes. The open fix, waiting on a design decision, is a failure detector aware of its own
node's health (Lifeguard's local health multiplier: a node whose timers run late stretches its own timeouts, and counts
traffic it has read from the peer before it declares it dead), or a runtime of its own for the control plane. See #868.

**The general rule.** Two in-process nodes on one runtime are not two hosts. A load put on one of them reaches the
other's timers too, including its failure detector's. A test that loads one node and measures a promise of the other
gives the other a runtime of its own, or says why not. **Not applied, and why:** the CI soak
`a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` (`src/agent/call_soak_tests.rs`) also loads the
gateway and asserts bound 1 at the provider, on one runtime. Its load is batches of 20 calls (ten cancels at once), not a
flood of 10⁴ tasks, and it has not flaked on this mechanism; its `fleet` is shared with the 10⁵ release soak whose result
`docs/operations/what-is-proven.md` dates, measured on one runtime. Moving its provider changes that measurement's
conditions, so it waits for a flake that names this mechanism or for the soak's next dated run.
