## [2026-12-12] ingest | #960's floor test: the second Cluster signal shed by the first's quorum evidence

`a_signal_within_this_nodes_ttl_is_relayed_as_before_and_not_counted` (added by #966) failed in CI on #969 with only
96_014 delivered. Root cause: the first Cluster signal's delivery leaves itself in the subscriber's queue (fill 1/256)
and writes `sys/quorum/ttl960/…` evidence, gossiped onto the test's 64-slot shard (fill 1/64), so the second Cluster
signal's shed roll admitted it with probability 63/64 — 20 failures in 1,000 local runs. Not #967: its shared helpers
gossip the evidence exactly as the inlined code before it did. Not a product bug: the evidence is a real queued frame,
and shedding by outbound backlog is the design. The test now sends the first signal alone behind a non-relayed fence,
drains both queues and asserts fill 0 before the rest; 0 failures in 1,000. The received-side form of the "a local emit
is not a delivery" family.
Page: [testing](../testing.md) § "A local emit is not a delivery".
