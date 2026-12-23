## [2026-12-23] ingest | A gateway KV write stalled after a peer restart: not reproduced, diagnostics added (#1149)

The Docker cluster suite (run 51320179392) failed scenario 11: the first `POST /gateway/kv` on node-a ran past curl's
5 s bound, about 10 s after node-c rejoined. The issue stays open until the cause is seen.

- **The write path's waits** (`gw_kv_set` → `ops::kv_set_with_receipt`). Two have no time bound:
  - `WalHandle::append_acked` → `send_and_await`, which waits for room in the queue and then for the writer's ack (its
    `fdatasync` under `Flush`);
  - `dispatch_gossip_send` → `GossipTxs::send_counted`, which waits for room in the shard queue.
  - Neither can be reached from a peer. The WAL writer never touches the network. The shard loop (`run_gossip_shard`)
    awaits only its own `recv` and hands frames to writers by `try_send_counted`, so a writer backing off or parked on
    a dead socket drops frames (counted) and cannot hold the shard.
  - Bounding the two waits under the receipt rules is 3.0 work, #1152.
- **Not reproduced in process:** `agent::http::kv_write_stall_tests::gateway_kv_writes_stay_prompt_across_a_peer_restart`
  is now a regression test. It bounds at 1.5 s every write that overlaps the window in which A's peer table lacks C,
  and that window is kept at least one reconnect backoff long (#1155's review: the first version measured C's whole
  absence, shutdown and detection included, so a wait of under a second on A's view of C slipped under it). The
  slowest write measured was 13–40 ms over an 8.5 s window.
  - Fail-first, three planted waits in `gw_kv_set`, all failing: held while a writer backs off (4.0 s); held while
    A's peer table lacks C (8.6 s); one reconnect backoff (4.0 s).
- **What the run showed:** scenarios 11 to 13 were all slow in this run, against same-day green runs (12 took 11 s,
  against about 0.04 s). Scenario 12's only gateway write never awaits, so a slowdown across the run is more likely than
  a bug on the write path.
- **A test for "the peer was away long enough" must measure the window it means:** the absence *as the node under
  test sees it*, not from the test's own stop call (which includes the stop and the detection).
- **Diagnostics for the next failure:**
  - a `warn` when a receipt write waits more than 1 s at `wal_ack`, `wal_sync` or `shard_room` (`ops::note_write_wait`,
    timed through the clock seam);
  - in `tests/integration/lib/helpers.sh`, `curl_timed` prints the timings of a failing call, and `poll_until` prints
    the last attempt's timings on a timeout;
  - `run.sh` dumps each node's `/stats` when a scenario fails;
  - node-a logs its peer writers at debug;
  - `scripts/test-integration-helpers.sh` tests the helpers with no Docker.

Pages: none changed (`dev/architecture/runtime-invariants.md` §Persistence still states the ack rule; the unbounded
waits are tracked in #1152).
