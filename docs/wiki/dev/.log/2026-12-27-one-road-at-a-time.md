
## [2026-12-27] ingest | 3.0: callers cannot crowd a node's members out

#1194, first part. `max_connections` is one pool and the accept loop knows nothing of who dials. Four connections on four slots
kept a fifth node out for as long as they stayed: none of its writes arrived in 25 s. In 2.x it took pins to get there; once a
node opens a link to whomever it calls, callers alone would.

- The class of a connection is read from what it has carried, not from who sent it: no wire change, and a member whose first
  frame is a call is at worst asked once.
- Closing without loss is a half-close: stop sending, read on. It has to be done where the reader waits for a frame's first
  byte; inside a frame, cancelling the read would lose it.
- The writer's rule for a peer that accepts and closes had to learn the difference: a connection that lasted 250 ms was served.

Pages: `architecture/runtime-invariants.md`, `docs/operations/{what-is-proven,tuning,metrics}.md`, `docs/guide/deprecations.md` §285.
