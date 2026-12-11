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

Not counted, stated: receive-boundary refusals before delivery (the opt-in inbound rate limit, a malformed frame, a
`SignedData` from an unknown signer or failing verification — #753), and a flood frame on a node whose forwarding set
is empty.

Pages: `dev/architecture/runtime-invariants.md` ("Every signal loss is counted, by door"). Outside the wiki: feature
page `signal-mesh.md`; `operations/metrics.md`; `post-360-hardening.md` §3.6 (#953's residual); CHANGELOG.
