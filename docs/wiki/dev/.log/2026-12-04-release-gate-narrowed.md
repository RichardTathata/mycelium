## [2026-12-04] ingest | The release blocker narrowed: a release build enabling a provisional OID path, not the constant

The maintainer's decision of 2026-12-04 replaced decision (e) (2026-11-15: no tag while a provisional OID constant is
`true`). Durable rule: **a release is blocked when a published artifact enables a provisional OID path** —
`scripts/check-release-blockers.sh` follows each `cargo build` in `release.yml` and `docker/Dockerfile.node` (features
resolved from the workflow's env and the Dockerfile's ARGs) and every published crate's default and docs.rs build
through the workspace's feature graph, and fails in either mode on `provisional-consent-grade`,
`provisional-ca-generation`, `--cfg mycelium_unstable_provisional_oids` or `--all-features`. The two OID constants are
warnings that name them. mycelium-core's `compile_error!` refuses either feature without the cfg
(`scripts/check-provisional-oid-cfg.sh`, CI's Clippy job), because a library's downstream could otherwise turn one on.

Not narrowed: `CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` (I7-S). It gates nothing at run time and is behind neither
feature; consent decisions are refused without `provisional-consent-grade`, but the replay it marks (a tombstoned
`…/issued` re-admitting the same signed body) reaches a service decider's decision in every release build (`tls`), and
row I7-S covers every decider. It still fails `--release` by itself.

CI mechanics worth keeping: the cfg is set at job level (Test, Clippy, Test universe), not per step — cargo 1.96 keys
artifacts by RUSTFLAGS, so a per-step cfg builds the dependency graph twice; RUSTDOCFLAGS too, since the universe's
`--all-features` collects doctests.

Pages: `dev/security.md` (the consent certificate paragraph). Outside the wiki: `RELEASING.md` § 2 and § 8; feature
pages `consent-certificates.md`, `node-identity.md` and `registry.toml`'s exclusion; the plan's I2, I7 (H2) and I7-S
text; `deprecations.md` §185; `CHANGELOG.md`.
