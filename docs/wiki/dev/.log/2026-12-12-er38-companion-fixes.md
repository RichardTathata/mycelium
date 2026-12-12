## [2026-12-12] ingest | ER38 PR B: small fixes in mycelium-reason, mycelium-wasm-host and the fluid_pipeline example

Ten tickets of the engineering review's tier-3 row ER38 (the core half is PR A): R6-07, R9-04, R9-07, R9-11 in
mycelium-reason; R12-07, R13-06, R14-05, R14-06 in mycelium-wasm-host; R11-12, R11-13 in `examples/fluid_pipeline`.
Each Rust fix has a test seen failing first; `deprecations.md` §214.

- Pattern worth keeping (R9-04): `CapFilter` holds **one constraint per attribute** (`BTreeMap::insert`), so a caller
  with a list of constraints must not fold the list into a filter — evaluate each with `CapConstraint::matches`. Core's
  `CapFilter::with` still replaces silently for every Rust caller (documented as a builder; not changed here).
- Pattern (R13-06): "empty reply = miss" conventions cannot carry a zero-byte object; the mesh source asks
  `artifact.size` for the one empty digest. The precedent: `mycelium-reason/src/blob.rs:542` (`MeshBlobStore::fetch`)
  already answers the empty blob from its address alone. Answering `ArtifactId::of(b"")` locally in `pull_artifact`
  too is a possible optimisation, not taken.
- Pattern (R14-05): chained `str::replace` over placeholders re-scans inserted text; expand in one pass.
- Example discipline (R11-12): commit the effect, then `ack`/`complete` (`docs/design/contracts-receipts.md`); the
  guide's copy of the worker loop (`docs/guide/07-pipelines.md`) had the same order and is corrected, and so did the
  co-op `llm_council` / `llm_council_viz` fan-out (a failed put, then an ack). The example is exercised by CI's
  `afn-smoke` (`ci_smoke.sh both`, pull and push, Postgres unreachable and skipped), which now runs the coordinator
  twice per mode and checks each run counted only its own markers (R11-13; run ids are `[A-Za-z0-9_-]+`, separated by
  `:` so a run id is never another's prefix).
- Pages touched: none in the wiki beyond this log; outside it `docs/features/reason-router.md`,
  `docs/features/declared-activation.md`, `docs/features/artifact-library.md`, `docs/guide/07-pipelines.md`,
  `docs/guide/deprecations.md` §214, `CHANGELOG.md`, `examples/fluid_pipeline/ci_smoke.sh`,
  `examples/coop/src/bin/llm_council{,_viz}.rs`, and the plan's ER38 closure.
