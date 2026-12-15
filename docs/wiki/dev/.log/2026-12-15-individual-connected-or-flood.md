## [2026-12-15] ingest | an Individual frame is direct only while its writer is connected (§226)

The gossip shard's `ForwardHint::Individual` arm sent a frame for a forwarding target or a pin to that peer's writer
alone, whatever the writer's state. A writer in its reconnect backoff drops what it dequeues, and a failed connect drops
the frame in hand. SWIM's `BecameDead` and `evict_links` leave a pin in place. So an Individual frame to a peer this
node could not dial was lost, not flooded, even though relays reached the peer. #864's `emit_request` fell back to the
shard, which handed the request straight back to the same writer. The fix applies #864's rule everywhere: the route is
direct only while `WriterEntry::connected` is set, and otherwise the frame floods. A pin outside the forwarding targets
is handed its copy beside the flood, because a writer dials only when it takes a frame and `connect_peer` warms only
once.

Updated: [runtime-invariants](../architecture/runtime-invariants.md) (§ Individual-scope routing, and the #864
paragraph, which was wrong for pinned and target peers); `docs/features/signal-mesh.md`; `consensus-electorates.md`
and deprecations §197 (pinning costs no delivery); §226.

**Lesson.** A "fast path" that bypasses the flood must check the state the flood exists to cover. A direct route keyed
on *membership* (is it a target, is it pinned) and not on *connectivity* turns a transient writer state into
permanent loss. Any new direct-to-writer path should read `connected` and fall back, as both doors now do. A
fallback that excludes the peer's own writer also needs a redial path: lazy writers dial only on a frame.
