#!/usr/bin/env bash
# Release blockers that a constant in the tree states (identity-and-lifecycle I7, #800's review finding 1).
#
# WHY IT EXISTS
#   Two OIDs: the consent grade extension's (`CONSENT_GRADE_OID`, I7) and the CA generation extension's
#   (`CA_GENERATION_OID`, identity-and-lifecycle I2, PR 2a), each beside its `…_IS_PROVISIONAL` constant in
#   mycelium-core/src/tls.rs. A certificate that carries an OID is permanent. **Both are registered** (deprecations.md
#   §196): they moved from the documentation PEN 32473 (RFC 5612) to the project's IANA Private Enterprise Number 67762
#   (docs/reference/oid-arcs.md), and both constants are `false`. The checks below stay, so an OID set provisional
#   again — or a new one put behind the same gate — is reported and held to the same release rule. The self-test reads
#   the tree too: `--release` over it reports no blocker and no warning.
#
#   THE RULE (the maintainer's decision of 2026-12-04, narrowing decision (e) of 2026-11-15, under which no release
#   could be cut while either constant was `true`): **a release is blocked when a published artifact enables a
#   provisional OID path**, not while the constant is `true`. Only a build with `provisional-consent-grade` or
#   `provisional-ca-generation` issues or reads either OID, and mycelium-core refuses to compile those features
#   without `--cfg mycelium_unstable_provisional_oids` (`scripts/check-provisional-oid-cfg.sh` shows it). So:
#     - a `true` OID constant is reported, by name, as a warning in either mode;
#     - THE RELEASE BUILDS below must enable neither feature nor the cfg — an error in either mode, so a pull request
#       that adds one is red before a tag is pushed.
#   The release workflow's `version` job runs this on every tag push (`--release`); CI and `make check` run it without.
#
#   THE RELEASE BUILDS, read as text and through Cargo's feature graph (a tripwire, not a parser of YAML or Docker):
#     - `.github/workflows/release.yml` and `docker/Dockerfile.node` (and `.cargo/config*`, if one appears): no line that
#       is not a comment (a `#` that starts a word outside quotes) names either feature, the cfg, or `--all-features`;
#       each has a `cargo build` line, or the check cannot see the build and fails closed;
#     - each `cargo build` there, its `--features` resolved from the workflow's env, the Dockerfile's ARG defaults and
#       every `--build-arg`, followed through every workspace crate's `[features]` and non-dev dependencies (with
#       `[workspace.dependencies]`): it must not turn on `mycelium/…` or `mycelium-core/…` `provisional-*`;
#     - AN ALLOWLIST (#885's review, rounds 1 and 3): in those files, a line that is not a comment and names `cargo`
#       or `cross` as a word, or whose command word is a `$` expansion, is a finding unless the whole line is a build
#       the parser reads in full — `[RUN [--mount=…]…] cargo build OPTIONS [&& cargo build OPTIONS]… [&& OTHER]…`, with
#       the options listed at `BUILD_VALUE`/`BUILD_FLAG` (one `--features`), OTHER naming neither cargo nor cross, and
#       none of ( ) [ ] { } ` ; | < > or `$(` on the line. A `*_FEATURES` value that is not a plain list
#       (`${{ vars.… }}`) and a variable with no value are findings too;
#     - every published workspace crate's default features, and its docs.rs metadata (`all-features`, `features`,
#       `rustc-args`/`rustdoc-args` naming the cfg).
#   TEST-ONLY AND NEVER-SHIPPED FEATURES (2026-12-11, #963), refused on every one of those paths the same way: every
#   feature a workspace crate defines whose name starts `test-` or ends `-internals` — today `mycelium-core/test-support`
#   (the hooks behind `#[cfg(any(test, feature = "test-support"))]`, such as `ControlLane::warm_entries_for_test` and
#   `consensus::hold_proposals`), `mycelium-core/test-frame-filter`, and `mycelium`'s `test-util`, `test-frame-filter`,
#   `fuzz-internals` and `model-internals` — and `sim` wherever a workspace crate defines it (mycelium-core, mycelium,
#   mycelium-wasm-host, mycelium-effects: not test-only, `mycelium record` exists only under it, but off in every shipped
#   build). A release file naming one as a word outside a comment, or a release build, a published crate's default, its
#   docs.rs build or **any other feature a published crate offers** reaching one through the feature graph, is an error in
#   either mode; a feature that is itself one of them (a `sim` forwarding `sim`) may reach another. A dev-dependency that
#   enables one (Cargo.toml's `mycelium-core = { …, features = ["test-support"] }`) stays allowed: it builds only tests,
#   and the graph does not follow dev-dependencies.
#   THE FEATURE GRAPH (#963's review, S1 and S2): a dependency named in several tables (`[dependencies]`,
#   `[build-dependencies]`, each `[target.….dependencies]`) is one dependency, its features the union of every table's
#   (so a target the release builds do not compile can over-report); a build's `--features dep/feature` turns on `dep`
#   with its declared features, as an entry of `[features]` does. A weak `dep?/feature` is read as enabling `dep`
#   (over-reports).
#   A YAML folded block scalar (`run: >`, `>-`, `>+`) in release.yml is refused, since it joins lines this reader
#   reads apart; cargo spliced with quotes or a backslash (`c""argo`, `ca\rgo`) still names cargo; `eval`, `sh`,
#   `bash`, `env`, `exec`, `source`, `xargs` and the like are refused as a command beside an allowlisted build.
#   What it guarantees, then: every cargo or cross build written in those files is either read in full and followed,
#   or refused by name. What it does not see: a build run through a program with another name (`make`, a script, a
#   binary copied under another name) or a command word that starts with a literal and expands later (`x$Y build`),
#   including a name assembled from variables (`c${A}go`); a
#   release build in another file; the cfg or a feature arriving through the environment from outside these files (a
#   job `env:` fed by `${{ vars.* }}` or a secret under a name other than `*_FEATURES`, `RUSTFLAGS` set on the runner);
#   a `.cargo/config.toml` COPY'd into `CARGO_HOME` or written by a step; a dependency outside the workspace, so a
#   non-workspace crate's test-only feature reached through a release feature (`x = ["tokio/test-util"]`) is not seen
#   (it is when a release file names it: `test-util` is a word the text check refuses); a test-only feature whose name
#   is neither `test-…` nor `…-internals`, nor `sim`.
#   Environment values are merged across the two files, so it may over-report.
#
#   THE THIRD CONSTANT, NOT NARROWED (2026-12-04). `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is behind neither
#   feature: it gates nothing at run time. A consent decision was refused by a build without `provisional-consent-grade`
#   while the grade's OID was provisional (every build reads one since the registered arc), but the replay it marks (a signed grant decision admitted again for the same request once its answer, `…/issued`,
#   is tombstoned) is reachable through a *service* decider's decision (`token:`, Ed25519) in a build without either
#   provisional feature — every release build, which enables `tls` — and identity-and-lifecycle row I7-S covers every
#   decider. So it still blocks `--release` by itself, as before, while it is `true`. I7-S's second PR (the addressed
#   node's own journal of the answers it gave) closed the replay and set it `false`.
#
#   A GATED WRITER (identity-and-lifecycle I2, PR 2b-1). `mycelium tls commit` (`commit_successor`) is a new path
#   that would write the generation extension: a successor is a generation-1 CA. While
#   `CA_GENERATION_OID_IS_PROVISIONAL` is `true`, that function must ask `ca_generation_oid_open()` before it
#   writes anything (itself, or through the one delegation THE WRITER RULE allows) — so a shipped binary refuses by
#   name and writes nothing. A `commit_successor` without the check fails this script in either mode: nothing new
#   ships under a provisional OID. A function added later that writes the extension is added to GATED_WRITERS below.
#   Since the registered arc the constant is `false`, so this rule is dormant (the gate check stays in the code) and a
#   shipped binary commits under 1.3.6.1.4.1.67762.2.1 — CI's `scripts/check-shipped-ca-generation-refusal.sh` shows
#   it doing so, and refusing a CA under the retired arc 32473.2.1.
#
#   THE WRITER RULE (narrowed after the independent review of #812, which planted four shapes that passed). While
#   the constant is `true`, every definition of a listed writer must hold the gate itself — an
#   `if !…ca_generation_oid_open()` ahead of its first line that mints or writes (`mint_ca_at(`, `write_public(`,
#   `write_private(`, `hard_link(`, `fs::write(`, `fs::rename(`) — with ONE exception: `commit_successor` may
#   delegate, only to `commit_successor_observed`, only when its own body has no mint or write line, and only when
#   the file defines `commit_successor_observed` and every definition of it holds the gate on its own. No other
#   writer may delegate, so two writers that hand to each other both fail, and a writer that delegates and then
#   writes fails.
#
#   WHAT THIS CHECK IS, AND WHAT IT CANNOT SEE (#812's review F6). It is a **tripwire over text**, not the guard.
#   What it sees: each line with its comments dropped (`//`, nested `/* */`) and the inside of its string literals
#   (plain, byte, C, raw, across lines) and char literals emptied, so a gate, a call or a write named in a comment or
#   a string counts for nothing; every definition of a listed name, whatever its visibility or qualifiers (`pub(…)`,
#   `const`, `async`, `unsafe`, `extern "…"`, generics), with any `#[…]` attributes before it on its line and any
#   space before its `(`, each followed by brace depth to its closing brace and each checked. It fails closed on the
#   wrapper: while the constant is `true` the file must define `commit_successor` (#818's review, R1). What it does
#   not see: it does not parse Rust, so it cannot tell that the `if` returns rather than logging and going on, or
#   that `if !x || ca_generation_oid_open()` is no gate; it does not see a write reached through a helper it does not
#   name, nor a macro that expands to one; a function defined inside a listed writer's body is not a definition of
#   its own, so a gated `commit_successor_observed` nested inside an ungated `commit_successor` lends the wrapper its
#   gate (#818's review, F5); a listed writer other than the wrapper missing from the file, or a writer under another
#   name, is invisible until it is listed (the list is not checked against the code); its scanner is approximate (an
#   unusual literal it misreads could hide what follows). **The guards are elsewhere:**
#   `mint_ca_at` (through `generate_ca`) refuses a generation above 0 by itself while the gate is closed, every reader
#   refuses the extension (`ca_generation`), and CI runs the shipped binary
#   (`scripts/check-shipped-ca-generation-refusal.sh`). This check only makes removing the early refusal a red build.
#
#   A NAMED GAP: SR1_AGENTFACTS_UNDECLARED (SR1, deprecations.md §233). SR1's default-closed gateway layer gates every
#   route merged with `with_http_routes`, so `mycelium-agentfacts`' two `/.well-known/agent-facts*` routes, meant for
#   callers with no Mycelium credential, answer 401 on a gateway with a credential model until the companion declares
#   them public (`DeclaredRoutes`). While `mycelium-agentfacts/src/http.rs` does not name `DeclaredRoutes`, `--release`
#   is blocked by name and a run without it warns. SR1's agentfacts PR declares the routes and removes this entry and
#   its self-test cases.
#
# USAGE
#   scripts/check-release-blockers.sh [--release] [--root DIR] [tls.rs path]
#     --release   the I7-S constant is an error (exit 1); without it, a warning. A release build that enables a
#                 provisional OID path, and an ungated writer, are errors in either mode; a provisional OID, a warning.
#     --root      the tree whose release builds are read (default the repository) — the self-test passes planted copies
#     path        the constants' file (default <root>/mycelium-core/src/tls.rs) — the self-test passes planted copies
#   scripts/check-release-blockers.sh --self-test
set -euo pipefail

self_test() {
  local dir
  dir=$(mktemp -d)
  # Each run of the check is counted, so the count printed is what ran, not a number kept by hand (#885's review).
  # The cases read a tree's release builds from a copy of the repository's that leaves out SR1's named gap (the
  # agentfacts router, a blocker with cases of its own below); a case that names its own `--root` overrides it, and
  # `real` reads the repository itself.
  local plain="$dir/plain" self_repo m
  self_repo=$(cd "$(dirname "$0")/.." && pwd)
  mkdir -p "$plain/.github/workflows" "$plain/docker"
  cp "$self_repo/.github/workflows/release.yml" "$plain/.github/workflows/release.yml"
  cp "$self_repo/docker/Dockerfile.node" "$plain/docker/Dockerfile.node"
  cp "$self_repo/Cargo.toml" "$plain/Cargo.toml"
  for m in $(python3 -c 'import sys,tomllib; print("\n".join(tomllib.load(open(sys.argv[1],"rb"))["workspace"]["members"]))' "$self_repo/Cargo.toml"); do
    mkdir -p "$plain/$m"; cp "$self_repo/$m/Cargo.toml" "$plain/$m/Cargo.toml"
  done
  run() { echo x >>"$dir/runs"; "$0" --root "$plain" "$@"; }
  real() { echo x >>"$dir/runs"; "$0" "$@"; }
  local shown_clear='pub const CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN: bool = false;\n'
  printf "pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = true;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = false;\n$shown_clear" >"$dir/blocked.rs"
  printf "pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = true;\n$shown_clear    pub fn commit_successor() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n" >"$dir/blocked-gen.rs"
  printf "pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = false;\n$shown_clear" >"$dir/clear.rs"
  printf 'pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = false;\npub const CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN: bool = true;\n' >"$dir/blocked-shown.rs"
  printf 'pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\n' >"$dir/missing.rs"
  printf 'pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = false;\n' >"$dir/missing-shown.rs"
  local ok=1
  # A provisional OID alone is a warning naming its constant, not a blocker (the maintainer's decision of 2026-12-04):
  # with the real release builds, which enable no provisional path, --release passes.
  if ! run --release "$dir/blocked.rs" 2>&1 | grep -q 'warning.*CONSENT_GRADE_OID_IS_PROVISIONAL'; then echo "self-test: a provisional grade OID was not named as a warning"; ok=0; fi
  if ! run --release "$dir/blocked.rs" >/dev/null 2>&1; then echo "self-test: a provisional grade OID with no release build enabling it failed --release"; ok=0; fi
  if ! run --release "$dir/blocked-gen.rs" 2>&1 | grep -q 'warning.*CA_GENERATION_OID_IS_PROVISIONAL'; then echo "self-test: a provisional generation OID was not named as a warning"; ok=0; fi
  if ! run --release "$dir/blocked-gen.rs" >/dev/null 2>&1; then echo "self-test: a provisional generation OID with no release build enabling it failed --release"; ok=0; fi
  if run --release "$dir/blocked-shown.rs" >/dev/null 2>&1; then echo "self-test: a consent decision that does not name what was shown passed --release"; ok=0; fi
  if ! run "$dir/blocked.rs" >/dev/null 2>&1; then echo "self-test: a provisional OID failed without --release"; ok=0; fi
  if ! run --release "$dir/clear.rs" >/dev/null 2>&1; then echo "self-test: registered OIDs failed --release"; ok=0; fi
  if run --release "$dir/missing.rs" >/dev/null 2>&1; then echo "self-test: a file without a constant passed"; ok=0; fi
  if run --release "$dir/missing-shown.rs" >/dev/null 2>&1; then echo "self-test: a file without the third constant passed"; ok=0; fi
  # The writer cases: every constant present, so that what fails or passes is the writer's gate.
  local head='pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = false;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = true;\npub const CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN: bool = false;\n'
  printf "${head}    pub fn commit_successor() {\n        mint();\n    }\n    pub fn next() { ca_generation_oid_open(); }\n" >"$dir/ungated.rs"
  printf "${head}    pub fn commit_successor() {\n        if !super::ca_generation_oid_open() { return; }\n        mint();\n    }\n" >"$dir/gated.rs"
  if run "$dir/ungated.rs" >/dev/null 2>&1; then echo "self-test: an ungated commit_successor passed under a provisional OID"; ok=0; fi
  if ! run "$dir/gated.rs" >/dev/null 2>&1; then echo "self-test: a gated commit_successor failed without --release"; ok=0; fi
  # #812's review F6: the gate named only in a comment, the gate asked after the publish with its answer discarded,
  # and an ungated writer that is `pub(crate)`.
  printf "${head}    pub fn commit_successor() {\n        // if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n" >"$dir/comment.rs"
  printf "${head}    pub fn commit_successor() {\n        mint_ca_at();\n        hard_link();\n        let _ = super::ca_generation_oid_open();\n        if !super::ca_generation_oid_open() { return; }\n    }\n" >"$dir/late.rs"
  printf "${head}    pub(crate) fn commit_successor() {\n        mint_ca_at();\n    }\n" >"$dir/crate.rs"
  if run "$dir/comment.rs" >/dev/null 2>&1; then echo "self-test: a gate named only in a comment passed"; ok=0; fi
  if run "$dir/late.rs" >/dev/null 2>&1; then echo "self-test: a gate asked after the mint and the publish passed"; ok=0; fi
  if run "$dir/crate.rs" >/dev/null 2>&1; then echo "self-test: an ungated pub(crate) commit_successor passed"; ok=0; fi
  # A wrapper that hands to the writer holding the gate passes; one that hands to an ungated writer does not.
  printf "${head}    pub fn commit_successor() {\n        commit_successor_observed()\n    }\n    pub(super) fn commit_successor_observed() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n" >"$dir/wrapped.rs"
  printf "${head}    pub fn commit_successor() {\n        commit_successor_observed()\n    }\n    pub(super) fn commit_successor_observed() {\n        mint_ca_at();\n    }\n" >"$dir/wrapped-ungated.rs"
  if ! run "$dir/wrapped.rs" >/dev/null 2>&1; then echo "self-test: a wrapper over a gated writer failed"; ok=0; fi
  if run "$dir/wrapped-ungated.rs" >/dev/null 2>&1; then echo "self-test: a wrapper over an ungated writer passed"; ok=0; fi
  # The review of the delegation rule (after #812): only `commit_successor` delegates, only to
  # `commit_successor_observed`, only when it writes nothing itself, and the delegate holds the gate on its own; a name
  # inside a string or a comment is neither a call nor a gate. Each case below must fail except M; M and N pin the
  # scanner's reading of literals.
  local gated_observed=$'    pub(super) fn commit_successor_observed() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n'
  plant() { printf '%b%s' "$head" "$2" >"$dir/$1"; }
  # A: the wrapper calls the delegate, discards its answer, and mints ungated itself.
  plant wrap-writes.rs $'    pub fn commit_successor() {\n        let _ = commit_successor_observed();\n        mint_ca_at();\n    }\n'"$gated_observed"
  # C: the delegate is ungated and names `commit_successor()` only in a log string.
  plant observed-string.rs $'    pub fn commit_successor() {\n        commit_successor_observed()\n    }\n    pub(super) fn commit_successor_observed() {\n        log("commit_successor()");\n        mint_ca_at();\n    }\n'
  # D: each hands to the other, so neither holds the gate.
  plant mutual.rs $'    pub fn commit_successor() {\n        commit_successor_observed()\n    }\n    pub(super) fn commit_successor_observed() {\n        commit_successor();\n        mint_ca_at();\n    }\n'
  # F: the wrapper is ungated and names `commit_successor_observed()` only in a string.
  plant wrap-string.rs $'    pub fn commit_successor() {\n        log("commit_successor_observed()");\n        mint_ca_at();\n    }\n'"$gated_observed"
  # G: the gate only inside a string literal.
  plant gate-string.rs $'    pub fn commit_successor() {\n        let s = "if !ca_generation_oid_open() {";\n        mint_ca_at();\n    }\n'
  # H: the gate only inside a block comment, over two lines.
  plant gate-block.rs $'    pub fn commit_successor() {\n        /* if !super::ca_generation_oid_open() {\n           return; } */\n        mint_ca_at();\n    }\n'
  # I: a gated definition for one build and an ungated one for another: every definition is checked.
  plant two-defs.rs $'    #[cfg(test)]\n    pub fn commit_successor() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n    #[cfg(not(test))]\n    pub fn commit_successor() {\n        mint_ca_at();\n    }\n'
  # K: the wrapper hands to a delegate that is not in the file, so nothing shows it holds the gate.
  plant wrap-absent.rs $'    pub fn commit_successor() {\n        commit_successor_observed()\n    }\n'
  # L: an ungated writer declared `async`, invisible to a `[pub] fn` pattern.
  plant async.rs $'    pub async fn commit_successor() {\n        mint_ca_at();\n    }\n'
  # M (must pass): a string over two lines that names a write, then the gate, then the write.
  plant multiline-ok.rs $'    pub fn commit_successor() {\n        let m = "mint_ca_at( is named \\\n            here";\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n'
  # N (must fail): a `\'"\'` char literal does not open a string that would hide the mint from the late gate.
  plant char-quote.rs $'    pub fn commit_successor<\'a>(x: &\'a str) {\n        let q = \'"\';\n        mint_ca_at();\n        let r = \'"\';\n        if !super::ca_generation_oid_open() { return; }\n    }\n'
  # #818's review: R1, the wrapper renamed away (fail closed: while the constant is `true` the file must define
  # `commit_successor`); R2, an ungated twin whose attribute sits on its line; R3, a space before the parenthesis;
  # R4, a C raw string ending in a backslash, which read as a plain string would hide the mint from the late gate;
  # R5 (must pass), C strings ahead of the gate.
  local gated_twin=$'    #[cfg(test)]\n    pub fn commit_successor() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n'
  plant renamed.rs $'    pub fn commit_successor_v2() {\n        mint_ca_at();\n    }\n'
  plant attr-line.rs "$gated_twin"$'    #[cfg(not(test))] pub fn commit_successor() { mint_ca_at(); }\n'
  plant space-paren.rs "$gated_twin"$'    #[cfg(not(test))]\n    pub fn commit_successor () {\n        mint_ca_at();\n    }\n'
  plant c-raw.rs $'    pub fn commit_successor() {\n        let p = cr"C:\\";\n        mint_ca_at();\n        let q = \'"\';\n        if !super::ca_generation_oid_open() { return; }\n    }\n'
  plant c-str-ok.rs $'    pub fn commit_successor() {\n        let p = c"a\\"b";\n        let q = cr#"x"y"#;\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n'
  if run "$dir/renamed.rs" >/dev/null 2>&1; then echo "self-test: (R1) a file with no commit_successor passed under a provisional OID"; ok=0; fi
  if run "$dir/attr-line.rs" >/dev/null 2>&1; then echo "self-test: (R2) an ungated definition with its attribute on its line passed"; ok=0; fi
  if run "$dir/space-paren.rs" >/dev/null 2>&1; then echo "self-test: (R3) an ungated definition with a space before its parenthesis passed"; ok=0; fi
  if run "$dir/c-raw.rs" >/dev/null 2>&1; then echo "self-test: (R4) a late gate behind a C raw string ending in a backslash passed"; ok=0; fi
  if ! run "$dir/c-str-ok.rs" >/dev/null 2>&1; then echo "self-test: (R5) a gated writer with C strings ahead of its gate failed"; ok=0; fi
  if run "$dir/wrap-writes.rs" >/dev/null 2>&1; then echo "self-test: (A) a wrapper that minted after delegating passed"; ok=0; fi
  if run "$dir/observed-string.rs" >/dev/null 2>&1; then echo "self-test: (C) an ungated delegate naming the wrapper in a string passed"; ok=0; fi
  if run "$dir/mutual.rs" >/dev/null 2>&1; then echo "self-test: (D) two writers handing to each other passed"; ok=0; fi
  if run "$dir/wrap-string.rs" >/dev/null 2>&1; then echo "self-test: (F) an ungated wrapper naming the delegate in a string passed"; ok=0; fi
  if run "$dir/gate-string.rs" >/dev/null 2>&1; then echo "self-test: (G) a gate inside a string literal passed"; ok=0; fi
  if run "$dir/gate-block.rs" >/dev/null 2>&1; then echo "self-test: (H) a gate inside a block comment passed"; ok=0; fi
  if run "$dir/two-defs.rs" >/dev/null 2>&1; then echo "self-test: (I) an ungated second definition passed"; ok=0; fi
  if run "$dir/wrap-absent.rs" >/dev/null 2>&1; then echo "self-test: (K) a wrapper over a delegate not in the file passed"; ok=0; fi
  if run "$dir/async.rs" >/dev/null 2>&1; then echo "self-test: (L) an ungated async commit_successor passed"; ok=0; fi
  if ! run "$dir/multiline-ok.rs" >/dev/null 2>&1; then echo "self-test: (M) a gated writer with a write named in a two-line string failed"; ok=0; fi
  if run "$dir/char-quote.rs" >/dev/null 2>&1; then echo "self-test: (N) a late gate behind a quote char literal passed"; ok=0; fi
  # THE RELEASE BUILDS (the maintainer's decision of 2026-12-04). A provisional OID constant is a warning that names
  # it; what blocks is a release build that enables a provisional OID path. Each tree below is a copy of the real
  # release workflow, docker/Dockerfile.node and every workspace Cargo.toml, with one line planted, read beside a
  # tls.rs whose OID constants are `true` and whose I7-S constant is `false`.
  local repo
  repo=$(cd "$(dirname "$0")/.." && pwd)
  printf 'pub const CONSENT_GRADE_OID_IS_PROVISIONAL: bool = true;\npub const CA_GENERATION_OID_IS_PROVISIONAL: bool = true;\npub const CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN: bool = false;\n    pub fn commit_successor() {\n        if !super::ca_generation_oid_open() { return; }\n        mint_ca_at();\n    }\n' >"$dir/oids.rs"
  tree() {
    local t="$dir/trees/$1" m
    mkdir -p "$t/.github/workflows" "$t/docker"
    cp "$repo/.github/workflows/release.yml" "$t/.github/workflows/release.yml"
    cp "$repo/docker/Dockerfile.node" "$t/docker/Dockerfile.node"
    cp "$repo/Cargo.toml" "$t/Cargo.toml"
    for m in $(python3 -c 'import sys,tomllib; print("\n".join(tomllib.load(open(sys.argv[1],"rb"))["workspace"]["members"]))' "$repo/Cargo.toml"); do
      mkdir -p "$t/$m"; cp "$repo/$m/Cargo.toml" "$t/$m/Cargo.toml"
    done
  }
  # Replace the first occurrence of $3 by $4 in tree $1's file $2; a text that is not there fails the self-test, so a
  # plant that no longer applies cannot pass vacuously.
  plant_in() {
    python3 - "$dir/trees/$1/$2" "$3" "$4" <<'PY' || { echo "self-test: the plant in $1/$2 did not apply"; ok=0; }
import sys
p, old, new = sys.argv[1:]
s = open(p).read()
if old not in s: sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
  }
  # passes TREE: --release exits 0 and its output names both provisional constants as a warning.
  passes() {
    local out
    if ! out=$(run --release --root "$dir/trees/$1" "$dir/oids.rs" 2>&1); then echo "self-test: ($1) failed --release: $out"; ok=0; return; fi
    for c in CONSENT_GRADE_OID_IS_PROVISIONAL CA_GENERATION_OID_IS_PROVISIONAL; do
      grep -q "warning.*$c" <<<"$out" || { echo "self-test: ($1) passed without a warning naming $c"; ok=0; }
    done
  }
  # refused TREE WHAT: fails with and without --release, naming a release build.
  refused() {
    local out
    if out=$(run --release --root "$dir/trees/$1" "$dir/oids.rs" 2>&1); then echo "self-test: ($1) $2 passed --release"; ok=0; return; fi
    grep -q "release build" <<<"$out" || { echo "self-test: ($1) $2 failed, but not naming a release build: $out"; ok=0; }
    if run --root "$dir/trees/$1" "$dir/oids.rs" >/dev/null 2>&1; then echo "self-test: ($1) $2 passed without --release"; ok=0; fi
  }
  tree clean; passes clean
  tree comment; plant_in comment .github/workflows/release.yml '  NODE_FEATURES:' '  # provisional-consent-grade and mycelium_unstable_provisional_oids, named in a comment only
  NODE_FEATURES:'; passes comment
  tree node-env; plant_in node-env .github/workflows/release.yml 'NODE_FEATURES: cli,' 'NODE_FEATURES: provisional-consent-grade,cli,'; refused node-env "a release.yml feature list enabling provisional-consent-grade"
  tree docker-arg; plant_in docker-arg docker/Dockerfile.node 'ARG NODE_FEATURES=cli,' 'ARG NODE_FEATURES=provisional-ca-generation,cli,'; refused docker-arg "a Dockerfile.node ARG enabling provisional-ca-generation"
  tree rustflags; plant_in rustflags .github/workflows/release.yml '          cargo build --release --locked --bin mycelium' '          RUSTFLAGS="--cfg mycelium_unstable_provisional_oids" cargo build --release --locked --bin mycelium'; refused rustflags "a release build setting the cfg"
  tree all-features; plant_in all-features docker/Dockerfile.node '--bin mycelium --features "$NODE_FEATURES"' '--bin mycelium --all-features'; refused all-features "a release build with --all-features"
  tree stem-feature; plant_in stem-feature mycelium-wasm-host/Cargo.toml 'stem = ["dep:tracing-subscriber"' 'stem = ["mycelium/provisional-consent-grade", "dep:tracing-subscriber"'; refused stem-feature "a release feature that enables provisional-consent-grade through a dependency"
  tree core-default; plant_in core-default mycelium-core/Cargo.toml 'default = []' 'default = ["provisional-ca-generation"]'; refused core-default "a published crate's default enabling provisional-ca-generation"
  # The root manifest has its own docs.rs table, so the plant replaces its features line: an appended second table is
  # invalid TOML, and the check would refuse it by crashing, not by finding the fault.
  tree docs-rs; plant_in docs-rs Cargo.toml 'features = ["tls", "metrics", "a2a", "llm", "compliance"]' 'all-features = true'; refused docs-rs "docs.rs building with all features"
  tree no-build; plant_in no-build docker/Dockerfile.node 'cargo build --release --locked --bin mycelium' 'true --bin mycelium'; plant_in no-build docker/Dockerfile.node 'cargo build --release --locked -p mycelium-wasm-host' 'true -p mycelium-wasm-host'
  if run --release --root "$dir/trees/no-build" "$dir/oids.rs" >/dev/null 2>&1; then echo "self-test: (no-build) a Dockerfile.node with no cargo build line passed"; ok=0; fi
  # #885's review: shapes of a release build the parser did not read, each failing open. Every plant below adds a root
  # feature `shipped` that enables provisional-consent-grade (so no release file names it) and builds with it in a
  # shape the check must either follow or refuse as unreadable.
  local rb='cargo build --release --locked --bin mycelium --features "$NODE_FEATURES"'
  evade() {
    tree "$1"
    plant_in "$1" Cargo.toml 'default = ["cli", "gateway", "consensus"]' 'default = ["cli", "gateway", "consensus"]
shipped = ["provisional-consent-grade"]'
    plant_in "$1" .github/workflows/release.yml "$2" "$3"
    refused "$1" "$4"
  }
  evade plain "$rb" "${rb%\"}"',shipped"' "a release build whose feature list adds a feature that reaches the provisional one"
  evade build-arg '--build-arg NODE_FEATURES="$NODE_FEATURES"' '--build-arg NODE_FEATURES="$NODE_FEATURES,shipped"' "(1) a --build-arg value"
  evade short-f "$rb" 'cargo build --release --locked --bin mycelium -F "$NODE_FEATURES,shipped"' "(2a) -F"
  evade auditable "$rb" 'cargo auditable build --release --locked --bin mycelium --features "$NODE_FEATURES,shipped"' "(2b) cargo auditable build"
  evade cross "$rb" 'cross build --release --locked --bin mycelium --features "$NODE_FEATURES,shipped"' "(2c) cross build"
  evade alias-b "$rb" 'cargo b --release --locked --bin mycelium --features "$NODE_FEATURES,shipped"' "(2d) cargo b"
  evade toolchain "$rb" 'cargo +1.96.0 build --release --locked --bin mycelium --features "$NODE_FEATURES,shipped"' "(2e) cargo +toolchain build"
  evade two-features "$rb" 'cargo build --release --locked --bin mycelium --features cli --features "$NODE_FEATURES,shipped"' "(2g) a second --features"
  evade quoted-hash "$rb" 'echo "step #1" && cargo build --release --locked --bin mycelium --features "$NODE_FEATURES,shipped"' "(2i) a quoted # ahead of the build"
  evade vars-env 'NODE_FEATURES: cli,tls,compliance,a2a,llm,metrics' 'NODE_FEATURES: ${{ vars.NODE_FEATURES }}' "a feature list the check cannot read (a repository variable)"
  # #885's review, round 3: a build whose command word is not literally `cargo` was skipped, not refused. The allowlist
  # refuses every line that names cargo or cross, or starts a command with `$`, unless it reads the whole line.
  local rs='--release --locked --bin mycelium --features "$NODE_FEATURES,shipped"'
  evade var-cargo "$rb" "\$CARGO build $rs" "(3) \$CARGO build"
  evade default-cargo "$rb" "\"\${CARGO:-cargo}\" build $rs" "(3) \${CARGO:-cargo} build"
  evade subshell "$rb" "(cargo build $rs)" "(3) a subshell"
  evade substitution "$rb" "out=\$(cargo build $rs)" "(3) a command substitution"
  evade sh-c "$rb" 'sh -c "cargo build --release --locked --bin mycelium --features cli,shipped"' "(3) sh -c"
  evade env-cargo "$rb" "env cargo build $rs" "(3) env cargo build"
  evade if-cargo "$rb" "if true; then cargo build $rs; fi" "(3) cargo build inside if"
  evade sub-var "$rb" "B=build; cargo \$B $rs" "(3) the subcommand in a variable"
  evade args-var "$rb" 'ARGS="--features cli,shipped"; cargo build --release --locked --bin mycelium $ARGS' "(3) the flags in a variable"
  tree exec-form
  plant_in exec-form Cargo.toml 'default = ["cli", "gateway", "consensus"]' 'default = ["cli", "gateway", "consensus"]
shipped = ["provisional-consent-grade"]'
  plant_in exec-form docker/Dockerfile.node 'ARG TARGETARCH' 'ARG TARGETARCH
RUN ["cargo", "build", "--release", "--bin", "mycelium", "--features", "cli,shipped"]'
  refused exec-form "(3) a Dockerfile RUN in exec form"
  # #885's review, round 4: a folded `run: >` block, a command word spliced with quotes or a backslash, and `eval` of
  # a repository variable after an allowlisted build.
  evade folded '      - name: Smoke' '      - name: Build once more
        run: >
          cargo build --release --locked --bin mycelium
          --features "$NODE_FEATURES,shipped"
      - name: Smoke' "(4) a folded block scalar"
  evade quote-splice "$rb" "c\"\"argo build $rs" "(4) c\"\"argo"
  evade quote-splice2 "$rb" "c\"a\"rgo build $rs" "(4) c\"a\"rgo"
  evade backslash-splice "$rb" "ca\\rgo build $rs" "(4) a backslash inside cargo"
  evade eval-after "$rb" "$rb && eval \"\$BUILD_CMD\"" "(4) eval after an allowlisted build"
  tree unrelated-env; plant_in unrelated-env .github/workflows/release.yml '  NODE_FEATURES: cli,tls,compliance,a2a,llm,metrics' '  NODE_FEATURES: cli,tls,compliance,a2a,llm,metrics
  CARGO_UNSTABLE_X: shipped'; passes unrelated-env
  tree manifest-path
  plant_in manifest-path mycelium-wasm-host/Cargo.toml 'stem = ["dep:tracing-subscriber"' 'stem = ["mycelium/provisional-consent-grade", "dep:tracing-subscriber"'
  plant_in manifest-path .github/workflows/release.yml 'cargo build --release --locked -p mycelium-wasm-host' 'cargo build --release --locked --manifest-path mycelium-wasm-host/Cargo.toml'
  plant_in manifest-path docker/Dockerfile.node 'cargo build --release --locked -p mycelium-wasm-host' 'cargo build --release --locked --manifest-path mycelium-wasm-host/Cargo.toml'
  refused manifest-path "(2f) --manifest-path"
  tree ws-deps
  printf '\n[workspace.dependencies]\nmycelium = { path = ".", features = ["provisional-consent-grade"] }\n' >>"$dir/trees/ws-deps/Cargo.toml"
  plant_in ws-deps mycelium-wasm-host/Cargo.toml 'mycelium = { path = "..", default-features = false }' 'mycelium = { workspace = true, default-features = false }'
  refused ws-deps "(2h) features from [workspace.dependencies]"
  # TEST-ONLY FEATURES (2026-12-11): `mycelium-core/test-support` and every other workspace feature named `test-…` or
  # `…-internals` are refused on the same paths as the provisional ones. The dev-dependency that turns `test-support`
  # on for `mycelium`'s tests (Cargo.toml's `[dev-dependencies]`) stays allowed: the clean tree above carries it.
  tree t-comment; plant_in t-comment .github/workflows/release.yml '  NODE_FEATURES:' '  # mycelium-core/test-support and test-util, named in a comment only
  NODE_FEATURES:'; passes t-comment
  tree t-node-env; plant_in t-node-env .github/workflows/release.yml 'NODE_FEATURES: cli,' 'NODE_FEATURES: mycelium-core/test-support,cli,'; refused t-node-env "a release.yml feature list enabling mycelium-core/test-support"
  tree t-docker-arg; plant_in t-docker-arg docker/Dockerfile.node 'ARG NODE_FEATURES=cli,' 'ARG NODE_FEATURES=test-frame-filter,cli,'; refused t-docker-arg "a Dockerfile.node ARG enabling test-frame-filter"
  tree t-stem-feature; plant_in t-stem-feature mycelium-wasm-host/Cargo.toml 'stem = ["dep:tracing-subscriber"' 'stem = ["mycelium/test-util", "dep:tracing-subscriber"'; refused t-stem-feature "a release feature that enables mycelium/test-util through a dependency"
  # The dev-dependency's features moved onto the normal dependency: no release file names it, the feature graph does.
  tree t-normal-dep; plant_in t-normal-dep Cargo.toml 'mycelium-core = { path = "mycelium-core" }' 'mycelium-core = { path = "mycelium-core", features = ["test-support"] }'; refused t-normal-dep "a normal dependency enabling mycelium-core/test-support"
  tree t-hidden
  plant_in t-hidden Cargo.toml 'default = ["cli", "gateway", "consensus"]' 'default = ["cli", "gateway", "consensus"]
shipped = ["mycelium-core/test-support"]'
  plant_in t-hidden .github/workflows/release.yml "$rb" "${rb%\"}"',shipped"'
  refused t-hidden "a release build whose feature list adds a feature that reaches mycelium-core/test-support"
  tree t-core-default; plant_in t-core-default mycelium-core/Cargo.toml 'default = []' 'default = ["test-support"]'; refused t-core-default "a published crate's default enabling test-support"
  tree t-root-default; plant_in t-root-default Cargo.toml 'default = ["cli", "gateway", "consensus"]' 'default = ["cli", "gateway", "consensus", "fuzz-internals"]'; refused t-root-default "mycelium's default enabling fuzz-internals"
  tree t-model; plant_in t-model mycelium-wasm-host/Cargo.toml 'stem = ["dep:tracing-subscriber"' 'stem = ["mycelium/model-internals", "dep:tracing-subscriber"'; refused t-model "a release feature that enables mycelium/model-internals"
  # mycelium-core carries its own docs.rs table (#1023): plant into it; a second table would be invalid TOML and "refuse" by crashing.
  tree t-docs-rs; plant_in t-docs-rs mycelium-core/Cargo.toml 'features = ["tls", "metrics", "compliance"]' 'features = ["tls", "metrics", "compliance", "test-support"]'; refused t-docs-rs "docs.rs building mycelium-core with test-support"
  tree t-ws-deps
  printf '\n[workspace.dependencies]\nmycelium = { path = ".", features = ["test-util"] }\n' >>"$dir/trees/t-ws-deps/Cargo.toml"
  plant_in t-ws-deps mycelium-wasm-host/Cargo.toml 'mycelium = { path = "..", default-features = false }' 'mycelium = { workspace = true, default-features = false }'
  refused t-ws-deps "test-util from [workspace.dependencies]"
  # Any crate's test-only feature, not only the six that exist today: a `test-hooks` feature new in mycelium-wasm-host.
  tree t-new-crate; plant_in t-new-crate mycelium-wasm-host/Cargo.toml 'stem = ["dep:tracing-subscriber"' 'test-hooks = []
stem = ["test-hooks", "dep:tracing-subscriber"'; refused t-new-crate "a new crate's test-hooks feature enabled by a release feature"
  # #963's review, S1: one dependency named in two tables is one dependency to cargo, its features the union; the
  # reader kept only the last table it read. A: two target tables; B: `[dependencies]` then `[build-dependencies]`, for
  # a test-only and a provisional feature.
  tree s1-target
  plant_in s1-target mycelium-wasm-host/Cargo.toml 'libc        = "0.2"' 'libc        = "0.2"
mycelium    = { path = "..", default-features = false, features = ["test-util"] }'
  plant_in s1-target mycelium-wasm-host/Cargo.toml 'rustix = { version = "1", features = ["fs", "process", "net"] }' 'mycelium = { path = "..", default-features = false }
rustix = { version = "1", features = ["fs", "process", "net"] }'
  refused s1-target "(S1) test-util on a dependency in one target table, the same dependency plain in a later one"
  for f in test-support provisional-consent-grade; do
    tree "s1-build-$f"
    plant_in "s1-build-$f" Cargo.toml 'mycelium-core = { path = "mycelium-core" }' "mycelium-core = { path = \"mycelium-core\", features = [\"$f\"] }"
    printf '\n[build-dependencies]\nmycelium-core = { path = "mycelium-core" }\n' >>"$dir/trees/s1-build-$f/Cargo.toml"
    refused "s1-build-$f" "(S1) $f on a normal dependency, the same dependency plain under [build-dependencies]"
  done
  # #963's review, S2: `dep/feature` on a build's feature list turns on the dependency with its declared features,
  # as `[features]` does; the reader followed only `feature`.
  for f in test-support provisional-consent-grade; do
    tree "s2-cli-$f"
    plant_in "s2-cli-$f" Cargo.toml 'mycelium-core = { path = "mycelium-core" }' "mycelium-core = { path = \"mycelium-core\" }
core-hooks = { package = \"mycelium-core\", path = \"mycelium-core\", optional = true, features = [\"$f\"] }"
    plant_in "s2-cli-$f" .github/workflows/release.yml 'NODE_FEATURES: cli,' 'NODE_FEATURES: core-hooks/tls,cli,'
    plant_in "s2-cli-$f" docker/Dockerfile.node 'ARG NODE_FEATURES=cli,' 'ARG NODE_FEATURES=core-hooks/tls,cli,'
    refused "s2-cli-$f" "(S2) core-hooks/tls on the feature list, core-hooks declaring $f"
  done
  # #963's review, M1: what only the text check sees — a test-only feature named in .cargo/config.toml (a cargo alias
  # the reader does not follow) — and a comment there naming one, which passes.
  tree m1-config; mkdir -p "$dir/trees/m1-config/.cargo"
  printf '[alias]\nrel = "build --release --features mycelium-core/test-support"\n' >"$dir/trees/m1-config/.cargo/config.toml"
  refused m1-config "(M1) a .cargo/config.toml alias naming mycelium-core/test-support"
  tree m1-config-comment; mkdir -p "$dir/trees/m1-config-comment/.cargo"
  printf '# test-support, test-util and sim, named in a comment only\n[build]\njobs = 4  # not test-frame-filter\n' >"$dir/trees/m1-config-comment/.cargo/config.toml"
  passes m1-config-comment
  # #963's review, M2: `sim` is off in every shipped build (src/main.rs's `record` module): a release build, a
  # published default or a docs.rs build that reaches it is refused.
  tree m2-sim-env; plant_in m2-sim-env .github/workflows/release.yml 'NODE_FEATURES: cli,' 'NODE_FEATURES: sim,cli,'; refused m2-sim-env "(M2) a release feature list enabling sim"
  tree m2-sim-default; plant_in m2-sim-default mycelium-effects/Cargo.toml 'default = []' 'default = ["sim"]'; refused m2-sim-default "(M2) a published crate's default enabling sim"
  # mycelium-wasm-host has its own docs.rs table, so the plant adds `sim` to its features line: an appended second table
  # is invalid TOML, which the check would refuse by crashing, not by finding the fault.
  tree m2-sim-docs; plant_in m2-sim-docs mycelium-wasm-host/Cargo.toml 'features = ["stem", "gateway", "llm", "object_store", "compliance"]' 'features = ["stem", "gateway", "llm", "object_store", "compliance", "sim"]'; refused m2-sim-docs "(M2) docs.rs building mycelium-wasm-host with sim"
  # #963's review, M3: a published crate's non-default feature that reaches a test-only feature or `sim`.
  tree m3-ollama; plant_in m3-ollama mycelium-reason/Cargo.toml 'ollama = ["llm", "dep:reqwest"]' 'ollama = ["mycelium/test-util", "llm", "dep:reqwest"]'; refused m3-ollama "(M3) mycelium-reason's ollama enabling mycelium/test-util"
  tree m3-metrics-sim; plant_in m3-metrics-sim mycelium-effects/Cargo.toml 'metrics = ["mycelium/metrics"]' 'metrics = ["mycelium/metrics", "mycelium/sim"]'; refused m3-metrics-sim "(M3) mycelium-effects's metrics enabling mycelium/sim"
  # SR1_AGENTFACTS_UNDECLARED, the named gap (see the header): a tree whose agentfacts router does not name
  # `DeclaredRoutes` is blocked under --release and warns without; one that names it is clear of the gap. Removed with
  # the entry by SR1's agentfacts PR.
  local sr1_out
  tree sr1-gap; mkdir -p "$dir/trees/sr1-gap/mycelium-agentfacts/src"
  printf 'pub fn agent_facts_router() -> axum::Router { axum::Router::new() }\n' >"$dir/trees/sr1-gap/mycelium-agentfacts/src/http.rs"
  if sr1_out=$(run --release --root "$dir/trees/sr1-gap" "$dir/oids.rs" 2>&1); then echo "self-test: (sr1-gap) an undeclared agentfacts router passed --release"; ok=0; fi
  grep -q '::error::.*SR1_AGENTFACTS_UNDECLARED' <<<"$sr1_out" || { echo "self-test: (sr1-gap) the refusal does not name SR1_AGENTFACTS_UNDECLARED: $sr1_out"; ok=0; }
  if ! sr1_out=$(run --root "$dir/trees/sr1-gap" "$dir/oids.rs" 2>&1); then echo "self-test: (sr1-gap) failed without --release: $sr1_out"; ok=0; fi
  grep -q 'warning.*SR1_AGENTFACTS_UNDECLARED' <<<"$sr1_out" || { echo "self-test: (sr1-gap) no warning without --release: $sr1_out"; ok=0; }
  tree sr1-declared; mkdir -p "$dir/trees/sr1-declared/mycelium-agentfacts/src"
  printf 'pub fn agent_facts_routes() -> mycelium::DeclaredRoutes { mycelium::DeclaredRoutes::new() }\n' >"$dir/trees/sr1-declared/mycelium-agentfacts/src/http.rs"
  passes sr1-declared
  # Whether the real tree still has the gap: while it does, a --release over it fails naming that gap and nothing else.
  local sr1_gap=0
  grep -q 'DeclaredRoutes' "$repo/mycelium-agentfacts/src/http.rs" || sr1_gap=1
  # only_sr1_gap OUTPUT: every `::error::` line in OUTPUT names SR1_AGENTFACTS_UNDECLARED, and one does.
  only_sr1_gap() { grep -q '::error::.*SR1_AGENTFACTS_UNDECLARED' <<<"$1" && ! grep '::error::' <<<"$1" | grep -qv SR1_AGENTFACTS_UNDECLARED; }
  # The constants with the real tree: the OIDs warn and pass; I7-S still blocks (blocked-shown.rs above).
  local real_out
  if ! real_out=$(real --release "$dir/oids.rs" 2>&1) && ! { [[ $sr1_gap == 1 ]] && only_sr1_gap "$real_out"; }; then echo "self-test: provisional OIDs with the real release builds failed --release: $real_out"; ok=0; fi
  # The tree itself (the registered IANA PEN 67762, deprecations.md §196): both OIDs registered and I7-S closed, so
  # --release passes, reports no blocker, and names no constant — a constant set `true` again is seen here. While SR1's
  # gap is open it fails instead, naming that gap and no other.
  local tree_out
  if [[ $sr1_gap == 1 ]]; then
    if tree_out=$(real --release 2>&1); then echo "self-test: the tree passed --release with SR1_AGENTFACTS_UNDECLARED open"; ok=0; fi
    only_sr1_gap "$tree_out" || { echo "self-test: the tree's --release failed on something besides SR1_AGENTFACTS_UNDECLARED: $tree_out"; ok=0; }
  else
    if ! tree_out=$(real --release 2>&1); then echo "self-test: the tree failed --release: $tree_out"; ok=0; fi
    if ! grep -q '^check-release-blockers: no blocker$' <<<"$tree_out"; then echo "self-test: the tree's --release did not report no blocker: $tree_out"; ok=0; fi
  fi
  if grep -qE '_IS_PROVISIONAL|CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN' <<<"$tree_out"; then echo "self-test: the tree's --release names a constant: $tree_out"; ok=0; fi
  if [[ -n "$dir" && -d "$dir/trees" ]]; then rm -rf -- "$dir/trees"; fi
  if [[ -n "$dir" && -d "$dir/plain" ]]; then rm -rf -- "$dir/plain"; fi
  rm -f "$dir/oids.rs"
  rm -f "$dir/blocked.rs" "$dir/blocked-gen.rs" "$dir/blocked-shown.rs" "$dir/clear.rs" "$dir/missing.rs" "$dir/missing-shown.rs" "$dir/ungated.rs" "$dir/gated.rs" "$dir/comment.rs" "$dir/late.rs" "$dir/crate.rs" "$dir/wrapped.rs" "$dir/wrapped-ungated.rs" \
    "$dir/wrap-writes.rs" "$dir/observed-string.rs" "$dir/mutual.rs" "$dir/wrap-string.rs" "$dir/gate-string.rs" "$dir/gate-block.rs" "$dir/two-defs.rs" "$dir/wrap-absent.rs" "$dir/async.rs" "$dir/multiline-ok.rs" "$dir/char-quote.rs" \
    "$dir/renamed.rs" "$dir/attr-line.rs" "$dir/space-paren.rs" "$dir/c-raw.rs" "$dir/c-str-ok.rs"
  local runs
  runs=$(wc -l <"$dir/runs" | tr -d ' ')
  rm -f "$dir/runs"
  rmdir "$dir"
  if [[ $ok == 1 ]]; then echo "check-release-blockers --self-test: ok ($runs runs of the check)"; else exit 1; fi
}

release=0
root=""
file=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --self-test) self_test; exit 0 ;;
    --release) release=1 ;;
    --root) root="${2:?--root needs a directory}"; shift ;;
    *) file="$1" ;;
  esac
  shift
done
[[ -n "$root" ]] || root=$(cd "$(dirname "$0")/.." && pwd)
[[ -n "$file" ]] || file="$root/mycelium-core/src/tls.rs"

blocked=0
warned=0
for constant in CONSENT_GRADE_OID_IS_PROVISIONAL CA_GENERATION_OID_IS_PROVISIONAL CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN; do
  line=$(grep -E "^pub const ${constant}: bool = (true|false);" "$file" || true)
  if [[ -z "$line" ]]; then
    echo "check-release-blockers: $file has no \`pub const ${constant}: bool = …;\` line — the check cannot read the blocker" >&2
    exit 1
  fi
  if [[ "$line" == *"= true;"* ]]; then
    if [[ "$constant" == CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN ]]; then
      # Not narrowed (2026-12-04): the replay it marked was reachable through a service decider's decision in every
      # release build, so while `true` it blocks a release by itself (see THE THIRD CONSTANT above).
      msg="release blocked: ${constant} is true in $file — a signed grant decision, any decider's (service or consent), does not name what its decider saw or can be admitted again once its answer (…/issued) is removed (identity-and-lifecycle I7-S; RELEASING.md § 2)"
      if [[ $release == 1 ]]; then
        echo "::error::$msg"
        blocked=1
      else
        echo "check-release-blockers: warning: $msg"
        warned=1
      fi
    else
      # A provisional OID is reported, never a blocker by itself: what blocks is a release build that enables its path
      # (THE RELEASE BUILDS above).
      msg="${constant} is true in $file — the OID is the documentation-PEN placeholder until the registered IANA PEN arc replaces it; only a build with its provisional feature and \`--cfg mycelium_unstable_provisional_oids\` issues or reads it, and no release build may (identity-and-lifecycle I7 and I2; RELEASING.md § 2)"
      if [[ $release == 1 ]]; then echo "::warning::check-release-blockers: warning: $msg"; else echo "check-release-blockers: warning: $msg"; fi
      warned=1
    fi
  fi
done

# THE RELEASE BUILDS: no release build enables a provisional OID path. An error in either mode, so a pull request that
# adds one is red before a tag is ever pushed.
findings=$(python3 - "$root" <<'PY'
import pathlib, re, sys, tomllib

root = pathlib.Path(sys.argv[1])
PROV = {"provisional-consent-grade", "provisional-ca-generation"}
CFG = "mycelium_unstable_provisional_oids"
TOKENS = sorted(PROV) + [CFG, "--all-features"]
OWNERS = {"mycelium", "mycelium-core"}  # the crates that define the provisional features
out = []

# The workspace's manifests, read first: the test-only features below are named by what the crates define.
ws = tomllib.loads((root / "Cargo.toml").read_text())
manifests = {".": ws}
for m in ws.get("workspace", {}).get("members", []):
    mp = root / m / "Cargo.toml"
    if mp.exists():
        manifests[m] = tomllib.loads(mp.read_text())
# TEST-ONLY FEATURES (2026-12-11): every feature a workspace crate defines whose name starts `test-` or ends
# `-internals` — today `mycelium-core`'s `test-support` and `test-frame-filter`, and `mycelium`'s `test-util`,
# `test-frame-filter`, `fuzz-internals` and `model-internals`. Each exposes hooks that only a test, the fuzz harness or
# the acceptor's model may use, so no release build may enable one; a dev-dependency may (the feature graph below does
# not follow dev-dependencies). Named by pattern, so a crate that adds one is covered without a list to keep.
TEST_ONLY_NAME = re.compile(r"^test-|-internals$")
TEST_ONLY = {(d["package"]["name"], f) for d in manifests.values() if "package" in d
             for f in d.get("features", {}) if TEST_ONLY_NAME.search(f)}
# OFF IN EVERY SHIPPED BUILD (#963's review, M2): `sim`, the replay seams, wherever a workspace crate defines it (today
# mycelium-core, mycelium, mycelium-wasm-host, mycelium-effects). Not test-only — `mycelium record` exists only under it
# (src/main.rs) — but no published artifact may enable it, so it is refused on the same paths.
SHIP_OFF = {(d["package"]["name"], f) for d in manifests.values() if "package" in d
            for f in d.get("features", {}) if f == "sim"}
FORBIDDEN_FEATURES = TEST_ONLY | SHIP_OFF
TEST_ONLY_WORDS = [(f, re.compile(r"(?<![\w-])" + re.escape(f) + r"(?![\w-])"))
                   for f in sorted({f for _, f in FORBIDDEN_FEATURES})]

def code(line):
    """A YAML, shell or Dockerfile line without its comment: from the first `#` that starts a word outside quotes
    (#885's review: `echo "step #1" && cargo build …` is not a comment)."""
    q, esc, prev = None, False, " "
    for i, ch in enumerate(line):
        if esc:
            esc = False
        elif q:
            if ch == "\\" and q == '"':
                esc = True
            elif ch == q:
                q = None
        elif ch in "\"'":
            q = ch
        elif ch == "\\":
            esc = True
        elif ch == "#" and prev.isspace():
            return line[:i]
        prev = ch
    return line

import shlex
# AN ALLOWLIST, NOT A PATTERN (#885's review, round 3). In a release file, after quote-aware comment stripping, a line
# that names `cargo` or `cross` as a word, or whose command word starts with `$`, is a finding unless the whole line is
# a build the parser reads in full:
#   [RUN [--mount=…|--network=…|--security=…]…]  cargo build OPTIONS  [&& cargo build OPTIONS]…  [&& OTHER]…
# where OPTIONS are only -p/--package, --bin, one --features, --target, --target-dir, --profile, -j/--jobs (each with a
# value) and --release, --locked, --frozen, --offline, --no-default-features, -q/--quiet, -v/--verbose; OTHER is a
# command that names neither cargo nor cross and whose first word is not a `$` expansion; and the line holds none of
# ( ) [ ] { } ` ; | < > — so no subshell, command substitution, exec form, group, pipe, redirection or `${VAR:-…}`
# can carry a build past the reader. In the real tree that allows exactly the two `cargo build` lines in each of
# release.yml (the macOS job) and docker/Dockerfile.node (one RUN, with `mkdir` and `cp` after the builds).
BUILD_VALUE = {"-p", "--package", "--bin", "--features", "--target", "--target-dir", "--profile", "-j", "--jobs"}
BUILD_FLAG = {"--release", "--locked", "--frozen", "--offline", "--no-default-features", "-q", "--quiet", "-v",
              "--verbose"}
NAMES_CARGO = re.compile(r"(?<![\w-])(cargo|cross)(?![\w-])")
FORBIDDEN = set("()[]{}`;|<>")
RUNS_A_COMMAND = {"eval", "sh", "bash", "dash", "zsh", "source", ".", "exec", "env", "xargs", "command", "nohup"}
DOCKER_RUN = re.compile(r"^\s*RUN\s+((?:--(?:mount|network|security)=\S+\s+)*)")
ASSIGN = re.compile(r"^[A-Za-z_][\w.-]*=")
KEYWORDS = {"if", "then", "else", "elif", "fi", "do", "done", "while", "until", "for", "!", "time", "case", "esac"}

def dollar_command(line):
    """Whether a command word on this line is a `$` expansion (`$CARGO build`, `"$X" …`)."""
    # `${{ … }}` is the workflow's, filled in before the shell runs; any `${…}` keeps its `$` but loses its braces, so
    # the split below cannot cut it in two.
    line = re.sub(r"\$\{\{.*?\}\}", "X", line)
    line = re.sub(r"\$\{[^{}]*\}", "$V", line)
    # A quoted word keeps only whether it starts with `$`, so a separator inside a string is not one; a `[[ … ]]` or
    # `[ … ]` test is a command of its own, whose `&&` and operands are not command words.
    line = re.sub(r"\"([^\"]*)\"|'([^']*)'", lambda m: '"$V"' if (m.group(1) or m.group(2) or "").startswith("$") else '"s"', line)
    line = re.sub(r"\[\[.*?\]\]|\[ [^]]* \]", "true", line)
    for part in re.split(r"&&|\|\||;|\||\$\(|`|\(|\)|\{|\}", line):
        words = part.split()
        while words and (ASSIGN.match(words[0]) or words[0] in KEYWORDS):
            words = words[1:]
        if words and words[0].lstrip("\"'").startswith("$") and not words[0].lstrip("\"'").startswith("${{"):
            return True
    return False

def read_line(rel, n, line):
    """True when `line` is a build the parser reads in full (appended to `builds`); a finding when it names cargo or
    cross, or starts a command with `$`, and is not; False for any other line."""
    where = f"{rel}:{n}"
    # A word spliced with quotes or a backslash (`c""argo`, `c"a"rgo`, `ca\rgo`) is still cargo to the shell, so the
    # match is made with every quote and backslash removed (#885's review, round 4).
    spliced = re.sub(r"[\"'\\]", "", line)
    if not NAMES_CARGO.search(spliced) and not dollar_command(line):
        return False
    bad = lambda why: out.append(f"{where}: a line the check cannot read as a plain release build ({why}) — it fails closed")
    rest = line
    if rel.endswith("Dockerfile.node") or "Dockerfile" in rel:
        m = DOCKER_RUN.match(line)
        if not m:
            bad("not a `RUN` with `cargo build`"); return False
        rest = line[m.end():]
    hit = sorted(set(rest) & FORBIDDEN)
    if hit:
        bad("it holds " + " ".join(f"`{c}`" for c in hit)); return False
    if "$(" in rest:
        bad("a command substitution"); return False
    got = []
    for seg in rest.split("&&"):
        try:
            toks = shlex.split(seg, posix=True)
        except ValueError:
            bad("it cannot be split"); return False
        if not toks:
            bad("an empty command"); return False
        if not NAMES_CARGO.search(seg):
            if toks[0].startswith("$"):
                bad(f"`{toks[0]}` as a command"); return False
            # A command that runs another command line (#885's review, round 4: `&& eval "$BUILD_CMD"`).
            if toks[0] in RUNS_A_COMMAND:
                bad(f"`{toks[0]}` after a build"); return False
            continue
        if toks[:2] != ["cargo", "build"]:
            bad(f"`{' '.join(toks[:3])}`, not `cargo build`"); return False
        pkg, feats, nfeat, dflt, rest_t, j = None, None, 0, True, toks[2:], 0
        while j < len(rest_t):
            t = rest_t[j]
            name, eq, val = t.partition("=")
            if name in BUILD_VALUE:
                if not eq:
                    if j + 1 >= len(rest_t):
                        bad(f"`{t}` without a value"); return False
                    val = rest_t[j + 1]; j += 1
                if NAMES_CARGO.search(val):
                    bad(f"`{t} {val}`"); return False
                if name in ("-p", "--package"):
                    pkg = val
                if name == "--features":
                    feats, nfeat = val, nfeat + 1
            elif t in BUILD_FLAG:
                dflt = dflt and t != "--no-default-features"
            else:
                bad(f"`{t}`"); return False
            j += 1
        if nfeat > 1:
            bad("more than one `--features`"); return False
        got.append((where, pkg, feats, dflt))
    if not got:
        bad("it names cargo or cross but builds nothing the check reads"); return False
    builds.extend(got)
    return True

def read_build_args(rel, n, line):
    """`--build-arg NAME=value` pairs, expanded against `env` below (#885's review, round 1)."""
    if "--build-arg" not in line:
        return
    try:
        toks = shlex.split(line, posix=True)
    except ValueError:
        out.append(f"{rel}:{n}: a `--build-arg` line the check cannot split — it fails closed"); return
    for i, t in enumerate(toks):
        if t == "--build-arg" and i + 1 < len(toks) and "=" in toks[i + 1]:
            k, v = toks[i + 1].split("=", 1)
            buildargs.append((k, v))

# 1. The release build files, as text: no feature, cfg or `--all-features` on a line that is not a comment.
release_files = [".github/workflows/release.yml", "docker/Dockerfile.node"]
release_files += [p for p in (".cargo/config.toml", ".cargo/config") if (root / p).exists()]
env = {}        # NAME -> values from `NAME: value` (the workflow's env) and `ARG NAME=value` (the Dockerfile's)
buildargs = []  # (NAME, raw value) from `--build-arg NAME=value`, expanded against `env` below
builds = []     # (file:line, package or None, features text or None, default features on)
for rel in release_files:
    p = root / rel
    if not p.exists():
        out.append(f"{rel} is missing — the check cannot see this release build")
        continue
    seen_build = False
    # Each line without its comment; a Dockerfile or shell continuation (`\` at the end) joined to the next, so one
    # cargo command is one logical line, reported at its first line.
    logical, buf, at = [], "", 0
    for n, raw in enumerate(p.read_text().split("\n"), 1):
        line = code(raw)
        if not buf:
            at = n
        if line.rstrip().endswith("\\"):
            buf += line.rstrip()[:-1] + " "
            continue
        logical.append((at, buf + line))
        buf = ""
    if buf:
        logical.append((at, buf))
    for n, line in logical:
        for t in TOKENS:
            if t in line:
                out.append(f"{rel}:{n}: a release build names `{t}`")
        for t, word in TEST_ONLY_WORDS:
            if word.search(line):
                out.append(f"{rel}:{n}: a release build names the feature `{t}`, test-only or off in every shipped build")
        m = re.match(r"\s*(?:ARG\s+)?([A-Z_]+_FEATURES)\s*[:=]\s*(.*?)\s*$", line)
        if m:
            v = m.group(2).strip("\"'")
            if not re.fullmatch(r"[A-Za-z0-9_,/-]*", v):
                out.append(f"{rel}:{n}: a release build's `{m.group(1)}` is `{v}`, which the check cannot read — it fails closed")
            else:
                env.setdefault(m.group(1), set()).add(v)
        # A YAML folded block scalar joins its lines with spaces, so a build could continue on a line this reader takes
        # for another command (#885's review, round 4). The release files have none; any is refused.
        if rel.endswith((".yml", ".yaml")) and re.search(r"(^|\s)[\w-]+:\s*>[-+0-9]*\s*$", line):
            out.append(f"{rel}:{n}: a YAML folded block scalar (`>`) the check does not read line by line — it fails closed")
        read_build_args(rel, n, line)
        seen_build |= read_line(rel, n, line)
    if rel in ("docker/Dockerfile.node", ".github/workflows/release.yml") and not seen_build:
        out.append(f"{rel} has no `cargo build` line — the check cannot see this release build (renamed or moved?)")

def expand(text, at):
    """Every value of `text` with each `$VAR` / `${VAR}` replaced by each value the release files give it; a variable
    with none is a finding, since the check cannot see what it builds."""
    lists = [text]
    for var in sorted(set(re.findall(r"\$\{?([A-Za-z_][A-Za-z0-9_]*)\}?", text))):
        if var not in env:
            out.append(f"{at}: a release build names `${var}`, which has no value in the release files")
            return []
        lists = [re.sub(r"\$\{?" + var + r"\}?(?![A-Za-z0-9_])", val, fl) for fl in lists for val in sorted(env[var])]
    return lists

# A `--build-arg NAME=value` overrides the Dockerfile's ARG default, so each expansion is one more value of NAME.
used = {v for _, _, f, _ in builds for v in re.findall(r"\$\{?([A-Za-z_][A-Za-z0-9_]*)\}?", f or "")}
for k, v in buildargs:
    if k not in used:
        continue  # a build argument no release build's feature list reads (VERSION, REVISION)
    for val in expand(v, f"--build-arg {k}"):
        env.setdefault(k, set()).add(val)

# 2. The workspace's packages and their features, to follow a release feature list through every dependency.
pkgs = {}
for where, d in manifests.items():
    if "package" not in d:
        continue
    deps = {}
    tables = [d.get("dependencies", {}), d.get("build-dependencies", {})]
    for t in d.get("target", {}).values():
        tables += [t.get("dependencies", {}), t.get("build-dependencies", {})]
    for t in tables:
        for key, spec in t.items():
            spec = spec if isinstance(spec, dict) else {"version": spec}
            if spec.get("workspace"):
                # `key = { workspace = true, … }`: the root's `[workspace.dependencies]` entry, its features added to
                # the member's (#885's review, 2h).
                base = ws.get("workspace", {}).get("dependencies", {}).get(key, {})
                base = base if isinstance(base, dict) else {"version": base}
                spec = {**base, **spec, "features": list(base.get("features", [])) + list(spec.get("features", []))}
            new = {"pkg": spec.get("package", key), "features": list(spec.get("features", [])),
                   "default": spec.get("default-features", True), "optional": spec.get("optional", False)}
            # One key in several tables (`[dependencies]`, `[build-dependencies]`, each `[target.….dependencies]`) is
            # one dependency to cargo, its features unified: every table's features count, its default features are on
            # if any table leaves them on, and it is optional only if every table says so (#963's review, S1). The
            # union may over-report a target the release builds do not compile; it never under-reports.
            same = next((o for o in deps.setdefault(key, []) if o["pkg"] == new["pkg"]), None)
            if same is None:
                deps[key].append(new)
            else:
                same["features"] += [f for f in new["features"] if f not in same["features"]]
                same["default"] = same["default"] or new["default"]
                same["optional"] = same["optional"] and new["optional"]
    pkgs[d["package"]["name"]] = {"where": where, "features": d.get("features", {}), "deps": deps,
                                  "publish": d["package"].get("publish", True) is not False,
                                  "docs": d["package"].get("metadata", {}).get("docs", {}).get("rs", {})}
root_pkg = ws.get("package", {}).get("name")

def closure(pkg, feats, default=True):
    """Every (package, feature) a build of `pkg` with `feats` turns on, through workspace dependencies."""
    on, todo, deps_done = set(), [], set()
    def dep(p, key):
        """Turn on `p`'s dependency `key` with its declared features; the packages it names."""
        dds = pkgs[p]["deps"].get(key, [])
        if (p, key) not in deps_done:
            deps_done.add((p, key))
            for dd in dds:
                todo.extend((dd["pkg"], f) for f in dd["features"])
                if dd["default"]:
                    todo.append((dd["pkg"], "default"))
        return [dd["pkg"] for dd in dds]
    def apply(p, e):
        """One entry of `p`'s `[features]` list or of a build's feature list, read the same way: a command-line
        `dep/feature` turns on the dependency with its declared features, as in `[features]` (#963's review, S2)."""
        if e.startswith("dep:"):
            dep(p, e[4:])
        elif "/" in e:
            key, sub = e.split("/", 1)
            key = key.rstrip("?")
            targets = dep(p, key)
            if not targets and key in pkgs:
                targets = [key]  # `member/feature` on a command line names a workspace package
            todo.extend((t, sub) for t in targets)
        elif e in pkgs[p]["features"] or e == "default":
            todo.append((p, e))
        else:
            dep(p, e)
    def start(p, fs, dflt):
        for f in fs:
            apply(p, f)
        if dflt:
            todo.append((p, "default"))
        for key, dds in pkgs[p]["deps"].items():
            if any(not dd["optional"] for dd in dds):
                dep(p, key)
    start(pkg, feats, default)
    started = {pkg}
    while todo:
        p, f = todo.pop()
        if p not in pkgs or (p, f) in on:
            continue
        on.add((p, f))
        if p not in started:
            started.add(p)
            start(p, [], False)
        for e in pkgs[p]["features"].get(f, []):
            apply(p, e)
    return on

def judge(on, what):
    for p, f in sorted(on):
        if p in OWNERS and f in PROV:
            out.append(f"{what} enables `{p}/{f}` — a release build reaches a provisional OID path")
        elif (p, f) in TEST_ONLY:
            out.append(f"{what} enables `{p}/{f}` — a release build reaches a test-only feature")
        elif (p, f) in SHIP_OFF:
            out.append(f"{what} enables `{p}/{f}` — a release build reaches a feature off in every shipped build")

# 3. Each release cargo build, its feature list resolved from the workflow's env and the Dockerfile's ARGs.
for at, pkg, feats, dflt in builds:
    pkg = pkg or root_pkg
    if pkg not in pkgs:
        out.append(f"{at}: a release build of `{pkg}`, which is not a workspace package — the check cannot follow it")
        continue
    # Each `$VAR` / `${VAR}` takes every value the release files give it: the workflow's env, the Dockerfile's ARG
    # default, and each `--build-arg` (#885's review, 1).
    lists = expand(feats or "", at)
    for fl in lists:
        fs = [f for f in re.split(r"[,\s]+", fl) if f]
        on = closure(pkg, fs, dflt)
        judge(on, f"{at}: the release build of `{pkg}` with `{fl or '(default)'}`")

# 4. Every published crate's default features and its docs.rs build.
for name, p in sorted(pkgs.items()):
    if not p["publish"]:
        continue
    judge(closure(name, [], True), f"{p['where']}/Cargo.toml: `{name}`'s default features (a published crate's release build)")
    docs = p["docs"]
    if docs.get("all-features"):
        out.append(f"{p['where']}/Cargo.toml: `{name}`'s docs.rs release build enables all features")
    if docs.get("features"):
        judge(closure(name, docs["features"], not docs.get("no-default-features", False)),
              f"{p['where']}/Cargo.toml: `{name}`'s docs.rs release build")
    for k in ("rustc-args", "rustdoc-args"):
        if any(CFG in a for a in docs.get(k, [])):
            out.append(f"{p['where']}/Cargo.toml: `{name}`'s docs.rs release build passes `{CFG}`")
    # Every other feature a published crate offers is one a downstream build may turn on (#963's review, M3): none may
    # reach a provisional, test-only or never-shipped feature, unless it is one itself (a `sim` that forwards `sim`).
    for f in sorted(p["features"]):
        if f == "default" or (name, f) in FORBIDDEN_FEATURES or (name in OWNERS and f in PROV):
            continue
        judge(closure(name, [f], False), f"{p['where']}/Cargo.toml: `{name}`'s feature `{f}` (a published crate's)")
print("\n".join(out))
PY
)
if [[ -n "$findings" ]]; then
  while IFS= read -r f; do echo "::error::check-release-blockers: $f (RELEASING.md § 2)"; done <<<"$findings"
  exit 1
fi
# Writers of the generation extension must be gated while its OID is provisional (see A GATED WRITER above).
# `commit_successor` hands straight to `commit_successor_observed`, which holds the gate (and reports its steps to a
# test). That is the one delegation the check accepts (THE WRITER RULE above): every other listed writer holds the gate
# itself.
GATED_WRITERS=(commit_successor commit_successor_observed)
WRAPPER=commit_successor
DELEGATE=commit_successor_observed
if grep -qE '^pub const CA_GENERATION_OID_IS_PROVISIONAL: bool = true;' "$file"; then
  # One pass over the file. Each line is first cleaned: comments (`//`, nested `/* */`) dropped, the inside of string
  # literals (plain, byte and raw, across lines) and char literals emptied, so nothing named inside one counts. Then
  # every definition of a listed writer — `fn NAME(` or `fn NAME<`, after any of `pub`, `pub(…)`, `const`, `async`,
  # `unsafe`, `extern "…"` — is followed by brace depth to its closing brace, and one record printed per definition:
  #   NAME GATED WROTE CALLS
  # GATED: an `if !…ca_generation_oid_open()` before the first line that mints or writes; WROTE: any such line;
  # CALLS: a call of DELEGATE (`DELEGATE(`), counted only in a definition of WRAPPER.
  records=$(awk -v names="$(IFS='|'; echo "${GATED_WRITERS[*]}")" -v wrapper="$WRAPPER" -v delegate="$DELEGATE" '
    function clean(s,   out, i, n, c, nx, j, h, k, pre) {
      out = ""; n = length(s); i = 1
      while (i <= n) {
        c = substr(s, i, 1); nx = substr(s, i + 1, 1)
        if (blk > 0) {
          if (c == "*" && nx == "/") { blk--; i += 2; continue }
          if (c == "/" && nx == "*") { blk++; i += 2; continue }
          i++; continue
        }
        if (str) {
          if (c == "\\") { i += 2; continue }
          if (c == "\"") { str = 0; out = out "\"" }
          i++; continue
        }
        if (raw >= 0) {
          if (c == "\"") {
            for (k = 1; k <= raw && substr(s, i + k, 1) == "#"; k++) {}
            if (k > raw) { out = out "\""; i += 1 + raw; raw = -1; continue }
          }
          i++; continue
        }
        if (c == "/" && nx == "/") break
        if (c == "/" && nx == "*") { blk = 1; i += 2; continue }
        if (c == "\"") { str = 1; out = out "\""; i++; continue }
        pre = (i == 1) ? "" : substr(s, i - 1, 1)
        # `b` and `c` prefix a raw string (`br"…"`, `cr#"…"#`) as they do a plain one.
        if ((c == "b" || c == "c") && nx == "r" && pre !~ /[A-Za-z0-9_]/) { out = out c; i++; continue }
        if (c == "r" && (pre !~ /[A-Za-z0-9_]/ || ((pre == "b" || pre == "c") && (i == 2 || substr(s, i - 2, 1) !~ /[A-Za-z0-9_]/)))) {
          j = i + 1; h = 0
          while (substr(s, j, 1) == "#") { h++; j++ }
          if (substr(s, j, 1) == "\"") { raw = h; out = out "\""; i = j + 1; continue }
        }
        if (c == "\047") {
          if (nx == "\\") {
            j = index(substr(s, i + 3), "\047")
            if (j > 0) { out = out "\047 \047"; i = i + 3 + j; continue }
          } else if (substr(s, i + 2, 1) == "\047") { out = out "\047 \047"; i += 3; continue }
        }
        out = out c; i++
      }
      return out
    }
    BEGIN {
      raw = -1
      # Leading `#[…]` attributes on the same line are skipped; a space may stand before the `(` or `<`.
      decl = "^[[:space:]]*(#\\[[^]]*\\][[:space:]]*)*(pub(\\([^)]*\\))?[[:space:]]+)?((const|async|unsafe|extern[[:space:]]+\"[^\"]*\")[[:space:]]+)*fn[[:space:]]+(" names ")[[:space:]]*[(<]"
      named = "fn[[:space:]]+(" names ")[[:space:]]*[(<]"
    }
    {
      line = clean($0)
      if (!inside && line ~ decl) {
        match(line, named); fname = substr(line, RSTART, RLENGTH)
        sub(/^fn[[:space:]]+/, "", fname); sub(/[[:space:]]*[(<]$/, "", fname)
        inside = 1; opened = 0; depth = 0; gated = 0; wrote = 0; calls = 0
      }
      if (!inside) next
      if (!wrote && line ~ /(^|[^A-Za-z0-9_])if[[:space:]]+!.*ca_generation_oid_open[[:space:]]*\(\)/) gated = 1
      if (line ~ /(^|[^A-Za-z0-9_])(mint_ca_at|write_public|write_private|hard_link|fs::write|fs::rename)[[:space:]]*\(/) wrote = 1
      if (fname == wrapper && line ~ ("(^|[^A-Za-z0-9_])" delegate "[[:space:]]*\\(")) calls = 1
      t = line; o = gsub(/\{/, "", t); t = line; cl = gsub(/\}/, "", t)
      if (o > 0) opened = 1
      depth += o - cl
      # A declaration without a body (`fn NAME(…);`) is a definition with nothing gated.
      if ((opened && depth <= 0) || (!opened && line ~ /;[[:space:]]*$/)) { print fname, gated, wrote, calls; inside = 0 }
    }
    END { if (inside) print fname, gated, wrote, calls }' "$file")
  refuse() {
    echo "::error::check-release-blockers: \`$1\` in $file $2: nothing new ships under a provisional OID (identity-and-lifecycle I2, decision (e))" >&2
    exit 1
  }
  # Fail closed on the wrapper: `tls commit` is the shipped path, and a file without it under a provisional OID is a
  # rename or a move that left this list behind (#818's review, R1). Only the wrapper: a delegate need not exist.
  if ! grep -q "^$WRAPPER " <<<"$records"; then
    refuse "$WRAPPER" "is not defined (renamed or moved?) while the caGeneration OID is provisional — update GATED_WRITERS to name the function that writes the extension"
  fi
  delegate_defs=0
  delegate_gated=1
  while read -r name gated wrote calls; do
    [[ -z "$name" ]] && continue
    if [[ "$name" == "$DELEGATE" ]]; then
      delegate_defs=$((delegate_defs + 1))
      [[ $gated == 1 ]] || delegate_gated=0
    fi
  done <<<"$records"
  while read -r name gated wrote calls; do
    [[ -z "$name" ]] && continue
    [[ $gated == 1 ]] && continue
    if [[ "$name" == "$WRAPPER" && $wrote == 0 && $calls == 1 ]]; then
      if [[ $delegate_defs -gt 0 && $delegate_gated == 1 ]]; then continue; fi
      refuse "$name" "hands to \`$DELEGATE\`, and no definition of \`$DELEGATE\` in the file refuses on \`if !…ca_generation_oid_open()\` before its first mint or write"
    fi
    if [[ "$name" == "$WRAPPER" && $wrote == 0 ]]; then
      refuse "$name" "neither refuses on \`if !…ca_generation_oid_open()\` before its first mint or write nor hands to \`$DELEGATE\`"
    fi
    refuse "$name" "writes the caGeneration extension and does not refuse on \`if !…ca_generation_oid_open()\` before its first mint or write"
  done <<<"$records"
fi
# A NAMED GAP (SR1): agentfacts' routes closed until the companion declares them (see the header).
agentfacts="$root/mycelium-agentfacts/src/http.rs"
if [[ -f "$agentfacts" ]] && ! grep -q 'DeclaredRoutes' "$agentfacts"; then
  msg="release blocked: SR1_AGENTFACTS_UNDECLARED — $agentfacts does not declare its /.well-known/agent-facts* routes (DeclaredRoutes), so they answer 401 on a gateway with a credential model under SR1's default-closed layer (deprecations.md §233); SR1's agentfacts PR declares them and removes this entry"
  if [[ $release == 1 ]]; then
    echo "::error::$msg"
    blocked=1
  else
    echo "check-release-blockers: warning: $msg"
    warned=1
  fi
fi
if [[ $blocked == 1 ]]; then exit 1; fi
if [[ $warned == 1 ]]; then exit 0; fi
echo "check-release-blockers: no blocker"
