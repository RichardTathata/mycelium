## [2026-12-01] ingest | A gateway signs a cancel-forward once and backs off; a provider answers an exact repeat from its own answer (I4, §9 O14)

The maintainer's decision of 2026-11-30 on #838's finding (re-sends at a flat 500 ms crowding a slow provider's
256-deep cancel channel), with the coordinator's choice of option 1b on 2026-12-01, built.

Durable knowledge from the build:
- **The decision's premise did not hold in the code:** every attempt was framed afresh (`frame_envelope_at` draws
  `id = hlc.tick()` and signs again), so no gateway re-send was byte-identical to anything the provider had verified,
  and a re-send of the same envelope would have been dropped unanswered by the replay window. So the gateway now
  signs once per forward (`rpc::frame_own`, `rpc_call_framed_control`) and signs again only at 270 s
  (`CANCEL_FORWARD_RESIGN_AFTER_MS` = the 300 s freshness bound less one 30 s cap gap).
- **The provider's carve-out from "verify at the receive boundary":** `RpcRequestRx::answers_exact_repeats`, enabled
  only by `call_cancel::serve`. The lookup is before `verify_received`; the remember is after it, signed only; the
  answer is recorded by `rpc::respond` on whatever path replies to a remembered request (`Held`'s second slot), so a
  repeat is answered only the provider's own answer. Answered to the envelope's `via` only, shared path only; a send's
  late lane twin (same correlation nonce) is still a `control_late_duplicates`, never answered twice.
- **Back-off:** 500 ms doubling to 30 s — three attempts inside *F*, four while the receipt waits;
  `MAX_CANCEL_FORWARD_ATTEMPTS` 16.
- **The lookup runs after the 256-deep channel**: it drains it faster, it does not widen it; the back-off is what sends
  fewer. The storm test holds the provider's serve loop (`HOLD_SERVE`) so the channel fills structurally.

Pages: the plan's §9 O14 (closure) and O13 (schedule changed in the open), `docs/features/mandates.md`,
`docs/operations/metrics.md`, `docs/operations/what-is-proven.md` (`call-cancel-forward-resent`),
`docs/guide/deprecations.md` §179 (provisional), `CHANGELOG.md`, [security](../security.md).

**#869's review, round 1 (2026-12-02):** an abandoned lead (its answer task panicked) left an entry every same-bytes
re-send joined and was dropped from, for about 270 s — the lead now carries a guard (`exact_repeats::Lead`, in
`rpc::Held`) that abandons the entry when its last copy drops unanswered, waking its waiters; the next copy is
**promoted**, yielded past the receive boundary, because the replay window has already admitted those bytes and the
"full path" would drop them. Also: only a frame `admit` accepted is remembered (signed junk no longer fills the set),
no correlation nonce is answered twice (32 per frame, then dropped), and the sender check comes before the twin check.
