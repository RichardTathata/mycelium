## [2026-12-11] ingest | The release gate refuses test-only features

`scripts/check-release-blockers.sh` now refuses a test-only feature on every path that refuses a provisional OID one:
a release file (`release.yml`, `docker/Dockerfile.node`, `.cargo/config*`) naming it as a word outside a comment, and a
release `cargo build`, a published crate's default or its docs.rs build reaching it through the workspace feature graph
(non-dev dependencies only). Durable rule: **a test-only feature is any feature a workspace crate defines named `test-…`
or `…-internals`** — derived from the manifests, not listed, so a new one is covered. Today: `mycelium-core`'s
`test-support` and `test-frame-filter`; `mycelium`'s `test-util`, `test-frame-filter`, `fuzz-internals`,
`model-internals`. A dev-dependency may enable one (the root `Cargo.toml` turns `mycelium-core/test-support` on for
`mycelium`'s tests). `sim` is deliberately not on the list: the node binary's recorded-run path builds with it
(`src/main.rs`). A test-only feature therefore needs that name shape to be gated.

Pages: `dev/security.md` (the release-rule sentence). Outside the wiki: `RELEASING.md` § 2, the script's header and
self-test, the release workflow's comment on its blocker step, `CHANGELOG.md`.
