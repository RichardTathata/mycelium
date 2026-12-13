## [2026-12-13] ingest | #974's ninth review: a claim names its loop; the drop counter's home; a known limit

- **A claim names the loop that made it** (`Claim::Claimed`/`Again`/`ByOther`/`Absent`, the record's claimer is the
  tool loop's registration id): a second delivery to the same loop is a counted drop; a delivery another
  registration's loop already claimed (a takeover's overlap) is that loop's call — logged at debug, not counted.
- **The token travels with the claim** (`McpCall::dispatch` carries it) and `self_dispatch_waiting` checks it, so an
  envelope id colliding at the HLC's ceiling (corrects the eighth review's log note): the earlier dispatch's call is
  claimed against the later record, then dropped at the pre-handler check because the token differs — never answered
  twice, never served on the other dispatch's window.
- **The drop counter lives beside the dispatch map** (`TaskCtx::gateway_hosted_dropped`), not on `ReplayWindows`;
  `GET /stats` `gateway_hosted_calls_dropped`, documented in the CHANGELOG, §218, rbac and guide 06.
- **Known limit, not fixed (pre-existing):** a dispatcher that gives up *after* the call was handed to the stream is
  not noticed by the handler until the answer window ends (the stream then gets `cancel`, `timed_out`). Follow-up:
  have the handler also select on the dispatch record's removal and send `cancel` at once.
