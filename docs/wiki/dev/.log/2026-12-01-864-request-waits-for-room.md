## [2026-12-01] ingest | #864: a node's own RPC request waits for room, or is `not_sent`

The mints test's `running_count 0 (wanted 1)` (#864; and the two unexplained setup failures at `0b110315`) was a
product defect, pinned by a probe: the client's `mcp.invoke` request, an ordinary best-effort Individual signal, was
dropped at the gateway's shard hand-off to its writer to the provider — full of the gateway's own group-committed mint
gossip — and never retried; the client was told `timeout` (unknown) 30 s later (3 of 8 runs under load). The maintainer
chose option (C) of `docs/design/gateway-own-flood.md`: PR 1 is B-ii — `rpc::call_framed` sends through
`ops::emit_request`, to the target's connected data writer directly, awaiting room up to the call's timeout; a writer
without a socket, or none, falls back to the shard, counted; no queue by the timeout is `RpcError::NotSent`, at the
doors `not_sent` (`-32028`, `503`), the grant's use given back and a minted term revoked. The durable rule: **a sender
may promise a negative only about its own act — "nothing left this node" — and a frame it sends and waits on must not
share a path that drops silently.** A1 (pacing the gateway's own flood) stays Appendix A's row, after O11-2; replies
are PR 2.

Pages: `dev/architecture/runtime-invariants.md` (§ Individual forwarding). Outside the wiki: design
`gateway-own-flood.md`; feature pages `service-calls.md`, `mcp-tools.md`; `operations/what-is-proven.md`
(`#rpc-request-not-dropped`, and `#call-cancel-forward-resent`'s setup failures explained); the plan's §9 O13;
`deprecations.md` §178; `CHANGELOG.md`.
