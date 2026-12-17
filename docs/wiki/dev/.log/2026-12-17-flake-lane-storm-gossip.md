## [2026-12-17] ingest | the `flush` storm-of-cancels flake: an evidence hold that also held received records

`agent::call_cancel_lane_tests::a_storm_of_cancels_is_bounded_by_the_lane_under_flush_with_the_wal_held` failed
`gossip converges` on #1025's CI (a docs-only PR) and passed on retry. Root cause, reproduced locally 1 in 40 with eight
parallel runs: the test's `hold_appends_under("sys/quorum/")` hook sat in `WalHandle::append_queued`, which the
connection reader uses both for its own quorum evidence and, through `append_inbound`, for every record it receives.
The gateway's anti-entropy answer carried the provider's own evidence record back; the provider's reader applied it
(`AlreadyCurrent`), reached the hold before queueing it, and stopped there (`inbound_in_flight` 1), so the gateway's
later `b1/t4c/after` was never read. Test builds only: a production reader under `flush` waits at the bounded
inbound lead or a full writer channel, never on one record's ack. Fix: `append_inbound` takes no hold point; the reader's own evidence append and `append` keep it (T10
and the storm test's M4 half unchanged). Seen failing first:
`lib_tests::a_received_record_under_a_held_evidence_prefix_does_not_hold_the_reader`.

Observed, not changed: the reader hands the WAL every received record the store did not refuse, including
`AlreadyCurrent` and `Superseded` ones, so under `flush` an anti-entropy answer re-appends (and takes lead units for)
entries the node already holds. Correct under LWW replay; a cost question for the maintainer.

Updated: [testing](../testing/testing.md) (§ A held hook models the fault, not more than it).
