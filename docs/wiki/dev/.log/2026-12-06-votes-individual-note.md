## [2026-12-06] ingest | #874, phase-2 votes addressed to the proposer: the design note

- New: `docs/design/consensus-votes-individual.md` (proposed, nothing built). It finds that only the phase-2 vote
  (`VoteForValue` and the legacy `VoteWithLocality`) goes at the proposal's scope. Promises, refusals and manifest
  pages already go `Individual` to the proposer. No code other than the proposer reads a phase-2 vote: no learner,
  auditor or takeover path, and the gateway, WASM and SDK doors refuse the kind.
- Correction: `runtime-invariants.md` § *Individual-scope routing* said `Individual` carries "consensus votes". It
  carries phase-1 promises and refusals; the phase-2 vote does not.
- Lesson worth keeping: under `group_aware_forwarding` an `Individual` frame with no direct route floods to **every**
  forwarding target, while a `Group` frame goes to member targets plus three. In a partial mesh, narrowing the scope
  can therefore cost more link sends. Admissions fall to O(g), but sends do not unless the route is direct.
