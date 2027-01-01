
## [2026-12-27] ingest | 3.0: callers cannot crowd a node's members out

#1194, first part. `max_connections` is one pool and the accept loop knows nothing of who dials. Four connections on four slots
kept a fifth node out for as long as they stayed: none of its writes arrived in 25 s. In 2.x it took pins to get there; once a
node opens a link to whomever it calls, callers alone would.

- The class of a connection is read from what it has carried, not from who sent it: no wire change, and a member whose first
  frame is a call is at worst asked once.
- Closing without loss is a half-close: stop sending, read on. It has to be done where the reader waits for a frame's first
  byte; inside a frame, cancelling the read would lose it.
- The writer's rule for a peer that accepts and closes had to learn the difference: a connection that lasted 250 ms was served.

## [2026-12-27] ingest | 3.0: a node's own call goes straight to its target

#1194, second part. Past about nine nodes a newcomer is in nobody's forwarding set until a health tick, and a call to it flooded
among nodes that could not hand it over. The caller now opens a link of its own, to a node it has reason to know.

- **Test under four processes at once.** One test process on an idle machine showed no double run in a rule that ran requests
  twice in one to six runs of 16 under load. A rule about where a call goes is compared with the code before it, in turn, under one load.
- **What made a rule for #1198 run requests twice was the copies, not the rule.** Four versions of "a peer that shows life has turned this
  node away, so its calls go to relays" ran requests twice in 6, 3, 1 and 3 runs of 16: a peer that restarts looks the same as one that
  turns this node away. Since a call names the process it is for (#1221), a relay's copy cannot run in the next one; so a peer outside
  the set is called through relays when its dial fails, met before or not. A call that names none stays for the next dial.
- **The load gate found what the quiet run did not**: a configured node that has not started leaves the forwarding set at the first
  health tick, so a rule for "peers outside the set" was one for every fleet's start. Forced in the test, it failed 13 times of 13.
- A stopping node held its SWIM port for 275 ms past `shutdown()`, by a probe in flight, and answered probes meanwhile.

Pages: `architecture/runtime-invariants.md`, `docs/operations/{what-is-proven,tuning,metrics}.md`, `docs/guide/deprecations.md` §285.
