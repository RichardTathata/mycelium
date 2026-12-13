## [2026-12-13] ingest | ER37's follow-up: every unit-file section refuses an unknown key; one reviewer rule in wire-check

The two *Not built* items of #975's ER37 closure, one core PR (`unit-file-unknown-keys`; `deprecations.md` §219;
closure table in `docs/plans/external-engineering-review-2026-11-26.md`, "ER37's follow-up").

- **Unknown keys** — `[hosts]`, `FilterDecl` (`[[requirement]]`, a group's `filter`/`requires`, `[schedule.holders]`),
  `ranking`, `[[group]]`, `[[lane]]` deny unknown fields. Three read through strict mirrors instead: `[[presence]]`
  (it flattens `FilterDecl`; `#[serde(from = "PresenceToml")]`), `[[capability]]` (`CapabilityProbeEntry` is also the
  mesh manifest's, read from the `manifest/current` KV record) and `[group.topology_policy]` (`GroupTopologyPolicy` is
  also the node config's `topology_policies`, where a misspelt key still loads — `GossipConfig`'s unknown-key policy is
  a whole-configuration decision, *not built*; `cap-group/` is the fixint codec, keyless; found while enumerating
  readers). **Durable rule:** deny on the
  struct only when the unit file is its sole reader; a struct another node version may have written into KV stays
  lenient, and the unit file reads it through a mirror whose conversion names every field (so a new field fails to
  compile until mirrored).
- **wire-check's D20 rule** — `Resolver::binding_hosts` (a proposal counts only on a host naming `trusted_reviewers`)
  is read by the type-cross, the resolver (new error `unacceptable proposal`, beside `unwired requirement`) and the
  presence floor (which names a proposal it leaves out). After #976's review, an artifact that cannot bind
  (`unacceptable proposal`, `unhostable entry`) is reported only when nothing binds the edge. The co-op fixture's depots now name a reviewer so its proposed-library run stays a bindable proposal.
- Pages touched: `dev/operations.md` (which unit-file tables deny unknown keys, and the rule above). Outside the wiki:
  `docs/features/{unit-files-and-wire-check,presence-bands}.md`, `docs/reference/unit-file.md`,
  `docs/operations/capability-lifecycle.md`, `deprecations.md` §219, `CHANGELOG.md`.
