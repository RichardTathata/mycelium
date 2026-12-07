## [2026-12-06] ingest | The registered IANA PEN 67762: the consent grade and caGeneration OIDs leave the documentation PEN

IANA registered the project's Private Enterprise Number, 67762; the maintainer confirmed the layout on 2026-11-24. The
two certificate extensions keep their sub-arcs: the consent grade `1.3.6.1.4.1.67762.7.1` (was `32473.7.1`),
`caGeneration` `1.3.6.1.4.1.67762.2.1` (was `32473.2.1`). Both `…_IS_PROVISIONAL` constants are `false`, so every
build issues and reads both. Ported onto v2.41.0's narrowed gate (the original commit, 20de632c on `pen-67762`,
predates it), for v2.42.0.

- The registry of sub-arcs, who allocates the next, and "an arc is never reused": `docs/reference/oid-arcs.md`.
- **Durable rule: the retired arcs fail closed in every build**, whatever features are on: a consent certificate under
  `32473.7.1` is no consent identity (named for the door and the fold); a CA with `caGeneration` under `32473.2.1`
  reads `CaGenerationError::Retired`, never 0 — and so does a `ca-commit.pem` successor under it (I2 PR 2b-1's surface,
  new since the original commit). An OID is never re-read under another meaning.
- The gate is kept, not removed: the constants (read by `check-release-blockers.sh`), `consent_grade_oid_open_when`,
  and the test switches, which now close a gate whatever the constant says. The `provisional-*` features stay
  test-only and keep their `--cfg mycelium_unstable_provisional_oids` opt-in (§185): they now open no OID path but
  still expose the gate-closing switches and the consent test signer, which no shipped build should carry. Whether to
  retire them is the maintainer's call; the conservative choice is the default.
- Release blockers left: none. `check-release-blockers.sh --release` over the tree prints `no blocker`, and its
  self-test now reads the tree and requires that, so a constant set `true` again is seen in CI.
- Pages touched: `dev/security.md` (the grade OID paragraph), `dev/owner-signed-records.md` (the consent certificate
  row). Outside the wiki: `deprecations.md` §196 (and supersession notes on §112, §117), the plan's status line (rev
  0.39), the I7 and I2 notes and a §8 row, `what-is-proven.md`, `rbac.md`, the agent guide (`fleet.md`), the
  consent-certificates and node-identity feature pages and the registry, `RELEASING.md`, `CHANGELOG.md`,
  `docs/README.md`, `docs/plans/README.md`, `CLAUDE.md`.
