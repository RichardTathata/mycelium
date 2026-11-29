## [2026-11-28] ingest | ER25: activation and component reads run on the blocking pool

`mycelium-wasm-host/src/runtime.rs`: the blob runtime's path-only hook (`with_activation`) now runs under
`spawn_blocking`, as `with_entry_activation` did; the component runtime's `source.fetch` and `verify_artifact` run in a
`spawn_blocking` before the compile step. Tests drive both on a current-thread runtime with a blocking call that needs
the executor (`needs_the_executor`), so inline execution times out. Not changed (sibling, reported): the mesh source's
serving loop (`mesh_source.rs` `serve_artifacts`) still calls `source.fetch` inline in its task; the blob install's
`create_dir_all`, disk probe and `rename` are short synchronous calls left inline; `WasmHost::provision` is a
synchronous API whose caller chooses the thread.

Pages: `CHANGELOG.md`. The feature pages state no threading promise for hooks; unchanged.
