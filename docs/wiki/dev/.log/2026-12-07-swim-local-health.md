## [2026-12-07] ingest | SWIM local health and liveness from traffic (identity-and-lifecycle §9 O15, #868)

- #868's product half. A gateway starved by its own flood read a live provider's SWIM ack late; with two nodes there is
  no relay, so it suspected at once and declared the provider `Dead` 4 s later. `BecameDead` closed the data writer and
  the control lane, and the cancel's lane copies were dropped (`control_lane_dropped`, `connect_failed 0`).
- Built Lifeguard's local health multiplier (inputs: this node's own late ticks and timeouts, late acks,
  self-refutation; not a bare failed probe; cap 3, so at most 4×) and liveness from traffic (a suspect's frames, stamped
  by the read loop, hold it from `Dead` within the stretched window). Left out: local health aware suspicion (needs the
  suspector on the wire, and no confirmers exist in a two-node cluster). The buddy system was already there (#798).
- Eviction unchanged: no lane carve-out, C5 intact, another member's gossiped `Dead` applied.
- Pages: `architecture/runtime-invariants.md` (the SWIM corollaries gain a bullet). Feature page
  `docs/features/failure-detector.md` is new (the detector had none). Plan row: `identity-and-lifecycle.md` §9 O15.

Lesson: a failure detector's evidence includes the observer's own scheduling. Before acting on "no answer", ask whether
this node could have heard one — and measure that directly (its timers' lateness) rather than infer it from failures,
which in a two-node cluster are the same whether the peer or the observer is at fault.
