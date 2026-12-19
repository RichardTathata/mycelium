## [2026-12-19] ingest | SR3's B1: the operator's memory cap, and a signed `mem_bytes` that only lowers it

- `[hosts].memory_limit_bytes` (default 256 MiB, `DEFAULT_MEMORY_LIMIT_BYTES`; `0` and above 4 GiB refused) is the cap
  on one hosted wasm instance's memory, held by the host (`WasmHost::with_memory_cap`). An install's limit is
  `instance_memory_limit(mem_bytes)`: the lesser of the signed request and the cap, the cap for `0`. The first instance
  and every replacement after a trap are built by one function (`runtime.rs` `install_state`), so a replacement cannot
  drift back to the default. An entry above the cap is refused at election (`prov.eligible` rev 4, reason
  `memory_cap`), through `ArtifactRuntime::memory_cap`; a blob's `mem_bytes` stays a headroom request.
- **Lesson: a requirement written as a hint becomes a limit.** `self_election_writes_no_scheduler_state_to_the_fleet`
  signed echo with `mem_bytes = 1000`, a headroom hint below one wasm page; once `mem_bytes` became the instance's limit,
  echo could not start. The review caught it from the test list, not the run: a filtered local run had skipped it. Run
  the whole `mycelium-wasm-host` suite when a field's meaning changes.
- Not changed, and now stated: an undeclared wasm entry reserves 0 against headroom but may use up to the cap.

Pages: [security](../security.md) (the memory cap is no longer *not built*). Repo: `src/capability_config.rs`,
`mycelium-wasm-host/src/{host,runtime,provisioner,stem,rules}.rs`, `docs/guide/deprecations.md` §234,
`docs/reference/unit-file.md`, `docs/operations/artifacts.md`, `docs/features/hosted-components.md`.
