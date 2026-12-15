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

**Review correction (#1005's review, S1).** The first cut used `connected` as the test and flooded for every writer
not yet connected. That flooded every first contact, and every redial after an idle timeout, so a full mesh's
consensus votes lost their one-send path (`consensus_vote_cost_tests::vote_sends_in_a_full_mesh_are_the_models` failed
about 7 runs in 8). The state that loses frames is *backoff*, not *unconnected*, so the writer now publishes it
(`WriterEntry::backing_off`, set where it arms the backoff and cleared at a connect), and the shard floods only for
it. The remaining gap is the frame in hand at a failed first dial. The review also found that the shard judged the
writer table's entry but sent into its own cached sender, which could belong to a replaced writer (M1). The shard now
reads both from the same entry. **Lesson:** when a fast path is gated on a writer's state, gate it on the state that
actually loses frames, and send into the same queue whose state was read.

**Review round 2 (R2-S1).** The flag lived and died with the writer: a writer backing off still closed on idle, and the
next frame spawned a fresh writer with a clear flag, which went direct and lost the frame at its failed dial. So an
unreachable pin with traffic sparser than `writer_idle_timeout_secs` (votes from ballots 30 s apart, for example) lost
every frame. The test fixture hid this by setting the idle timeout to zero. A data writer that is backing off now
disarms its idle deadline and stays until it connects, is evicted, is removed, its pin is dropped (`disconnect_peer`
now ends it), or the node stops. That is at most one writer per peer this node cannot dial. **Lesson:** state that
decides routing must outlive the object that would otherwise recreate it in its default state, and a fixture that
disables a timer can hide a bug that the timer causes.
