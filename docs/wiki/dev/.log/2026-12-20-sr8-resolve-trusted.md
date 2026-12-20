## [2026-12-20] ingest | SR8: one chooser that checks before it chooses

- **The invariant:** a choice of catalogue line to install is made among lines already checked. The ranking hints are
  outside the publisher's signature and any member gossips lines, so a chooser that picks first and checks after is
  offered whatever is cheapest — a decoy wins every round and the trusted line is never reached (#736's defect, which
  the presence pass fixed the same way). `InstallableCatalog::resolve_trusted(filter, trusted, reviewers)` filters by
  `verify_provenance` and `is_loadable` (the same two predicates the `Provisioner` reads) and by the name checks a
  provisioner applies for every node (`.shadow` name or namespace, `is_reserved_for_the_substrate`), then ranks as
  `resolve_best` does (one private `cheapest`).
- **Where it differs from a `Provisioner`:** an empty `trusted` chooses nothing (a provisioner with no
  `require_provenance` installs anything); an unaccepted proposal is never chosen (a provisioner has a shadow lane, a
  hand-wired install does not); node-dependent eligibility (runtime for the kind, budget, headroom, memory cap) is not
  read — the chooser has no node.
- **Callers moved:** the operations guide and the coop `catalog` (and its late joiner), `catalog_viz` and
  `mcp_toolgrowth`, through `coop::install::trusted_line` (tested in the coop lib, now run by the coop-smoke job).
  `WasmHost::provision_for` deprecated since 2.44.0 (removed at 3.0.0), a `compile_fail` doctest pins the deprecation.
  `resolve_best` kept, documented as checking nothing; its remaining callers are presence checks and tests.
- **Corrected:** `docs/design/artifact-library.md` said the runtime calls `provision`/`provision_for`; it compiles and
  instantiates itself.
- Pages: [security](../security.md) (the SR4 paragraph), `docs/features/signed-catalogue.md`,
  `docs/operations/artifacts.md`, `docs/guide/deprecations.md` §239, the plan's SR8 row.
