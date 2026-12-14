## [2026-12-13] ingest | #974's third review: the overflow path tested; provided_elsewhere; shutdown drain; clock guard

- **Overflow tested without a socket.** `call_handler` now takes its parts (`ProvidedCalls`, `ProvideStreams`,
  `TaskCtx`) rather than `HttpCtx`, so a unit test calls it directly until the 32-slot channel is full and checks the
  stream's last word (`overflowed`), the withdrawn record and the freed slot. Rule worth keeping: a handler built from
  its parts, not from the server's context, can be driven past states a socket never reaches.
- **A stream whose name another node comes to provide is ended** (`withdrawn`, `provided_elsewhere`) by the
  once-a-second check — before, `tool_provider` simply stopped handing it calls.
- **Shutdown drains first:** on the shutdown signal the stream reads its channel until the tool loop lets it go (at
  most 2 s), so a held call's `cancel` precedes `withdrawn` (`shutting_down`).
- **Answer window vs the HLC:** an issue time ahead of `now`, or older than the whole `/mcp` wait, is read as a clock
  jump and gets the full window.
- **Only the same principal's closed registration is displaced** (`own_registrations`).
- **Not closed:** a stream ended while its client is not reading keeps its TCP connection until the kernel drops it;
  the axum body cannot close the connection. Its registration is withdrawn at once.
- **SDKs:** `retryable` on every provide refusal (`tool_name_settling`, `provide_rate_limited`); a broken connection
  is `ToolWithdrawnError("stream_ended")` with the transport error as its cause, in both SDKs.
- **Docs:** scopes are checked only in `compliance` builds — without it no scope, `mcp:provide` included.
