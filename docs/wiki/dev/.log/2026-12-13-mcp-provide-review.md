## [2026-12-13] ingest | #974's review: a stream-provided tool is its own gateway's alone; takeover, caps, body

- **Cross-node shadowing (critical).** `/mcp`'s `tool_provider` sends a call to the first `tools/{name}/{node}` record
  in key order. A stream on a node whose id sorted first took every gateway's calls of the name — the attack §19 and
  §52 had closed, reopened across nodes. Decided (founder, "Option 1"): **a tool provided through a gateway stream is
  callable only through its own node's gateway.** The record carries `x-mycelium-gateway-hosted` (`src/agent/mcp.rs`,
  `GATEWAY_HOSTED`); `tool_provider` (so the grant door too) and `tools/list` pass another node's marked record over;
  and the tool loop refuses any call whose verified caller context was not dispatched by this node's own gateway
  (`gateway_hosted_tool`, -32601) — defence in depth, and the only protection against a node that predates the marker
  or a member's direct `mcp.invoke`. Cost: the tool is unreachable from other nodes.
- **Rule worth keeping — a record that steers selection across nodes needs a reader-side filter *and* a
  receiver-side refusal.** The filter keeps new readers from choosing it; the refusal holds against old readers and
  against callers that never read the record. Under `tls` the refusal rests on the caller envelope's `via`, which must
  equal the signature-verified sender; without `tls` nothing authenticates the sender.
- **Takeover by the same principal.** `ProvideStreams` (lock-order row 87, a leaf) maps a name to its stream's
  principal and registration. The same principal's new stream registers with `register_written_vacant(.., &[old])`,
  so it becomes the newest at once and the old registration's withdrawal writes nothing; the old stream is sent
  `withdrawn` (`taken_over`) and ends. Another principal still gets `409`.
- **Caps and body.** 16 streams per principal, 256 per node (`429`); the request moved from the query string to a POST
  body of at most 64 KiB, so `413` is reachable (hyper refused a long URI with a bare `414` before).
- **Minor fixes.** The answer window is five sixths of this node's `/mcp` wait, so the caller gets the tool's error and
  the stream its `cancel` before `/mcp` times out; the drop-guard's cancel reason is `cancelled`, not
  `authority_lapsed` (the node cannot tell a caller's cancel from a lapse there); `respond` returns `200` only once the
  handler took the answer (an ack), and a timed-out call first tries to claim its entry, so an answer is never `200`
  and discarded; a stream whose registration a newer one supersedes is told (`withdrawn`, `superseded`) and ends; the
  handler stops waiting at shutdown; a `description` that differs from the schema's own is refused; Python gained
  `arespond_tool` beside the blocking `respond_tool` (the SDK's sync-plus-`a`-prefix convention).
- **Docs corrected:** guide 06 has a table of which check runs in which build and configuration; §218's "nothing
  refused before is admitted now" now states the cost and the mixed-version behaviour.
