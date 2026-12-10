## [2026-12-10] ingest | #952: the control lane's connect ran inside bound 1; a gateway opens the lane at a cancellable call's dispatch

The mints test (`under_the_default_mode_the_providers_stop_beats_the_acknowledgement_behind_concurrent_mints`) failed
bound 1 on CI about 4 runs in 58 (PR #950's run 48509291704: a 2 467 ms stop with `connect 2317 ms`). Root cause, probed
locally with stamps along the path over 165 rounds: the cancel's own frame opened the gateway's control lane, so the
lane's TCP dial and mTLS handshake — each await a hop behind the mints' ready tasks — ran inside bound 1; the stop came
18 ms p50, 117 ms max after the handshake completed, and the forward's spawns ran within 1 ms (LIFO slot). A product
defect, not the test measuring the scheduler: bound 1 is counted from `cancel_call`'s entry (I4 exit 4) and nothing
requires the connect to happen there. Fixed by `ControlLane::warm` at the dispatch of a minted call
(`gateway_caller.rs`), an empty warm-up frame the writer connects on, writing the node's `Ping` as the lane's first
frame (`writer.rs`; `Held::release_one`) — found by the after-fix load run: a lane that only connected was closed by the
provider at its first-frame bound (`handshake_timeout_ms`), and the cancel's frame was dropped at its write.

Pages: `docs/wiki/dev/architecture/runtime-invariants.md` (a lane is opened before the frame whose delay is the
promise); `docs/design/control-lane.md` D1's cost; feature pages `signal-mesh.md`, `mandates.md`;
`docs/guide/deprecations.md` §209; `docs/plans/post-360-hardening.md` §3.6 (the flake, closed);
`docs/operations/what-is-proven.md#call-cancel-behind-collector`. Open: a call that outlives the lane's 30 s idle with
no other dispatch to its provider meets a closed lane at its cancel.

**#955's review, round 1 (same day).** The warm-up was a queued empty frame: 64 filled the lane ahead of a cancel, a lane
stopped in its connect counted them `dropped`, and with no data writer yet its connect could take a per-source slot of
1 from the call's own connection. Now (`warm`): only beside a connected data writer, only where no lane writer is live,
the writer spawned with a start-up flag (`take_warm_up`), nothing queued; the first frame an empty `StateResponse`, not
a `Ping` (which hit the provider's TCP ping arm and the SWIM-owned peers table). Pages updated as above, and
`mycelium-core/src/config.rs` / `docs/reference/configuration.md` (the lane's lifetime; the stale "no kind uses it").

**#955's review, round 2.** A warm-up on a live lane did nothing, so the lane idled out 30 s after its first frame
whatever dispatches followed. Now `warm` stamps an atomic per peer (`warm_stamps`); the lane's idle arm, finding a
warm-up within its last idle window, writes an empty `StateResponse` keepalive and re-arms — nothing queued, nothing
counted, no Mutex; the keepalive also resets the provider's inbound idle bound. Test
`control_lane_tests::warm_ups_hold_a_live_lane_open_past_its_idle_window`. `docs/operations/metrics.md` and the Grafana
panel note that a provider's `gossip_anti_entropy_rounds_total` counts each warm-up and keepalive, which can mask an
anti-entropy stall while cancellable calls flow.

**#955's review, round 3.** The hold-open test paced warm-ups with a real 200 ms sleep against a 1 s idle timeout, so
a stalled test task could fail it; it now awaits the lane's idle decisions through a test hook
(`writer::TEST_IDLE_DECISIONS`, keepalive or close) with a 3 s idle timeout. `warm_stamps` and `warm_pending` are pruned
at evict, reap and the idle close (`forget_warm_ups`). The close after the last warm-up is 30–60 s, not 30 s; the pages
say so.

