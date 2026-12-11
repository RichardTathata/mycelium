## [2026-12-11] ingest | Every door between a received frame and a writer queue is counted (#953)

#954's `group`-mode failures showed a member that received a relayed vote and did not relay it, with `forward_full`,
`dropped_frames` and `frames_fate_unknown` all at 0 — while `SignalDropDoor::ForwardFull`'s doc called it "the one
place a relayed signal is lost". Enumerated with
`grep -n "ChanVerdict::\|continue;\|let _ = .*send" mycelium-core/src/connection.rs src/agent/tasks.rs`; five doors
only logged and are now counted, detection only: a signal's relay into a stopped shard (new door `forward_closed`); a
received write's forward refused by its shard, full or stopped (`dropped_frames`, three arms, one helper
`connection::forward_kv_frame`); in `run_gossip_shard`'s `send_to_peer!`, no writer for a peer (shutdown, a lost claim)
on the first lookup or the respawn, and a respawned writer closed at once (`dropped_frames`).

**The durable finding.** A received signal at TTL ≤ 1 is delivered and relayed to no one. That is not a loss (the TTL
bounds the flood) but it is exactly the `group` symptom — a member delivered both of a ballot's frames and entered
neither into its shard, both frames correlated by the route they took — so it is counted apart
(`SignalHandlers::relays_hops_spent`, `/stats` `signal_relays_hops_spent`) and named in the vote-cost test's
never-settled message. Whether the `group` mode is this or a lost relay is for the next failure to say.

**Review round 1.** A local write refused by a dead shard now counts as a forwarded one does. A clean shutdown counts
nothing: `GossipTxs::mark_stopping` is set before the shutdown signal, and the shard worker reads the stop. Without
that gate, a node shut down while a peer streamed writes at it counted 86 623 forwards in one run
(`a_clean_shutdown_under_traffic_counts_none_of_the_stops_closes`). `deprecations.md` §210.

**CI after round 2.** The shutdown test failed on slow runners (194 and 573). These were real `Full` refusals
during the stream, counted as they should be, but the test had read them as the shutdown's. Reproduced at
`gossip_channel_capacity = 4`: `dropped_frames` 312 = 312 `Full` refusals, 0 closes while running, about 87 000 closes
while stopping. The test now keeps the shard at 4 and splits the counts by the shard's test-only tally of refusals
(`GossipTxs::test_refusals`). Left to timing, under 12 CPU burners the reader often closed before the shards stopped,
so the stop's closes did not happen at all (4 of 10 runs). The reader is now held at one frame by a test-only frame
filter until every shard has exited. The hold uses `block_in_place`: a plain blocking hold kept a shard the reader had
just woken stuck in the held worker's LIFO slot, and that shard never exited.

Not counted, stated: receive-boundary refusals before delivery (the opt-in inbound rate limit, a malformed frame, a
`SignedData` from an unknown signer or failing verification — #753), a flood frame on a node whose forwarding set
is empty, and frames still queued in a shard when its task exits (shutdown or a panic).

Pages: `dev/architecture/runtime-invariants.md` ("Every signal loss is counted, by door"). Outside the wiki: feature
page `signal-mesh.md`; `operations/metrics.md`; `post-360-hardening.md` §3.6 (#953's residual); CHANGELOG.
