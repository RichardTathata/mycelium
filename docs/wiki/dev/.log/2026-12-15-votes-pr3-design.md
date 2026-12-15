## [2026-12-15] ingest | #874 PR 3, electorate routes: the design (proposed, not built; revised after review)

- `docs/design/consensus-votes-individual.md` §8 describes the routes.
  - **Trigger.** A voter warms a direct route to a proposer whose `Group` proposal it admits. That happens only while
    `consensus_votes_to_proposer` is on, only for a group of **at most `k`** members, only to a member in this node's
    own view, and only when the proposer is not already in `targets`. A fleet-wide `consensus_electorate` gets no
    routes, since routes there would be `O(N)` fan-in on its leader.
  - **Set and cap.** The routes sit in a papaya map of warm stamps, a sequence rather than a clock, capped at `k`. When the
    set is full, a new route is refused unless an entry is stale (no live writer). Evicting a live route would leave its
    socket open, so route connections would no longer be bounded by `k` (review round 2).
  - **Use.** A route is used only while its writer is connected; otherwise the frame floods.
  - **Warm-up.** It spawns a writer only when no live writer exists, so no `Ping` is sent into a backoff and there is
    no reconnect storm.
  - **Release.** A route goes idle with its writer. The removal is a stamp-checked `compute`, so a concurrent warm
    survives it. Leaving a group has four doors, so no leave hook: idle release covers all of them.
  - **Deprecations.** §227 for the routes; §226 is the dependency.
  - **PR split.** 3a is the mechanism. 3b is the measurement with adversarial cells: TLS, sparse ballots with a short
    idle timeout, a long run with the shuffle, a forced cap, many groups, an undialable proposer, g > k, and
    `Cluster`. Warm-up `Ping`s count as sends.
- **Found (*code*): a direct route replaces the flood.** For a pinned peer, and transiently for one in `targets`, a
  writer in its reconnect backoff drops the frame and nothing floods it (`src/agent/tasks.rs:481`,
  `mycelium-core/src/writer.rs:465`). #864's request fallback goes through the shard to the same writer. The fix is its
  own PR (§226), and PR 3a builds on it. Corrected in `runtime-invariants.md` (the #864 paragraph and the `connect_peer`
  paragraph).
- **Found (*code*): a route is not a forwarding target.** The shard reads `pinned_peers` only for an `Individual`
  frame's own target. Inbound connections are read-only, so a proposer-side dial cannot give a voter a route.
  `group_aware_forwarding = false` floods everything and reads no direct route.
- **Lesson.** A bound stated in a group's size is no bound when the group can be the fleet. Bound by `k`.
