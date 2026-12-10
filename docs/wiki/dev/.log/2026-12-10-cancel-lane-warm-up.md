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
