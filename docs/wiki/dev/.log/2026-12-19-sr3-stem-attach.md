## [2026-12-19] ingest | SR3's B3: the stem attaches before start; the activation guarantees are core-declared

- A guarantee a profile may require must be core-declared: a registered one refuses every node that did not register
  it. So `stem.activation_confined` and `stem.activation_egress` moved into `core_guarantees()`, resolved from an
  `ActivationAssessor` the stem attaches before `start()`; its closures are read when the report is read, so a Seatbelt
  answer that settles late still moves the guarantee and the behaviour together (ER36). Nothing attached reads
  *not_applicable*. The attach slots (`host_policy`, `activation_assessor`) are `OnceLock<Option<_>>`, sealed by
  `start()` before it computes the report, so an attach racing the boundary is refused and counted, not lost.
- **One source for the report and the host:** `WasmHost::host_policy(&[hosts])` reads the host's own deadline, limits,
  threads and WASI grants; the stem builds it from the same `wasm_host_for` its provisioner runs on. A provisioner runs
  only the kinds the attached policy names.
- **The doctor sees what start sees** only when it runs the same attachment: `stem_doctor` is `doctor::run_attached`
  with `attach_before_start`. A doctor without it would read the stem's guarantees *not_applicable* while its start
  refused.
- `Provisioner::new` is fallible (a source break): a host built without a policy under a profile requiring the
  `host.*` ids is refused by name rather than run as a host the report cannot name.

Pages: none changed (the feature pages carry it). Repo: `src/agent/{host_policy,guarantee}.rs`,
`mycelium-wasm-host/src/{stem,host,provisioner,activation_sandbox,activation_egress}.rs`, `bin/mycelium-stem.rs`.
