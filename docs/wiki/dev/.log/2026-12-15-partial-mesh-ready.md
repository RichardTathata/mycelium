## [2026-12-15] ingest | the ping-back answers second-hand senders

`test_individual_consumers_over_random_partial_meshes` failed in CI (run 49610142430, PR #1006) on its dial-graph poll,
which #1002 had turned from a silent fall-through into a 5 s `poll_until`. Reproduced locally at idle, 3 runs in 40,
always the same shape: on a dial edge `x -> y`, `y` listed `x` and `x` did not list `y` (seed 11's `2->0` and `2->1`,
seed 47's `5->3`).

**Cause (product).** With SWIM off, the dialer learns its bootstrap from the bootstrap's ping-back, which the TCP Ping
arm (`mycelium-core/src/connection.rs`) sent only when the sender was new to `peers`. But `peers` also fills from other
nodes' piggybacked `known_peers`: node 4 (dialling 0 and 2) told 0 about 2 before 2's own hello reached 0, so 0 sent no
ping-back and 2 lacked 0 until 0's next health tick, 10 s later. Fix: a connection's first Ping is answered either way
(still at most three Pings per link). Gate: `a_ping_from_a_sender_known_only_second_hand_is_answered`, seen failing
first. Updated: [runtime-invariants](../architecture/runtime-invariants.md) (the cold-start corollaries).

**The other #1002 gates** (`consensus_pair`, the lock and overlay pairs, the capauthz pair, both relay lines) are not
exposed: the pairs have no third node to tell one side about the other, the pairs run SWIM (no TCP Pings), and in each
relay line the dialee can only hear of its dialer through that dialer.

**Lesson.** "New to the peer table" is not "never heard from directly" once the table takes hearsay; a reply owed to a
direct contact keys on the contact, not on the table.
