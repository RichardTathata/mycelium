## [2026-12-13] ingest | #974's seventh review: holders never one's own; duplicates dropped unanswered

- **Corrections to the fifth review's log** (kept as written — dated logs are append-only): its "duplicate delivery is
  dropped earlier, by the replay window" does not hold — in this review's test, a second delivery of a self-addressed
  envelope reached the tool loop even in a `tls` build; and its shared `tools/` watch woke every stream on any
  `tools/` write — the sixth review narrowed that to the written key's name (`NameChanges`).
- **The holder a registry reports is never one of `own`.** `register_vacant_or_holder` and `holder_other_than` returned
  the newest live registration, which can be an excepted one; they now return the newest **not** in `own`.
- **Nobody waiting → no answer.** The tool loop takes a gateway-hosted call's dispatch record before serving it
  (`McpCall::dispatch`); with none — a second delivery, or a dispatcher that gave up — the call is dropped unanswered,
  as a replay is, so an error can never reach the caller ahead of the real answer.
- **An open refused because another node provides the name counts against the rate limit**, like every refusal that
  does not pass with time.
- **Tests that discriminate:** an aborted dispatcher whose window still had time; a second delivery (no-`tls` build);
  another name's write leaves a stream's generation unchanged. The sixth review's queued-call test gave its call a
  1 s wait, already spent when it was served, so it passed with or without the record's removal.
