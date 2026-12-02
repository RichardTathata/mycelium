## [2026-12-01] ingest | #867: a peer writer's idle counts from its last write

- Root cause of #867 (the gateway's data writer to its provider had no socket after a long flood, CI run
  46659544068): `run_peer_writer` set its idle deadline only when a batch's first frame was dequeued. A batch
  drains the queue while it is refilled, so a flood to a slowly applying peer was one batch longer than
  `writer_idle_timeout_secs`, and the writer exited as idle the instant its queue first emptied. Round 1's request
  then found no live writer (`via_shard`, not `via_shard_unconnected`) and the lane had to reconnect.
- Probe (local, not committed: the provider sleeping 8 ms per inbound `call/` record, writer idle 3 s, the mints
  test at #865's head): unfixed, 3 of 3 runs showed the gateway's data writer exiting idle 0 ms after its last write
  just before round 1; fixed, 0 of 3, every idle exit at least the timeout after the last write.
- Fix: the deadline is refreshed after every batch's write and every failed connect (review: a connect slower
  than the idle timeout ended the writer at once and lost its backoff). Gates, each seen failing first:
  `a_writer_busy_past_its_idle_timeout_is_not_idle_when_its_batch_ends` and
  `a_connect_that_fails_past_the_idle_timeout_keeps_the_writer_for_its_backoff`.
- Enumerated beside it, not changed (counting, decisions): frames in hand at a failed connect or a failed write, and
  frames left in the queue at eviction or shutdown, are released from the outbound count but not counted in
  `dropped_frames`; a frame queued in the instant the writer idles out is lost uncounted.
- Lesson: an idle timeout must be measured from the last activity, and a batched loop's activity is its write,
  not its dequeue.
- Pages: `dev/architecture/runtime-invariants.md` (transport bounds); `CHANGELOG.md`; the
  `writer_idle_timeout_secs` doc comment (`mycelium-core/src/config.rs`).
