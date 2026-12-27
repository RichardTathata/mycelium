## [2026-12-26] ingest | 3.0: a request or reply to a restarted peer reaches it, and the calls a healthy fleet lost

#746 (O2), #817, #990. Four causes, none of them the one the issue assumed (the health tick):

- **A writer never read its socket.** TCP accepts a write to a process that has ended, so the first frame after a restart was
  counted as written. The writer now watches for the close.
- **The backoff outlived the outage.** Any gossip to the peer while it was down failed a dial and started a backoff of up to
  1.5 × 5 s, in which a reply was dropped. This, not the health tick, is most of the window measured: 1.8 to 7.8 s.
- **No route.** A seed, or a node just restarted, dropped a reply because it knew nobody yet.
- **The shuffle ran where it had nobody to swap in.** With every member a target (`k` = known, up to eight peers), each health
  tick evicted a healthy writer and picked the same member again. In a healthy fleet of three calling back to back, every
  lost call was one frame on `frames_dropped_on_evict`.

**#563's symptom follows from the second** (a record not seen for 30 s): when one of two nodes dials before the other listens, its
backoff dropped the first anti-entropy request or reply, and the next is due 30 s on. Reproduced in the Python job's own start
order: 30 to 41 s in most runs, none past 4.1 s since. The CI failures' own logs were never kept, so that they were this is an
inference.

Traps met on the way:

- The runtime's readiness lags the kernel: with a frame in hand on a one-thread runtime, a `poll_read` says *pending* on a
  socket whose peer has closed. `is_closed_now` asks the kernel by `peek` first.
- Letting an inbound frame's sender name end the backoff was built and taken out: it left a request to a restarted peer that
  had not yet spoken lost, and rested on an unauthenticated name.
- Keeping the shuffled member's link also kept its pull record, and with it went a pull nobody had written down: every tick
  had re-asked one member for its state. Now every tick does so by rule, in turn. The cluster suite's scenario 05 failed on it (a node restarted empty, 40 s without
  the fleet's keys). `src/late_joiner_tests.rs` is its in-process twin. An eviction resets more than a connection: list
  what else it resets before removing one.
- *Not yet written* is not *never sent*. A frame a relay holds may have reached the old process by another relay; a copy
  queued beside a flood likewise. Both ran requests twice under the review's probes. Only a node's own, sole copy may
  outlive its target's process.
- **Two and three nodes hid the worst case.** After a restart every node's writer backs off, and each left the frame to the
  others: at four and six nodes the first call was lost every time, and no door counted it. Three rules were tried. The
  frame beside the flood, for a peer whose port refused: the call was answered, and 17 930 of 49 382 requests ran twice when
  the node kept restarting. The frame to the writer alone, for five seconds: neither, until the outage lasted eight. To the
  writer alone until the peer would have been declared dead: that is what stands. Test a restart at two, three, four and six
  nodes, in quick succession, and after a long outage.
- A state read as two atomics needs an order at both edges. `found_gone` was cleared at a connect just before `backing_off`: a
  call routed between the two was left to the relays, in 2 of 20 loaded runs. It is now set only by a failure, and says
  something only beside `backing_off`.
- A dial to a listener that is closing ends in a reset, not a refusal: one loaded run in 45 lost its first call to that. The
  drop counters in the test's message, and then the error itself, named the cause; the first guess was wrong.
- A refused dial emptied the queue, and with it a call made while the dial was under way, to a node that listened by then: 1
  of 12 loaded runs. It now costs only what waited when it began.
- Under TLS a stopping node cuts a handshake off, and every writer met so took it for alive: 5 and 8 of 64 first calls and
  writes lost or late. The first cut now says gone, a second running says alive.
- A pull on every tick can make a test vacuous that proves a push by its speed at a one-second tick
  (`a_new_record_is_passed_on_ahead_of_the_writes_behind_it`): the node it watches ticks once a minute now. After changing what a
  tick does, plant the faults such tests are for.
- **A call that is not answered and not counted may be waiting.** CI lost one of 64 with every counter at nothing. A stopping node had
  cut off a dial that carried a write; the next dial waits 2.25 to 2.75 s, and the first call waited behind it. Cut on purpose, 6 of 6
  first calls took 2.33 to 2.42 s; by itself it came once in 816 restarts. A test of a first call prints the call's story now.
- `shutdown()` returns while a probe the node was relaying still holds its SWIM port (275 ms). Only a restart in one process meets it.
- A test that counts log lines through a thread's subscriber is flaky in a parallel run: `tracing` caches each call site's
  interest for the process. Test what decides to log.
- `peer_list_rx` has two readers in a shard now. Whichever takes the change must route the held frames.

Pages: `architecture/runtime-invariants.md` (whether a frame for a backing-off peer floods; the writer reads its socket; retired, not evicted; a held frame),
`testing/testing.md`, `docs/operations/what-is-proven.md`, `docs/plans/identity-and-lifecycle.md` §9 O2.
