## [2026-12-12] ingest | ER38 PR B: small fixes in mycelium-reason, mycelium-wasm-host and the fluid_pipeline example

Ten tickets of the engineering review's tier-3 row ER38 (the core half is PR A): R6-07, R9-04, R9-07, R9-11 in
mycelium-reason; R12-07, R13-06, R14-05, R14-06 in mycelium-wasm-host; R11-12, R11-13 in `examples/fluid_pipeline`.
Each Rust fix has a test seen failing first; `deprecations.md` §214.

- Pattern worth keeping (R9-04): `CapFilter` holds **one constraint per attribute** (`BTreeMap::insert`), so a caller
  with a list of constraints must not fold the list into a filter — evaluate each with `CapConstraint::matches`. Core's
  `CapFilter::with` still replaces silently for every Rust caller (documented as a builder; not changed here).
- Pattern (R13-06): "empty reply = miss" conventions cannot carry a zero-byte object; the mesh source asks
  `artifact.size` for the one empty digest. `mycelium-reason/src/blob.rs` has the same convention for
  `reason.blob.fetch` and no size kind — left *not built* (a design choice: answer locally or add a kind).
- Pattern (R14-05): chained `str::replace` over placeholders re-scans inserted text; expand in one pass.
- Example discipline (R11-12): commit the effect, then `ack`/`complete` (`docs/design/contracts-receipts.md`); the
  guide's copy of the worker loop (`docs/guide/07-pipelines.md`) had the same order and is corrected.
- Pages touched: none in the wiki beyond this log; outside it `docs/features/reason-router.md`,
  `docs/features/declared-activation.md`, `docs/features/artifact-library.md`, `docs/guide/07-pipelines.md`,
  `docs/guide/deprecations.md` §214, `CHANGELOG.md`, and the plan's ER38 closure.
