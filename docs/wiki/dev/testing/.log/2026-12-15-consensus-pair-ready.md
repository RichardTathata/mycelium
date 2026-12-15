## [2026-12-15] ingest | the peer-ready poll names its peer (consensus-pair-ready)

- **`test_util::peered(x, y)`**: each holds the other in its peers table. The consensus pair helpers
  (`lib_tests::consensus_pair`, `overlay_consistent`'s and `lock_service`'s), two consensus tests that build their own
  pair, the two relay lines (`lib_tests`' and `control_lane_tests::a_relay_never_puts_a_received_frame_on_a_lane`)
  and the random-partial-mesh ballot now poll it instead of `!x.peers().is_empty()`.
- **What `peered` does not mean**: a connection. The peers table is also filled on hearsay (peer exchange, SWIM), so
  it is the gate for a ballot (quorum reads the same table), not for a one-shot Individual send between nodes that
  share a neighbour (`connected_peers()` or a marker exchange). Its test pins the definition, not the call sites.
- **Why it matters only with a third node**: in a two-node test the forms coincide. With a third, "has a peer" can be
  met by the wrong one; the line test's old gate was met by A–B alone while B had not reached C.
- **Left on the any-peer form, with the reason**: two-node tests (equivalent); tests whose any-peer poll is followed by
  a stronger gate before the operation (`consensus_votes_to_proposer_tests`' all-to-all markers); tests that mean "the
  mesh formed at all" (`two_meshes`, the governor tests, whose next poll is the convergence they assert).

Page: [testing](../testing.md) § "Structural polling, not fixed sleeps".
