# 2026-12-26 — revocation (signature work, PR 6)

- **One record, two kinds** (`src/agent/revocation_record.rs`): signed by the node's key pair in `identity/revocation`, with both
  certificate records, the kind and the cut-off. `deprecations.md` §277; the decision record is `docs/design/revocation-authority.md` rev 4.
- **A replaced key retires by itself.** Pages that said a rotated key stays valid were wrong from here on: cert-rotation.md §2, the
  `rotation` example, AgentFacts fields.
- **Kept keys split into live and past** (security.md). Found on the way: the member-key map fed both knowledge records and
  mandates, so counting a retired key for the first would have counted it for the second.
- **The journal is bounded by bytes**, with a revocation superseded only once its successor is on disk.
- **The CA's word on a key** (`sys/ca-revocation/`, `src/agent/ca_ended.rs`; decision record §2.2a). Rank cannot help against a thief
  whose key ranks highest, and a key dated ahead by a wrong clock does so on its date. The CA's record needs no rank, and it decides
  which of the ended key's own revocations still stand.
- **Not built:** what a cut-off does to stored values and to audit history (what-is-proven.md names it).
