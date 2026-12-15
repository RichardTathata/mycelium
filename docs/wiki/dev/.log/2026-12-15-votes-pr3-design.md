## [2026-12-15] ingest | #874 PR 3, electorate routes: the design (proposed, not built)

- `docs/design/consensus-votes-individual.md` §8. A voter warms a direct route to a proposer whose `Group` proposal it
  admits, only while `consensus_votes_to_proposer` is on. The proposer must be a member, in the electorate or the
  `grp/` roster, and in `peers`. Routes live in a papaya set beside `pinned_peers`, are bounded by the resolved `k`, and
  are used only while the writer is **connected**; otherwise the frame floods as before. They are released with the
  writer, and cleared on `leave_group`. `Cluster` and `Groups` proposals get no route. Proposed deprecation §226,
  wire unchanged, no lock row. Split 3a (mechanism) and 3b (measurement at N = 30 and 64, criterion: sends per ballot at
  or below `Group`'s in every cell).
- Found (*code*): **a `connect_peer` pin replaces the flood, not adds to it.** A pinned target gets one direct send
  (`src/agent/tasks.rs:481`). A writer in its reconnect backoff drops what it takes (`mycelium-core/src/writer.rs:465`).
  SWIM death and `evict_links` close the writer but leave the pin. So a pin trades the flood floor for a direct route.
  Recorded in `runtime-invariants.md` beside `connect_peer`.
- Found (*code*): a route is not a forwarding target. The shard reads `pinned_peers` only for an `Individual` frame's
  own target. That is why a bounded route does not undo the seed de-pin, which protects against `O(N)` *forwarding*
  fan-in. Inbound connections are read-only (`handle_connection` writes nothing), so a proposer-side dial cannot give
  a voter a route.
