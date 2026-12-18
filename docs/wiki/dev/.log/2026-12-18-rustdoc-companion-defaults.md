## [2026-12-18] ingest | rustdoc gates three companions' default builds; their docs.rs tables

The follow-up to the rustdoc series (#1022–#1034). `mycelium-reason`, `mycelium-guardrails` and `mycelium-effects`
failed `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p <crate>` with default features (9, 3 and 1 errors), every one
a link to an item that exists only under a feature (`serve_model`, `ModelReg`, `DataClassPolicy`, `reason_router`,
`InferenceRouter::call_as`, `check_caller`, `guarded_rpc_serve`, `tuple_consumer`). They are plain code spans naming
the feature, the series' rule for a link the doc build may lack. `make doc-check-companions` and CI's Clippy job run
the three default lines; each crate has a `[package.metadata.docs.rs]` table with its gate's feature set, which
`scripts/check-release-blockers.sh` judges generically (it reads every published crate's table; nothing to enumerate).
Page touched: [testing](../testing/testing.md) (the rustdoc section's "not gated yet" list).
