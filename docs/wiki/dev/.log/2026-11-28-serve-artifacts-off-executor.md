## [2026-11-28] ingest | `serve_artifacts` reads its source off the executor

Bucket C's sibling of ER25 (which moved the WASM runtime's source read and the path-only activation hook onto the
blocking pool): `mesh_source::serve_artifacts` called `source.fetch`, `held_size` and `held_range` inline in its async
task. **Every synchronous `ArtifactSource` read runs under `spawn_blocking`** — the trait is sync, and its readers
are files, staged blobs and blocking stores. One helper (`off_executor`) wraps all three arms; a read that panics
answers empty, as a miss does. Feature pages unchanged: they say nothing about where the read runs, and remain true.
