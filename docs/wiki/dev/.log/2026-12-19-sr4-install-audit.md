## [2026-12-19] ingest | SR4: capability installation audited against five decisions

- **The audit's table** (`docs/plans/external-security-review-2026-12-17.md` §SR4) covers every entry point that
  installs, chooses, verifies, stages, publishes or executes a catalogued artifact, each found by a grep the row names:
  both provisioning passes, the shadow lane, the two runtimes, `WasmHost::provision_for`, the stem's staging and
  re-serving, the gateway publish route, the catalogue reader, activations, the MCP bridge, the provider door.
- **Settled by test, not reading:** a restart re-decides a placed install against the trust list; a list changed in
  process does not (a stem cannot change its list in process); the shadow lane runs under the live lane's fuel, deadline
  and memory, and in the incumbent's KV subtree; demand alone installs nothing where provenance is required, and
  installs an unsigned gossiped line where it is not; a stem with `accept_unsigned` is refused under
  `secure-single-domain` (SR3's `host.install_signed`).
- **The pattern:** a characterisation test pins what the code does, including a gap, so the row that closes the gap
  changes a pinned test in the open; each was seen failing against a planted change before it was kept. None is
  `#[ignore]`d and none asserts a behaviour the code lacks.
- **New, proposed:** SR5 (publisher-to-namespace binding, the operator's promise about its own node, with CR7's rollback
  sequence compared within the bound set; substrate namespaces closed at eligibility), SR6 (shadow state apart), SR7 (a
  narrowed trust list re-decides; distinct from D9, which is a publisher's revocation), SR8 (`provision_for`).
  Already held: CR7 items 1–4, D9, CR4. Wiki: [security](../security.md).
- **Stale:** the owner-signed inventory's `installable/…` row cites pre-SR3 line numbers
  (`provisioner.rs:675`, `stem.rs:518`); its claims still hold. Left for the next `/wiki-lint`.
