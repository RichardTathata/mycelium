## [2026-12-22] ingest | Two-node consensus pairs are linked before a ballot crosses (#882, first PR)

- **Symptom:** `overlay_consistent::tests::distributed_lock_grants_single_holder_under_race` sometimes saw both nodes'
  `distributed_lock` return `Err` (0 winners: liveness, never safety). No CI log survives; cause one is read from the
  code; cause two's two shapes reproduced in review (2 in 168).
- **Cause one, the readiness gap (latent; made structural here, not shown to contribute):** the pair helpers started A
  with bootstrap peer B before B was bound. A refused first dial puts A's writer to B into its reconnect backoff
  (`mycelium-core/src/writer.rs`, jittered half to one and a half of `reconnect_backoff_secs`), where it drops every
  frame, and nothing resets the backoff on B's inbound connection. B's SWIM ping or connection made the pair `peered`,
  the helpers' gate, so the race could start while A could not reach B. The same hazard was recorded on 2026-09-13
  (`dev/.log/2026-09-13-item7-gateway-caller-identity.md`).
  Since that date's marker grace (`src/agent/lifecycle.rs`), a node's first dial comes about 5 s after its start
  (timed in review, 8 of 8 runs), and B started milliseconds after A, so the old order refused the dial only when B
  lagged A by more than 5 s: a latent gap, not a shown cause of the observed flake.
- **Fix:** `src/test_util.rs` `linked(x, y)` (`peered` plus a connected writer each way, `connected_peers`),
  `link_state`, `until_linked` and `linked_pair(tune)` (A with no bootstrap peer, then B with A; returns once linked).
  `overlay_consistent`'s and `lib_tests`' `consensus_pair` and `lock_service`'s two-node test use it.
- **Fail-first:** `test_util::tests::peered_holds_while_a_writer_backs_off_and_linked_waits_for_it` makes the refused
  first dial deterministic (A starts with B's port unbound, a 120 s backoff), starts B, polls `peered`, then asserts
  A's writer is backing off, `linked` is false and `until_linked` does not return `Ok` within a second. With `linked`
  planted as `peered` alone, the `!linked` assertion failed; restored, it passes.
- **Diagnostics:** the race assertion prints each door's error, the link state at the race's start and at the end,
  each node's `read_slot("lock/x")` and `consensus_signal_drops`, so a later failure tells a backoff, a livelock
  (nothing decided) and a decided-but-unclaimed slot apart.
- **Still failing, two shapes:** with the new helper the race fails about 1 in 84 runs under parallel load (2 in 168,
  review round 1), fully linked with zero drops, and the new message told the two shapes apart, as intended:
  (a) one node `Timeout` while the other commits the first node's own envelope, so nobody holds the lock for its TTL
  (#1116, a product defect, built separately); (b) both `Timeout` with `NoRecord` at both nodes, the pure livelock.
- **Not built:** shape (b), two proposers drawing ballots from the shared key and pre-empting each other through all
  three ballots, waits on the maintainer's decision on a proposer yield (#877/#882). The race test's assertion stays
  `winners == 1`.

Pages: `dev/testing/testing.md` § Structural polling (a two-node consensus race proves the transport too).
