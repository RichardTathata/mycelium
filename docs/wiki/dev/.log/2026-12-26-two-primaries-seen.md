## [2026-12-26] ingest | two primaries of one tuple-space or blackboard namespace are seen, not merged (#1176)

- **The split is permanent**, in both crates: a primary never looked for another, and `companions.md` called it brief. It
  now looks, logs and counts. Merging is open: renaming items at the winner was tried and is unsound past the size of its
  rename table and across a crash.
- **`two_rings_over_the_same_candidates_do_not_elect_the_same_node` is this fault.** With its print, a failure showed one
  ring with two primaries, each resolving both.
- **A node restarted under its old address dials out at once and is sent nothing** until its peers' reconnect backoff ends
  (5 s by default). `connected_peers()` is the outbound side and does not show it; `cap/` entries restored from the node's
  own log look like a peer's. What counts is a foreign `cap/` write after the candidacy began.
- **A mirror that promoted beside a living primary went on from the same id fence**, and so did two nodes that elected from
  logs of one earlier life; every primary with a past now starts beyond it. An existing fence record carries it, so no log
  format changes.
- **A runbook step is tested by doing it:** *take and ack until empty* destroyed the work it meant to save. The recovery is
  now a test that counts every item (`src/two_primaries_tests.rs`, both crates).
- **A clock ahead hides every advertisement**, so an election and a promotion each saw nobody. Letting a candidate count
  itself was tried and split the namespace for longer than the clock was wrong. Nobody leads until the clocks agree.
- **A node's own old `primary` advertisement kept a mirror from being sent anything**: `mirrors()` leaves out a node that seems
  to be a primary. A node takes back what its earlier life advertised as it starts.
- **A mirror of the other side of a split** has to be restarted (tuple space) to hold what the kept side stored before.
- **A fact in a mirror's log does not show that its sync ran**: a node that asked to sync is replicated to for two
  `cap_refresh` more, so a mirror back within that gets new facts before its sync has retired the completed ones. If the primary
  dies then, the mirror serves a completed fact again (at-least-once; for the redesign). A test waits for `mirror_retired()`.
- Pages: `docs/operations/companions.md`, both feature pages, [companions/tuple-space](../companions/tuple-space.md).
