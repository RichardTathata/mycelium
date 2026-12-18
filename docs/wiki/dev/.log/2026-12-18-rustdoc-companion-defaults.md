## [2026-12-18] ingest | rustdoc gates three companions' default builds; their docs.rs tables

The follow-up to the rustdoc series (#1022–#1034). `mycelium-reason`, `mycelium-guardrails` and `mycelium-effects`
failed `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p <crate>` with default features (9, 3 and 1 errors), every one
a link to an item that exists only under a feature (`serve_model`, `ModelReg`, `DataClassPolicy`, `reason_router`,
`InferenceRouter::call_as`, `check_caller`, `guarded_rpc_serve`, `tuple_consumer`). They are plain code spans naming
the feature, the series' rule for a link the doc build may lack; a feature-conditional link definition with a fallback
would keep the link (testing.md), at the cost of a crate-root link in the default build; not adopted. `make doc-check`, `make doc-check-companions`
and CI's Clippy job run every feature-bearing companion's default build but wasm-host's (tuple-space, wiki and blackboard were already
clean; wasm-host's is not gated, as it compiles wasmtime). The three crates have `[package.metadata.docs.rs]` tables
with their gate's feature sets, which `scripts/check-release-blockers.sh` judges generically (it reads every published
crate's table; nothing to enumerate) — the set docs.rs would build were the crates published (releases are git tags).
Page touched: [testing](../testing/testing.md) (the rustdoc section's "not gated yet" list).
