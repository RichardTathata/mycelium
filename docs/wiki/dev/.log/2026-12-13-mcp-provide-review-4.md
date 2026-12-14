## [2026-12-13] ingest | #974's fourth review: the answer window on the monotonic clock; settling; a check that always runs

- **Regression fixed (finding 1).** The third review's HLC clamp gave a call older than `/mcp`'s whole wait a fresh
  25 s window — a call queued behind a slow seat claim ran for a client already told it timed out. Now this node
  records, on its monotonic clock through the sim seam, when it frames a caller envelope to itself
  (`TaskCtx::self_dispatches`, by envelope id; `gateway_caller::record_self_dispatch`), and the handler takes that
  start: `answer_window_ms(wait, elapsed)` = 5/6·wait − elapsed, `0` refusing the call before the stream sees it. The
  HLC is only the fallback for a pruned record, with no clamp. Rule worth keeping: **a node timing its own work uses
  its own monotonic clock; the HLC orders events across nodes and can be moved by a peer.**
- **Settling, not held (finding 4):** a refusal by another principal's closed stream's registration that is still
  being withdrawn is `409 tool_name_settling`; a failed open keeps the closed slot so a retry sees it.
- **The once-a-second check is a persistent deadline (finding 5)**, and the "another node provides the name" scan runs
  only when a prefix watch on `tools/{name}/` says something under the name changed (finding 6). Each such watch adds
  one `starts_with` per KV write while the stream is open.
- **Tests made to discriminate:** the shutdown order with a test hook that queues the `cancel` after the shutdown; the
  window with a 6 s wait and a call held 7.5 s, and a 100 s HLC jump.
- **TS SDK:** `sseStream` takes `onOpen`, so a read that breaks after the `200` but before the first event is
  `ToolWithdrawnError("stream_ended")`; a request that fails before any answer stays its own error.
