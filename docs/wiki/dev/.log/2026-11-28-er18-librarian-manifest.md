## [2026-11-28] ingest | ER18: the librarian's manifest — one source, absence is not withdrawal, settled diffs, swept parts

`bin/mycelium-stem.rs`: the store mirror reads `manifest_store` (the source `spawn_librarian` reconciles to), not the
library store's own manifest (R13-01). `librarian.rs` `sync_once` loads through `ManifestSource::load_manifest_present`
/ `Manifest::load_present`; on `None` with this publisher's rows in the KV it skips and counts — detection, nothing
tombstoned (R13-02). `catalog.rs` `Manifest::diff` reads a repeated key as its last line (R13-05). `http_source.rs`
`DiskStagedSource::open` sweeps `.part-{hex}-{pid}-{seq}` files of another pid (R13-03); one stage directory belongs to
one process, and a second live process that loses its part only fails that stage and retries. The sweep's two `std::fs`
calls are admitted in `docs/design/replay-nondeterminism-inventory.md` and the sim-seams baseline (http_source 4 → 6).
Not tested end to end: the stem binary's mirror wiring (stem binaries are not run here; CI is the evidence).

Pages: `docs/operations/artifacts.md`, `docs/operations/metrics.md`, `docs/features/artifact-library.md`, `CHANGELOG.md`.
