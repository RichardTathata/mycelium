## [2026-12-13] ingest | #974's second review: a stream takes only a name no other node provides; reconnect, churn, ends

- **Same-node capture (I1).** After the first review's fix, `tool_provider` still kept this node's own marked record
  and chose the first sendable by key order, so a stream on a node whose id sorted first took that node's clients' calls
  of a name another node's Rust tool provided. Now (a) an open is refused `409 tool_name_held` while an unmarked record
  of the name from another node is held (`mcp_bridge::other_provider`, a snapshot), and (b) `tool_provider` and
  `tools/list` consider this node's own stream record only when no unmarked record of the name is held at all — the
  gossip race's answer. Test: `a_stream_never_takes_a_name_another_node_provides`, the stream put on the node whose id
  sorts first so key order would choose it.
- **Rule worth keeping — a provider chosen by key order needs a precedence, not only a filter.** Filtering out what may
  not be chosen left the choice among what remains to key order; the stream must rank below every other provider.
- **Flake (I2).** `issued_terms()` is a papaya iteration in no order; a test that `.pop()`ed it revoked an earlier
  call's term half the time. Take the term the call added (a before/after difference).
- **Slots outlive their stream briefly.** `ProvideStreams` keeps a closed stream's slot 30 s (its registration id), so
  the same principal's reconnect displaces a registration the node has not yet withdrawn; the slot also holds the
  registration's handle, so a handler can end a stream whose client stopped reading (bounded channel, `overflowed`). A
  failed takeover restores only a slot whose stream is still open. Opens are rate-limited (60 a minute a principal).
- **The answer window counts from the caller context's `issued_at_ms`**, so a deferred provider check eats into it.
- **SDKs raise the stream's end** (`ToolWithdrawnError`, its reason from `withdrawn`, or `stream_ended`) and type
  `409 tool_name_settling` (`ToolNameSettlingError`, retryable).
- **Docs:** the caller context is unsigned whenever the node has no TLS identity (a `tls` build with `[tls]` unset
  too); the client signature is checked only when the client signed; "its own gateway" includes an embedder's route
  using `rpc_call_as`. The provide tests without `tls` now run under `--no-default-features --features gateway`.
