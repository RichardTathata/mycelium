## [2026-12-08] ingest | #936's review, round 3: SWIM local health, and a C5 hole in the StateRequest arm

- C5: the connection's `StateRequest` arm had no removal check, so a removed member still in `peers` was sent the
  store. Refused by origin now, like the other arms (`architecture/runtime-invariants.md` § the second carve-out names
  all five arms).
- The bound test runs in round time: `prober_round` takes a clock (production: `sim_seam::mono_instant`), so a starved
  runner cannot flake a wall-clock bound.
- `merge_gossip` re-syncs the watch only when an update moves a node into or out of the membership; a frame stamp is
  rewritten only when over 1 ms old.
- `concurrency/lock-order.md` row 12: `SwimState::pending` is `Mutex<Pending>` with the expired-`seq` ring.

Lesson: a door list kept in prose ("the four checks") hid a fifth door with no check. When a rule is stated per arm,
name the arms, so the missing one shows.
