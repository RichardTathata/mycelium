## [2026-12-02] ingest | #867's enumeration: a peer writer counts every frame it accepted and did not write

- The decision on #867's enumeration of `run_peer_writer`'s uncounted losses, applied (Promise Theory: an ack names
  its rung; a timeout is unknown, never a negative). Re-verified against the code first (`grep -n -e break -e continue
  -e dropped -e abort mycelium-core/src/writer.rs`, then every `ChanVerdict::Closed` retry and `evict_peer_writer(` /
  `peer_shutdown.send` caller under `src/` and `mycelium-core/src/`).
- **Never left → `dropped_frames` + entry `dropped`:** a frame held through a failed connect or a connect timeout
  (row 3); the queue and a frame in hand before any write when the writer stops (rows 7–9), also counted in the new
  `frames_dropped_on_evict`. **May have arrived → the new `frames_fate_unknown`** (node, `/stats`, entry): a batch
  whose write failed (row 4) or was interrupted by an eviction or shutdown (row 7) — never `dropped_frames`.
- **Rows the enumeration missed, found re-verifying:** (a) a sender's one retry after `Closed` went through the claim,
  which handed back the same closed queue while the stopping task was still live — the frame lost at the sender
  ("closed immediately", debug only); the claim now replaces an entry whose queue is closed. (b) A control lane's
  exits on shutdown or eviction were uncounted, against its own contract ("every frame it takes and does not write
  is counted in the lane's `dropped`"). (c) The lane counted its queue's length without closing it first, so a frame
  racing in was lost uncounted. (d) Oversize drops did not raise `gossip_frames_dropped_total`.
- **Row 8 (the lost spawn race):** the claimer aborted the task it spawned, dropping what callers had queued on its
  pending channel; it now only tells it to stop (`peer_shutdown`, which every wait in the loop races), so the task
  counts them on its way out.
- **Row 9 (accepted as the writer idles out): counted, not drained.** The queue is closed before it is counted
  (`CountedRx::close`, then `recv` to `None`, which also waits out a sender's permit). A drain after the close
  would either keep the stopping writer in the map (a retry finds the same closed queue) or open a second
  connection beside it (the drained frames could arrive after frames sent later).
- **Lane:** one counter, the lane's `dropped`, for everything it does not write, a batch of unknown fate included —
  never the data path's counters (gate: `an_evicted_lane_counts_its_frames_once_in_its_own_dropped`, 3, not 0 or 6).
- **Not changed, sender side (predates this work):** a shard whose claim returns `None` `continue`s uncounted
  (`send_to_peer!`, `src/agent/tasks.rs`) — at shutdown, and after a lost spawn race when the map is empty or its
  entry is closed (`claim_or_spawn`'s last line); a second `Closed` after the respawn (now only if the fresh writer
  stops before the send) is debug only.
- **#875's review:** the first `select!` is biased toward `recv`, so a writer told to stop still took queued frames —
  a connected one began a batch the write `select!` abandoned (counted fate-unknown, never left; M1), one in its
  backoff burned its queue through the backoff drop (eviction door read 0; M2). The writer now checks the stop
  signals right after it takes a frame. Gates: `an_evicted_connected_writer_counts_its_queue_on_the_eviction_door_not_as_fate_unknown`,
  `an_evicted_writer_in_its_backoff_counts_its_queue_on_the_eviction_door`, each seen failing first. N1: the lane's
  one retry after `Closed` was unreached once the claim replaced closed lanes; `TEST_AFTER_SPAWN` hands the send a
  lane closed after the claim, and `a_closed_lane_is_respawned_and_the_copy_retried` fails again with the retry
  removed. N3: a replaced stopping writer may hold its old socket briefly while it counts; it writes nothing more, so
  nothing is reordered.
- Gates: one test per row in `mycelium-core/src/writer.rs`, each seen failing first; the #870 review nit's
  `a_connect_refused_past_the_idle_timeout_keeps_the_writer_for_its_backoff` (the `Ok(Err)` arm). `WriteHold::release`
  now stores with no receiver (`send_replace`), so a hold released before any batch reaches it passes them through.
- Pages: `dev/architecture/runtime-invariants.md` (transport bounds); `docs/operations/metrics.md`;
  `docs/guide/deprecations.md` §184 (provisional); `CHANGELOG.md`; the 2026-12-01 #867 entry's gate line names both
  of its tests.
