## [2026-12-16] ingest | a cap on what a node dials is not a cap on what it answers

CI flake on PR #1006: `request_room_tests::a_request_with_no_direct_writer_is_relayed_through_the_shard_counted`
found a writer from A to P on its strict line A → R → P. A backtrace hook on writer spawns showed the writer opened
by A's answers to P: the Ping arm's ping-back (`connection.rs`) or the fast-path `StateResponse`. P, uncapped and
SWIM off, learned A from R's `known_peers` and its next health tick (every 10 s by default) pinged A and pulled its state.
Reproduced by moving the check past P's second tick: 11 of 11 runs failed, 7 of them with #1010's first-Ping answer
reverted, so it is pre-existing and not a regression of #1010 or #1005; production is unaffected (answering a peer that
dials you is the protocol). The test now caps P's table at one peer (`max_peers = 1`) and asserts P never learns A.
Updated: [testing](../testing/testing.md) (a cap on what a node dials is not a cap on what it answers).
