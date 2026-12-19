## [2026-12-19] ingest | SR9: substrate namespaces closed at eligibility, for every publisher

- **The invariant:** a catalogue line providing a capability in `llm-meta`, `schedule`, `prov-shed`, `artifact` or
  `locality` is never installed, whoever signed it — refused at `Provisioner::eligibility` as `reserved_namespace`,
  counted and traced (`prov.eligible` rev 6). The list is one constant, `SUBSTRATE_NAMESPACES` in
  `src/capability.rs`, beside `reserved_capability_namespace`; a later reserved namespace is added there.
- **Widened in review round 1 (M1):** a line claiming a plumbing mark is refused too — a role the fleet elects
  (`tuple/orders.primary` would be read by the tuple space's election), a provisioning tier, `artifact/librarian`,
  `reason/blob-cache`. The predicate is `is_plumbing_capability`, moved out of the A2A card's
  `is_infrastructure_capability` (which now calls it), so the card and the provisioner read one list. A stem's mesh
  staging skips the same lines (L1): it had pulled every line of a declared kind, regardless of eligibility.
- **Two lists, on purpose:** the install list is wider than the advertise list. The substrate advertises in most of
  these namespaces itself (the librarian's `artifact/librarian`, a stem's `prov-shed` marks, a served model's `llm-meta`
  ad), so the advertise doors keep their narrower check (`schedule`; `llm-meta` at the gateway's client doors; `locality/self` by key shape). Feeding the
  install list to the advertise check would break the librarian and the shed marks.
- **Where the check sits:** eligibility, not `InstallableCatalog::from_kv` — a refusal at load would never reach
  `prov.eligible`, so it would be neither counted nor traced; and not the gateway publish route alone, which is *a* door
  (a peer writes `installable/` through Layer I).
- **SR4's pin flipped in the open:** `a_line_in_a_namespace_closed_only_at_advertise_installs_and_serves_unadvertised` is
  now `a_line_in_a_namespace_closed_at_advertise_is_refused_at_eligibility_and_never_served`.
- Pages: [security](../security.md) (the SR4 paragraph), `docs/features/demand-provisioning.md`,
  `docs/guide/deprecations.md` §235, the plan's SR9 row.
