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
  is now a regression test, bounded at 3 s. The slowest write measured was 10–100 ms, with C away 5–6 s. Fail-first: a
  planted wait in `gw_kv_set` on any backing-off writer failed it (5.1 s).
- **What the run showed:** scenarios 11 to 13 were all slow in this run, against same-day green runs (12 took 11 s,
  against about 0.04 s). Scenario 12's only gateway write never awaits, so a slowdown across the run is more likely than
  a bug on the write path.
- **Diagnostics for the next failure:**
  - `tests/integration/lib/helpers.sh` `curl_timed` prints the name-lookup, connect, first-byte and total times of a
    failing call;
  - `run.sh` dumps each node's `/stats` when a scenario fails;
  - node-a logs the writer and the WAL at debug, and the failure dump keeps node-a's last 1000 lines.

Pages: none changed (`dev/architecture/runtime-invariants.md` §Persistence still states the ack rule; the unbounded
waits are tracked in #1152).
