## [2026-12-13] ingest | A guarantee resolves on whether its promise is kept, not on whether its mechanism is attached

`ae.recorded_before_dispatch` rev 2 (`deprecations.md` §223; PR `guarantee-lenient-not-enforced`). Rev 1 resolved
`Enforced` whenever an evidence journal was attached; under `EvidenceProfile::Lenient` a dispatch whose record could not
be established proceeds without it, so the promise was not kept. Now `Lenient` resolves `NotConfigured`, naming `Strict`.

- **Decision (coordinator, 2026-12-13):** keep the promise's text and change the resolution. The report is the node's
  promise about itself; weakening the text would weaken what a `Strict` node can truthfully promise.
- **Durable rule:** a guarantee's resolver checks the *mode* that keeps the promise, not just the presence of the
  attachment. Every append fsyncs under both profiles; the difference is whether a failed record stops the dispatch.
- **Readers of a resolution** (the grep: `rg -n 'guarantee::report|guarantee::check|resolve_ignoring_role|guarantee_report\(\)|confinement_report\(\)' src mycelium-*/src`):
  `guarantee::report` (`GossipAgent::guarantee_report`, `GET /gateway/guarantees` in `http/govern.rs`, the start log
  block in `lifecycle.rs`), `guarantee::check` (`lifecycle.rs`, start's profile refusal), `resolve_ignoring_role`
  (`confinement_report`, which the doctor prints), the doctor (`doctor.rs`, built from configuration: `[authority]`
  opens `Strict`, so unaffected), `faults.rs` and the companions' tests (all open `Strict`), the provisioner's trace
  stamps (profile and digest only). No SDK parses a guarantee's resolution.
