# Releasing Mycelium

The release process is **manual and deliberate** (no `cargo publish` — releases are git tags;
see *Publishing* below). This runbook is the contract; follow it top to bottom.

## 1. Decide the version (SemVer)

- **PATCH** (`x.y.Z`) — backwards-compatible bug fixes only.
- **MINOR** (`x.Y.0`) — backwards-compatible new public API / features. Wire version *may* bump
  as long as `PREV_WIRE_VERSION` still covers the previous release (rolling upgrade holds).
- **MAJOR** (`X.0.0`) — a breaking change to the public API **or** a wire break (a node at the new
  version can no longer talk to the previous release).

Read `CHANGELOG.md` `[Unreleased]`: the *highest* change class there sets the bump.

## 2. Pre-release gate

```bash
make check-full        # clippy feature-matrix + wasm-host clippy + the test suites
```
Must be green. (`make check` is the fast pre-push gate; a *release* runs `check-full`.)

**The release's base images are pinned by digest** (`docker/Dockerfile.node`'s `# syntax=` frontend, `rust:` and
`debian:bookworm-slim`, and the clean-container smoke's `debian:bookworm-slim` in `release.yml`; security-operations
SO3). A pin freezes the base layer, not the packages: both stages `apt-get install` from the archive at build time.
Refresh the digests at each MINOR, in their own commit, with
`docker buildx imagetools inspect <image>:<tag> --format '{{json .Manifest}}'` (the index digest). Refresh `rust:` by
its **full X.Y.Z tag**, the one `rust-toolchain.toml` names (`rust:1.97.0-slim-bookworm`), never the minor tag. `rust:1.97`
moves to each new patch, and rustup then downloads the pinned toolchain over it, so the digest would not cover the
compiler.

```bash
scripts/check-release-blockers.sh --release   # a release build enabling a provisional OID path, a test-only feature or sim; the I7-S constant
```
Must exit 0. **What blocks a release is a published artifact that enables a provisional OID path** (the maintainer's
decision of 2026-12-04, which narrowed decision (e) of 2026-11-15, under which a `true` constant alone refused every
tag): the release workflow's builds (`.github/workflows/release.yml`, `docker/Dockerfile.node`) or a published crate's
default features or docs.rs build turning on `provisional-consent-grade`, `provisional-ca-generation`, `--all-features`
or `--cfg mycelium_unstable_provisional_oids`, followed through every workspace crate's features. In those two files, any line that names `cargo` or `cross`, or
starts a command with a `$` expansion, must be a plain `cargo build` the check reads in full (one `--features`, no
subshell, substitution, pipe or `${…:-…}`), or it is refused by name; a build run through a program with another name
(`make`, a script) is not seen. That is an error in
either mode, so a pull request that adds one is red in CI before a tag exists. mycelium-core refuses to compile either
feature without that cfg (`scripts/check-provisional-oid-cfg.sh`), so a downstream crate cannot turn one on by accident
either.

**Test-only and never-shipped features are refused the same way** (2026-12-11): every feature a workspace crate
defines named `test-…` or `…-internals` — today `mycelium-core`'s `test-support` and `test-frame-filter`, and
`mycelium`'s `test-util`, `test-frame-filter`, `fuzz-internals` and `model-internals` — and `sim` wherever a crate
defines it (off in every shipped build: `mycelium record` exists only under it), on the same paths: named in a release
file outside a comment, or reached through the feature graph by a release build, a published crate's default, its
docs.rs build, or any other feature a published crate offers (unless that feature is itself one of them, as a `sim`
forwarding `sim` is). **That exemption is wider than its example** (#963's review, finding G, confirmed by a plant): a
published feature that is itself forbidden is not followed at all — a `test-…`, `…-internals` or `sim` feature of
whichever workspace crate defines it, and a provisional-OID feature of the crates that own those (`OWNERS`: `mycelium`,
`mycelium-core`) — so it may reach *any* other forbidden feature, not only its namesake in a dependency; a published
crate could define `sim = ["mycelium/test-util"]` and `--release` passes. No release build can enable such a feature, since
each is refused on the paths above, so the exposure is a downstream build that deliberately turns on a never-shipped
feature. Not tightened (the tightening would exempt a forbidden feature only where it reaches the same name in a
dependency): `scripts/check-release-blockers.sh`, the published-feature loop's skip (`FORBIDDEN_FEATURES`, and
`PROV` under `OWNERS`). The graph unions a dependency's features across every table that names it (`[dependencies]`,
`[build-dependencies]`, each target table) and reads a build's `--features dep/feature` as `[features]` does, with
the dependency's declared features. A dev-dependency may enable one (the root `Cargo.toml` turns
`mycelium-core/test-support` on for `mycelium`'s tests), since the graph does not follow dev-dependencies. Not seen: a
non-workspace crate's test-only feature reached through a release feature (`x = ["tokio/test-util"]`), unless a
release file names it, and a test-only feature named otherwise.

The two OID constants, `CONSENT_GRADE_OID_IS_PROVISIONAL` (identity-and-lifecycle I7) and
`CA_GENERATION_OID_IS_PROVISIONAL` (I2) in `mycelium-core/src/tls.rs`, are **`false`**: the registered IANA Private
Enterprise Number arc arrived, 67762, and both OIDs moved to it (`1.3.6.1.4.1.67762.7.1`, `1.3.6.1.4.1.67762.2.1`;
the sub-arc registry is `docs/reference/oid-arcs.md`; `deprecations.md` §196), with their goldens
(`the_grade_extensions_oid_and_each_grades_der_are_pinned`, `the_registered_ca_generation_oid_and_its_encoding_are_pinned`).
Every build issues and reads both, and refuses the retired documentation-PEN arcs by name. A constant set `true` again
— or a new OID put behind the same gate — would be reported as a **warning that names it**. The two features stay
test-only switches and a release build enabling either is still refused (kept as the conservative choice; the
maintainer's to revisit). `scripts/check-release-blockers.sh --self-test` reads the tree and requires `--release` to
report no blocker.

**A blocker by itself while `true`:** `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN`, in the same file, is behind
neither feature (the maintainer's decision of 2026-11-18; identity-and-lifecycle row I7-S, covering every decider's
signed grant decision, which reaches a service decider in every release build). I7-S's first PR made a decision name
what its decider saw, so it can no longer be moved to another call; its second PR, the addressed node's own journal of
the answers it gave, closed the replay and set it `false`. `--release` fails while it is `true`. The release workflow's
`version` job runs the same check on the tag push and refuses the release by name.

## 2b. CI on the branch you are releasing **from**

```bash
gh run list --branch main --limit 5          # the most recent push run must be green
```

**`make check-full` green is not the same as `main` green, and neither is a green PR.** Some jobs
run only on `push` — the **fuzz** job is `main`-only by design (it is time-boxed and slow), so a PR
can show every check passing while the very same commit fails on `main` minutes later.

That is not hypothetical: **v2.11.0 was tagged on a `main` whose fuzz job had already failed**, and
the failure was a real defect in the `/a2a` credential parser that §12.6's own target had found
(`CHANGELOG.md`, 2.11.1). `check-full` was green, the wire gate was green, the PR was green — and
none of them ran the job that mattered. Look at the branch, not at what fed it.

If the latest `main` run is still in progress, **wait for it**. A release is the one place where
"probably fine" costs a tag that cannot be honestly rewritten.

## 3. Rolling-upgrade check (wire compatibility)

The claim every release makes — *"backwards-compatible rolling upgrade"* — is backed by a
**deterministic gate**; run it every release:

```bash
# Two commands, not one: `cargo test` takes a SINGLE filter, so the old one-liner
# (`cargo test -p mycelium-core rolling prev_wire_version`) errored with
# "unexpected argument" and had never run — found cutting 2.10.0.
cargo test -p mycelium-core rolling             # 3 rolling_upgrade_* tests
cargo test -p mycelium-core prev_wire_version   # 2 prev_wire_version_* / read_frame tests
```
Expect **3** and **2**. If either prints `0 passed`, the filter has drifted from the test names —
list them with `-- --list` before trusting a green run.
These prove, against real `PREV_WIRE_VERSION`-encoded bytes: `read_frame` accepts both versions
within the window (and rejects older), a `PREV`-version KV write **decodes and converges** into a
current store, forwarding **re-encodes at `WIRE_VERSION`**, and the v(prev)↔v(cur) KV round-trip is
lossless. (`mycelium-core/src/framing.rs` `tests`.)

**If you bumped `WIRE_VERSION`,** also do the live two-binary check (the deterministic gate covers
the codec/apply boundary; this covers real TCP + gossip + anti-entropy end-to-end):

```bash
PREV=<last-commit-at-the-previous-wire-version>          # e.g. the parent of the WIRE_VERSION-bump commit
git worktree add /tmp/myc-prev "$PREV"
( cd /tmp/myc-prev && CARGO_TARGET_DIR=/tmp/myc-prev-target cargo build --bin mycelium )
cargo build --bin mycelium
# Node A = previous wire, node B = current, peered:
/tmp/myc-prev-target/debug/mycelium --port 8091 &                                   # A (prev)
target/debug/mycelium --port 8092 --http-port 9092 --peers 127.0.0.1:8091 &         # B (cur)
# Write on A (its stdin REPL: `set k v`), then confirm it converged on B
# (B's gateway: curl 'http://127.0.0.1:9092/gateway/kv?key=k', or B's node log).
# Then reverse. Tear the nodes down; `git worktree remove /tmp/myc-prev`.
```
> Note: a *much older* previous binary may predate the HTTP gateway (`--http-port`) — read that
> node via its stdout/logs or the interactive REPL. This live check is a **manual** pre-release
> step, not CI: it builds an old commit (which can drift) and drives an interactive REPL — the
> deterministic gate above is the automated regression guard.

## 4. Bump versions

Bump every workspace crate currently on the shared train (2.x) — **not** the independently-versioned
companions (`mycelium-reason`, `mycelium-guardrails` on their own `0.x` track).

**Derive the list, never hard-code it.** This step used to name seven crates explicitly; the v3 axis
added `mycelium-commitment`, `mycelium-effects` and `mycelium-sim`, and the hard-coded loop would
have left all three on the old version while the `expect 7` check passed — a green release step that
had stopped covering what it named (found cutting 2.10.0). Ask the tree instead:

```bash
OLD=2.9.1; NEW=2.10.0
# every crate on the shared train, derived
mapfile -t TRAIN < <(grep -rln "^version = \"$OLD\"" --include=Cargo.toml . | grep -v '^./target')
printf '%s\n' "${TRAIN[@]}"                      # eyeball it: 10 at 2.10.0
for f in "${TRAIN[@]}"; do
  perl -i -pe "s/^version = \"$OLD\"/version = \"$NEW\"/" "$f"
done
cargo metadata --format-version 1 >/dev/null     # refresh Cargo.lock
# Count only OUR crates. A bare `grep -c "version = \"$NEW\"" Cargo.lock` counts every package at
# that version, including third-party ones: at 2.12.0 `ipnet` is also 2.12.0, so the naive check
# reported 11 for 10 crates and looked like a double-count. It happened not to collide at 2.10.0 or
# 2.11.x, which is exactly how a check like this survives to mislead someone later.
grep -B3 "version = \"$NEW\"" Cargo.lock | grep -c '^name = "mycelium'   # expect ${#TRAIN[@]}
```
Then verify nothing is left behind — a remaining hit is an inter-crate dep spec that must move too:

```bash
grep -rn "\"$OLD\"" --include=Cargo.toml . | grep -v '^./target'   # expect no output
```

## 5. CHANGELOG

Cut `## [Unreleased]` → `## [NEW] — YYYY-MM-DD` (note wire version + whether it changed), consolidate
duplicate `### Added` blocks, and open a fresh empty `## [Unreleased]` at the top.

## 5b. Plan rows close on evidence

Every delivery-table row this release marks **merged** (in the plan it delivers) quotes each of its
promises beside the code or test that delivers it, and says *not built* for any it does not. Read each
row against the merged diff — not against the PR description — and have someone who did not write the PR
check it ([verification policy](docs/wiki/dev/testing/verification-policy.md), rule 2). A row that cannot
pass this is corrected before the tag, not after: A3 was released in 2.24.0 marked merged with its history
source unbuilt, and S5 with half its promise, and both were found only by an audit two releases later.

## 6. Update the version-state anchors

`ROADMAP.md` (Status line) · `docs/wiki/wiki.md` (Version state) · `docs/wiki/dev/history.md`
(a dated release section) · `CLAUDE.md` (**replace** the *Current release* paragraph with this release's — never append: earlier releases
live in `CHANGELOG.md` and `dev/history.md`, and the file loads into every session — **and** update the *Active work*
list for the plan being released — v2.21.0 moved the line and left the paragraph saying its four items were open; wiki-lint
2026-10-03) · `docs/plans/README.md` (the released plan's entry: its *Next:* sentence) · **`docs/guide/building-on-mycelium.md`
(the install snippet's `tag = "…"` pins), `docs/guide/installation.md` (`MYCELIUM_RELEASE_TAG`) and `docs/guide/tutorials/07-the-first-hour.md` (`TAG=`)** — an integrator copies that block, and it was one release
behind within hours of v2.15.1 because nothing in this step named it; wiki-lint 2026-09-26). Keep
the *wire version* claim honest (state whether it changed — a wrong wire-compat note misleads
upgraders). **Also:** `docs/operations/what-is-proven.md` (re-date the header and the gap table's *State on* header; replace every
`Unreleased` on the page with the version being cut; move any line whose
gate now runs in CI from the third table to the first, and add a row for anything new that is
claimed but not gated) · the GitHub description — the hero sentence and the one description's first sentence, set at v2.37.0 and re-set only when `docs/positioning.md` changes (the full sentence from `sed -n '/<!-- sentence -->/{n;p;}' docs/positioning.md` is 324 characters, under GitHub's 350, but the hero is what the page leads with)
and the two `Cargo.toml` `description` fields, which `scripts/check-positioning.sh` cannot gate
because they live outside the doors it reads. **The published artefacts** need no anchor: the Release workflow (§ 7)
names them by the tag, and `docs/guide/installation.md`'s download block reads `MYCELIUM_RELEASE_TAG`, already in this
list.

**The reader pages gain no version history at a release** (`CLAUDE.md` § Reader pages carry no history). What changed
in this release, its upgrade notes and *Check:* lines, and its security fixes go in its `CHANGELOG.md` entry. A reader
page changes at a release only where the release changes what is true now: the install pins above (in code blocks, so
the lint does not read them), a *Scheduled change* box whose refusal this release enforces (the box goes; the page
states the refusal), and a compatibility requirement that moves. **A release does not swap `(unreleased; §NNN)` for a
version on a reader page:** the CHANGELOG entry carries the version. Where a release meets a stamp on a reader line —
`(unreleased; …)`, `(2.41.0; …)`, an issue number, a `§` ref — it removes the stamp rather than replacing it, because
the lint reads an edited line whole. `what-is-proven.md` is the evidence record, exempt
from the lint, and is re-dated above. No "in this release", "since 2.x" or "previously" text is added;
`python3 scripts/check-no-history.py --base <the previous tag>` reads what the release branch added to the reader
pages, and fails on it, including on the old history of every line the release edits.

## 6b. Docs housekeeping (every major and minor release)

From 3.1 on, every major and minor release runs these five checks before the tag, on the release candidate's commit (a
minor uses a Release dry run's artifacts, or a candidate where it ships release artifacts). A patch release runs only
the per-PR checks (`make check` and CI).

1. **A fresh-reader run** of the whole journey: an agent with no prior context runs each command literally and records
   every place it got stuck as a defect against the page. Each defect is fixed or stated before the tag, and the
   transcript is kept with the release's evidence.
2. **The capability-map check:** `scripts/check-capabilities.py` and the example-page gate's coverage check are green,
   and every capability added since the last release (a registry feature, an HTTP route, an SDK verb, a CLI subcommand,
   a Cargo feature) is carried by an example page or a stated fallback. If one is missing, the release waits.
3. **A full history sweep:** `python3 scripts/check-no-history.py --all` reports zero strict and zero held report-only
   findings over the coverage map's scope; each allowance it lists is re-read and still justified; and the release's
   upgrade notes are only in its CHANGELOG entry.
4. **The three-width visual check:** the screenshot pass is green at 360, 768 and 1280 CSS px in light and dark, and a
   person looks at its artifact for the pages the release changed.
5. **A story check:** the journey still reads in order with the release's new and changed examples in their chapters;
   the chapter pages, Start here and the four hubs name them; nothing new is reachable only from Features A–Z.

**Not built yet, each added by the docs refresh:** the journey chapters, Start here, the four hubs and Features A–Z (items
1 and 5); release-candidate support for a minor (the run's commit); `scripts/check-capabilities.py` and the example-page
gate, `scripts/check-example-pages.py` (item 2); the coverage map, `docs/coverage-map.toml` with
`scripts/check-coverage-map.py` (item 3: until it lands the sweep covers `kind()` in the script, which does not read
library rustdoc); and the screenshot pass (item 4). Until each lands, its item runs by hand against the current pages,
and the release notes say which items ran by hand.

## 7. Commit, tag, push

```bash
git add -u && git add <each new file by path>    # never -A: another session's uncommitted files ship with it
git commit -m "release: vNEW"
git tag -a vNEW -m "vNEW — YYYY-MM-DD ..."      # annotated; summarize the highlights + wire status
git push origin main && git push origin vNEW     # the v* tag alone, before any companion tag
git push origin <companion-tag> …                # then the companions' tags, in a separate push
```

**Push the `v*` tag on its own.** GitHub creates no push event when more than three tags are pushed at once, so a
`git push --tags` (or one push naming the release tag beside the companions') starts no workflow, and nothing fails to
say so: v2.38.0's six tags went in one push and the Release did not run. If that happens, push the tag again on its
own: `git push origin :refs/tags/vNEW && git push origin vNEW` (both need the admin role, below). A
`gh workflow run release.yml --ref vNEW` does **not** publish: since #827's review (F1) a dispatch is a dry run on any
ref, a tag included, and only a push of the tag publishes.

The tag must be **annotated** (`-a`): the Release workflow fetches the tag object and refuses a lightweight one after
every build has run. If that happens, `git tag -d vNEW && git tag -a vNEW -m "…" && git push --force origin vNEW`
re-triggers the workflow on the corrected ref.

**Pushing the tag starts `.github/workflows/release.yml`** (adopter-surface X0). It refuses a tag whose version differs
from `Cargo.toml`'s (step 4 before step 7), builds the three binaries for Linux x86_64 and aarch64 and macOS aarch64,
smokes each Linux tarball in a clean container with no toolchain (`mycelium --version` must print the tag's version),
**attests each tarball, `SHA256SUMS`, the image index and both per-architecture images** (GitHub artifact attestations:
Sigstore keyless, SLSA v1 provenance, in the public Rekor log; security-operations SO3) and **verifies every
attestation before it attaches anything or moves `latest`**, attaches the tarballs, `SHA256SUMS` and the Sigstore
bundles to the tag's Release — **creating the Release from the annotated tag's message if step 8 has not run yet** —
and tags `ghcr.io/richardtathata/mycelium:NEW` (the image tag has no `v`), then `:latest` (only for the highest
version, below), each by digest once the image verifies (the index first sits under a staging tag, `sha-<commit>`). It publishes only from a **push** of the
tag, on a commit of `main` or a `release-*` branch; a `workflow_dispatch` is always a dry run, on any ref.

**Who may push a `v*` tag:** the repository's tag ruleset `release-tags` (active since 2026-11-22) restricts creating, updating and deleting `refs/tags/v*` and `refs/tags/*-v*` to the admin role (security-operations SO3, #827's review F6), so a writer without that role cannot
create or re-point a release tag. The workflow's own checks — the tag's commit on `main` or a `release-*` branch, and
the tag still at the commit the run built — stay as defence in depth. Pushing a release tag therefore needs the admin
role; a re-pointed tag (`git push --force origin vNEW`, above) is an update and needs it too.
Watch it:
`gh run watch "$(gh run list --workflow release.yml --event push --limit 1 --json databaseId --jq '.[0].databaseId')"`
(`--event push`: the workflow also dry-runs on pull requests, and `--limit 1` without it returns one of those). A red
run means no artefacts and no image for this tag. A re-run builds the run's own commit, so a fix to the code or the
workflow needs the tag re-pointed and a new run (above); for anything else, **re-run failed jobs**: that re-runs the
failed job and every job after it (`bundle`, `publish`), keeps the builds that finished, and uploads with `--clobber`
(v2.43.0, one Linux arch failed: run 49425915067, attempt 2, attached all eight assets). Re-run all jobs only when
something outside the commit changed what a finished build produced (a runner image, an upstream package); it rebuilds
binaries that are not reproducible. A full re-run attests the rebuilt files again; an earlier run's
attestation stays in the transparency log and names a digest no longer attached, which is harmless. **A red
verification step** (`Verify each file's attestation`, `Verify each image's attestation`) means nothing was attached
and `latest` did not move; do not attach by hand — see § 8, *If verification fails*. **A job cancelled at its
`timeout-minutes`** (each job states one, 10 to 90 minutes; the slowest builds seen took 39 on macOS, 20 on Linux) is a
stalled runner more often than a slow build — v2.43.0's Linux aarch64 build hung in `apt-get` for GitHub's 6-hour
default before the limits existed. Read its log for where it stopped, then **re-run failed jobs**: that re-runs the
timed-out job and every job after it (`bundle`, `publish`) and keeps the builds that finished, which is how v2.43.0 was
recovered (run 49425915067, attempt 2; all eight assets attached). Do not re-run all jobs when only `publish` timed out:
it would rebuild binaries that are not reproducible, replace the public tarballs (`--clobber`) and move `:VERSION` to a
new digest. A limit is raised in the open, with the run that needed it, never to get a run green. The limits bound a
job once a runner has started it, not the wait for a runner (GitHub's own 24-hour queue limit still applies).

**`latest` moves only for the highest version** (the maintainer's decision, 2026-11-22). `publish` asks
`scripts/release-is-latest.py` whether `vNEW` is the highest `vX.Y.Z` tag on the remote, compared as numbers (2.10.0
is above 2.9.0). If it is, the Release is created with `--latest` and the image's `:latest` moves to it, as before. If
it is not — a patch cut from an older line after a newer MINOR, such as 2.40.2 after 2.41.0 — the Release is created
with `--latest=false`, `:latest` stays on the newer line, and the `Move latest` step says so in a notice. Pre-release
tags (`vX.Y.Z-…`) are not a convention here and never count, and a pre-release version never moves `latest`; the
companions' `<name>-vX.Y.Z` tags are ignored. A listing that does not hold `vNEW` itself fails the step, before the
Release, rather than reading as "nothing is higher"; the `Move latest` step asks the remote again just before it
moves, so a higher tag pushed during the run leaves `latest` to that tag's own run. **A `v*` tag refused or failed
before its Release must be deleted (`git push origin :refs/tags/vNEW`) or re-run to success:** the answer reads the
tags, not the Releases, so a higher tag left on the remote with no Release keeps `latest` from moving to every later
release below it.

## 8. Publish the GitHub Release

**Not while a release blocker stands.** Run `scripts/check-release-blockers.sh --release` first; while it fails (§ 2:
a release build that enables a provisional OID path, or `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `true`,
I7-S — `false` since I7-S's second PR), do not publish by hand with `gh release create` — the release workflow's `version` job
refuses such a tag, and a hand-run publish would go around that refusal. The two OID constants
(`CONSENT_GRADE_OID_IS_PROVISIONAL`, I7; `CA_GENERATION_OID_IS_PROVISIONAL`, I2) would be warnings, not blockers, since
2026-12-04, and are `false` since the registered PEN 67762 (§196).

A tag is not an announcement. The Releases page is what a reader who watches releases rather than
commits actually sees, and **it silently stopped being updated after v2.4.4** — so from 2026-09-12
to 2026-09-23 the page said *"Latest: v2.4.4"* while eleven tags shipped behind it, **four of them
carrying security fixes**. Nobody noticed because nothing fails when this step is skipped; the tag
is there, CI is green, and only the page is wrong. Backfilled 2026-09-23.

```bash
NEW=2.13.0
title=$(git tag -l --format='%(contents:subject)' "v$NEW")
git tag -l --format='%(contents:body)' "v$NEW" > /tmp/notes.md
latest=$(git ls-remote --tags origin 'refs/tags/v*' | scripts/release-is-latest.py "$NEW")   # true only for the highest vX.Y.Z
gh release create "v$NEW" --title "$title" --notes-file /tmp/notes.md --verify-tag --latest="$latest"
```

`--latest` follows the same rule as the workflow (§ 7, *`latest` moves only for the highest version*): a patch to an
older line is created with `--latest=false`, so the page keeps naming the newer line.

The **annotated tag message is the release body** — it was written for this, at the moment the
release was cut, and re-summarising it later produces a second account that can drift from the
first. Since X0 the workflow creates the Release itself when this step has not, from the same tag message, so
running this step after the workflow answers *release already exists*; then this step is only the check that the
assets are attached: `gh release view vNEW --json assets --jq '.assets[].name'` must list three tarballs,
`SHA256SUMS`, `mycelium-NEW.sigstore.json` and the three `mycelium-NEW-image-{amd64,arm64,index}.sigstore.json`. **The image's visibility:** a package created by a workflow's `GITHUB_TOKEN` inherits the visibility and
permissions model of the repository the workflow runs in (GitHub's *Publishing and installing a package with GitHub
Actions*), so the package created on v2.37.0's push is public, as this repository is; the image's
`org.opencontainers.image.source` label links it to the repository but, per the same documentation, carries
permissions and not visibility. The once-feared "private until an owner opens it" did not apply. Check it rather than assume it: from a logged-out shell,
`docker manifest inspect ghcr.io/richardtathata/mycelium:NEW` must list `linux/amd64` and `linux/arm64`; if it is
denied, open the package's settings on GitHub and set it public. **Also check the Release's title and body are the
tag's:** `gh release view vNEW --json name --jq .name` must print the tag's subject, not the squash commit's — the
first run got the commit's because the checkout peeled the tag, since fixed by fetching the tag object. `--verify-tag` refuses if the tag is not on the remote, which catches the "tagged but never
pushed" mistake.

**Check the provenance as an operator would** (security-operations SO3), from a shell that has not used this
repository's credentials — `gh` needs to be logged in to some account to query the attestations API, but no
permission on the repository:

```bash
NEW=2.41.0; REPO=RichardTathata/mycelium; IMAGE=ghcr.io/richardtathata/mycelium
gh release download "v$NEW" --repo "$REPO" --pattern "mycelium-$NEW-linux-x86_64.tar.gz" --pattern SHA256SUMS \
  --pattern "mycelium-$NEW.sigstore.json" --pattern "mycelium-$NEW-image-index.sigstore.json"
sha256sum -c --ignore-missing SHA256SUMS
ID="https://github.com/$REPO/.github/workflows/release.yml@refs/tags/v$NEW"   # the exact signer: workflow and tag
gh attestation verify "mycelium-$NEW-linux-x86_64.tar.gz" --repo "$REPO" --cert-identity "$ID" --deny-self-hosted-runners
gh attestation verify SHA256SUMS --repo "$REPO" --cert-identity "$ID" --deny-self-hosted-runners
gh attestation verify "oci://$IMAGE:$NEW" --repo "$REPO" --cert-identity "$ID" --deny-self-hosted-runners
# Offline, from the bundles the Release carries (fetch the trusted root once, online):
gh attestation trusted-root > trusted_root.jsonl
gh attestation verify "mycelium-$NEW-linux-x86_64.tar.gz" --repo "$REPO" --cert-identity "$ID" --deny-self-hosted-runners \
  --bundle "mycelium-$NEW.sigstore.json" --custom-trusted-root trusted_root.jsonl
# Optionally, the commit too: --source-digest "$(git rev-parse "v$NEW^{commit}")" in a clone.
```

Each must print a verified result naming `release.yml@refs/tags/vNEW`. **Use `--cert-identity`, not
`--signer-workflow`:** gh reads `--signer-workflow` as an unanchored prefix regex, so `…/workflows/rel` passes it, and
`--repo` alone admits any workflow in the repository (#827's review, F3, reproduced on a real bundle). The exact
identity names the workflow file and the tag in one string, which is what refuses a dry run's attestation (it names
`refs/pull/N/merge` or a branch; a dispatch on a tag attests nothing, so an identity naming a tag comes only from
that tag's push) and any other workflow. **Without `gh`**, cosign (v3) checks the same
bundle against the public-good Sigstore root:

```bash
cosign verify-blob-attestation --bundle "mycelium-$NEW.sigstore.json" --type https://slsa.dev/provenance/v1 \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity "https://github.com/$REPO/.github/workflows/release.yml@refs/tags/v$NEW" \
  "mycelium-$NEW-linux-x86_64.tar.gz"
# The image, by digest, from its attached bundle (the digest without its sha256: prefix):
digest=$(docker buildx imagetools inspect "$IMAGE:$NEW" --format '{{json .Manifest}}' | jq -r .digest)
cosign verify-blob-attestation --bundle "mycelium-$NEW-image-index.sigstore.json" --type https://slsa.dev/provenance/v1 \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity "https://github.com/$REPO/.github/workflows/release.yml@refs/tags/v$NEW" \
  --digest "${digest#sha256:}" --digestAlg sha256
```

`cosign verify-attestation --type slsaprovenance1 --certificate-oidc-issuer … --certificate-identity … "$IMAGE@$digest"`
reads the attestation from the registry instead; the two `verify-blob-attestation` forms are the ones checked
against a real GitHub bundle when SO3 was written (2026-11-22, cosign v3.1.4). A security release's first paragraph
may cite the `gh attestation verify` line as the reader's check.

**If verification fails.** In the workflow, a failed verification stops the run before anything is attached and
before `:NEW` or `latest` is set; the image index exists only under its staging tag, `sha-<commit>` (it must be in the
registry before its attestation can be pushed beside it), which no document tells anyone to pull. Do not attach
assets by hand or move `latest` by hand: an unverified asset on the Releases page is exactly what this step exists to
prevent. Read the step's log — it names the file and the pin that failed. A transient Sigstore, Rekor or GitHub API
error — at the verify step or at an `actions/attest` step (SO3's own dry run met `InternalError: error fetching tlog
entry - (404) Not Found` once, gone on the re-run; upstream, the same message was a Rekor outage) — is fixed by
**re-running failed jobs** (§ 7); a failure that persists is a release blocker: delete the `sha-<commit>` staging tag
(the package's settings on GitHub), leave the Release without assets, and open an issue. **A `sha-<commit>` tag left
by a failed verification names an unverified image.** Delete it once the run is not going to be re-run (a re-run
pushes it again); never pull it, and never promote it — do not tag it `:NEW` or `:latest`, by hand or by copying its
digest — since the whole point of the staging tag is that nothing reads the image before its attestation verifies. **After publishing**, an operator's verification that fails on an attached asset — or a verified result naming
any ref other than `refs/tags/vNEW`, or any workflow other than `release.yml` — is a security incident: take the
asset down (`gh release delete-asset vNEW <name>`), move `latest` back to the previous verified tag, and follow
[`SECURITY.md`](SECURITY.md).

> **`--notes-from-tag` is silently incompatible with `--repo`.** Together they print a usage error
> and exit 1 — and in a `for` loop over tags that reads as *no output*, which looks exactly like
> success. Either run from inside the repository (as above) or write the notes to a file. Found
> while backfilling, by checking the Releases page rather than the loop's exit status.

**A security release also needs the check an operator can run**, in the first paragraph of the body
rather than the notes' middle — for v2.13.0, *"an unauthenticated `GET /gateway/kv/keys` answers 200
today and 401 after this release"*. Someone deciding whether they are affected should not have to
read a changelog to find out.

## Publishing

Releases are **git tags only** — the crates are not published to crates.io (`cargo publish` is
irreversible and the crates are not currently intended to be public). If that changes, publish in
dependency order (`mycelium-core` first, then `mycelium`, then companions), each needing a
`CARGO_REGISTRY_TOKEN` — a separate, deliberate decision.
