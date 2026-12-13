## [2026-12-13] ingest | #974's fifth review: the dispatch record lives only while its dispatcher waits

- **The record was a leak with a hot-path prune (I1).** The fourth review's `self_dispatches` recorded every
  self-addressed envelope at framing and pruned by scanning the whole map once past 4 096 entries; only a
  gateway-hosted handler ever took one. Now `gateway_rpc_call_with_mandate` records only an `mcp.invoke` to this node,
  with the dispatcher's own wait, under a drop guard that removes it when `rpc_call_framed` returns. The map holds only
  calls in flight; no prune, and no per-entry clock read in papaya's iteration order (a replay concern gone).
- **No record means nobody waits.** The handler refuses a call it finds no dispatch for ("no time was left"), so the
  HLC fallback is gone, and the window is five sixths of **the dispatcher's** wait — an embedder route's own timeout
  through `rpc_call_as`, not always `/mcp`'s 30 s (M6). Duplicate delivery: the replay window drops it only under `tls`; since the sixth review the handler takes the
  record when it hands a call out, so a second delivery finds none and is refused in every build.
- **Rule worth keeping — tie a record's life to the thing it describes** (a guard around the wait), rather than to a
  consumer that may never come.
- **Settling only when the closed registration still holds the name** (`soft_state_holders.holds`); a Rust tool that
  registered since is `tool_name_held`. A refused open is refunded to the rate limit.
- **One shared `tools/` prefix watch** for every stream (one `starts_with` per KV write), waking each stream's
  once-a-second "another node provides it" check — any `tools/` write woke every stream; the sixth review narrowed it
  to the written key's name.
- **SDKs:** a malformed stream event is `ToolProtocolError` naming the event, in both SDKs (TS's `sseStream` skips a
  mapper's throw, so the mapper returns it and the loop throws).
