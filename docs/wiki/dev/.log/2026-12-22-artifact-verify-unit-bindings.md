## [2026-12-22] ingest | `mycelium-artifact verify --unit` reads a node's publisher bindings (#1081)

- **The gap:** since SR5 and #1060, a host refuses `namespace_not_bound` any line whose trusted signer is bound to other
  namespaces or to none, but `verify` checked provenance against `--trusted` only, so it reported `ok` for a library a
  bound node refuses line by line.
- **The principle:** a library makes no promise about any node, so "does this line install" is a question about one
  node's promise: its unit file. `--unit <file>` reads that file through `NodeCapabilityConfig::from_toml_str` (validated
  as a stem validates it) and takes its `[hosts]` trusted publishers, reviewers and bindings. A free-form `--bound`
  list, or `--unit` merged with `--trusted` / `--reviewer`, would describe no real node, so the merge is a usage error
  (exit 2).
- **One rule, not a copy:** the install-time predicate moved from `Provisioner::refused_by_standing` into
  `PublisherStanding::refuses_install` (`catalog.rs`). Both provisioning passes and `verify --unit` read it; the
  reserved-namespace guard is part of it. Whatever the provenance, `verify --unit` first names what every node refuses
  for every publisher, in the order a node reads it: `shadow_name` / `shadow_namespace` (the catalogue's load-time
  refusal; `publish` accepting such a line is #1128), then `reserved_namespace`, then the binding.
- **The binding is read only on a verified line:** `standing` reads the signer field, which is only a claim until
  provenance verifies; a forged line gets the provenance problem alone (tested).
- **Reviewers follow the node:** under `--unit`, an empty `trusted_reviewers` means no proposal loads for real, so an
  accepted proposal the unit does not promote is named. Without `--unit`, an empty `--reviewer` list keeps meaning
  "any reviewer".
- **Built only from a unit:** `UnitTrust`'s fields are private and `#[non_exhaustive]`, so a literal cannot skip the
  validation (an empty trusted list would skip provenance).
- **Not built:** `contested` (a second bound key's line for a held name) is not reported; one unit per run (a second
  `--unit` exits 2); eligibility (`kind_not_declared`, footprint, memory cap) is not read.
- Pages: [security](../security.md) (SR5's paragraph); the artifact-library, signed-catalogue and shadow-acceptance feature
  pages; `docs/operations/artifacts.md`, `capability-lifecycle.md`; the security-review plan's SR5 *not built* cell.
