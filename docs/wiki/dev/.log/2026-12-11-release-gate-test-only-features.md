## [2026-12-11] ingest | The release gate refuses test-only features and `sim`; two feature-graph holes closed

`scripts/check-release-blockers.sh` (#963) now refuses a test-only or never-shipped feature on every path that refuses
a provisional OID one: a release file (`release.yml`, `docker/Dockerfile.node`, `.cargo/config*`) naming it as a word
outside a comment, and a release `cargo build`, a published crate's default, its docs.rs build, or **any other feature a
published crate offers** reaching it through the workspace feature graph (non-dev dependencies only). Durable rules:

- **A test-only feature is any feature a workspace crate defines named `test-…` or `…-internals`** — derived from the
  manifests, not listed. Today: `mycelium-core`'s `test-support` and `test-frame-filter`; `mycelium`'s `test-util`,
  `test-frame-filter`, `fuzz-internals`, `model-internals`. A test-only feature needs that name shape to be gated.
- **`sim` is off in every shipped build** (`mycelium record` exists only under it) and is refused on the same paths,
  wherever a crate defines it (core, mycelium, wasm-host, effects). A feature that is itself test-only or `sim` may
  reach another (wasm-host's `sim` forwards `mycelium/sim`).
- A dev-dependency may enable one (the root `Cargo.toml` turns `mycelium-core/test-support` on for `mycelium`'s tests).
- **The feature graph (bug family, #963's review S1/S2, both predating the PR and hiding the provisional features
  too):** a dependency key named in several tables is one dependency whose features are the union (the reader had kept
  the last table only); a build's `--features dep/feature` turns `dep` on with its declared features (the reader had
  followed only `feature`). Any new reader of Cargo manifests should treat both shapes the same way.

Still unseen: a non-workspace crate's test-only feature reached through a release feature (`x = ["tokio/test-util"]`)
unless a release file names it.

Pages: `dev/security.md` (the release-rule sentence). Outside the wiki: `RELEASING.md` § 2, the script's header and
self-test, the release workflow's comment on its blocker step, `CHANGELOG.md`.
