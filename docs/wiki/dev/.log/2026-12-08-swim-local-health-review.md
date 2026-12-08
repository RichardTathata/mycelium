## [2026-12-08] ingest | #936's review: SWIM local health, round 1 (identity-and-lifecycle §9 O15)

- A long stall still promoted a live peer: the prober promoted before it measured its own tick, on the pre-stall
  multiplier. Lateness is now measured first; a late round promotes only past `4·T_s`, after one yield to the read loops.
- Refused frames stamped liveness (a `SignedData` naming a member, signed by another). Stamps moved to each arm's
  accept path (`stamp_alive` in `connection.rs`).
- Decided (Promise Theory): another member's gossiped `Dead` for a member this node heard within its own window is held
  as this node's own suspicion — its writer and lane are its own promises. Every member is now watched, not only
  suspects; stamps are `AtomicU64`s raised with `fetch_max` (no seam read inside a `papaya` closure).
- Late answers count once per timed-out probe (a duplicate or unknown `seq` does not); the local health is a constructor
  argument (`SwimState::with_health`).
- Pages: `architecture/runtime-invariants.md` (the O15 bullet).

Lesson: measure the observer's own lateness before it judges anyone, not after; and a liveness stamp belongs after
every refusal on the read path, not at the decoder.
