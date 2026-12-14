## [2026-12-13] ingest | The audit guarantees and the seam, resolved on what keeps their promise (#989)

`audit.chain`, `audit.sink` and `ae.authorised_at_seam` move to rev 2 (`deprecations.md` §225; PR
`guarantee-resolution-audit`), applying §223's rule (on [dev](../dev.md): a guarantee resolves on the mode that keeps
its promise, not on attachment).

- **`audit.chain`:** with `[tls]`, `seal_and_write` can fail only at sequence exhaustion — but the store could refuse
  its write (the live-entry cap, or an oversized record) and the seal answered `Ok` with nothing kept. The mode that
  keeps the promise is an uncapped store; a capped node now reads `not_configured`. The seal answers `Err` on a store
  refusal and puts the head back when it is still its own (no gap, unless another refused seal moved the head in
  between — then verification reports a `SequenceGap`; the lead declined a min-seq rollback tracker as a
  review-added mechanism); on `Superseded` it keeps the head (a newer value holds the slot — retrying it would let a
  planted future-stamped value stall the chain) and still mirrors the record, which then exists only in the sink.
  A sink attached after `start()` (no drain) counts its misses; a panicking `export` or an aborted drain does not.
- **`audit.sink`:** no configuration keeps "every record mirrored" (a fixed 4096 channel, a synchronous `export`, a
  drain that stops at shutdown). Decision: the text states the best-effort mirror, and every loss is counted
  (`audit_sink_unmirrored`) — the invariant tested is *mirrored + counted = sealed*.
- **`ae.authorised_at_seam`:** the preflight runs unconditionally only at the doors that call `ae_preflight*`; the
  take, claim and emit doors (`door::decide`) only when an exposure rule selects them; a raw `rpc/call` / `scatter` of an
  unregistered kind is never decided. Lead's decision: narrow the text, not widen the check.
- **The grep** for the seal's callers: `rg -n 'seal_and_write' src` (`GossipAgent::audit`, `http/govern.rs` ×2,
  `http/authz.rs` `ae_seal_reference`, `http/grants.rs`); for the seam's doors: `rg -n 'ae_preflight|gateway_preflight|door::decide' src mycelium-*/src`.
