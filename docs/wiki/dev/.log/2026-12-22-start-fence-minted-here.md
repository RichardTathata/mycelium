## [2026-12-22] ingest | the start fence lifted for a grant request this process minted

**What (#1068, PR 1; `deprecations.md` §249):** the start fence (I7-S PR 2) refused every signed issue for the drift
bound after a start that cannot remember, even on a request the gateway had just created, which stood in the way of
refusing unsigned decisions (identity-and-lifecycle §9 O6). `SpentDecisions` now remembers, in memory only, each grant
request this process mints after its start (`note_minted`, at `gw_grant_request` and the state machine's `await_grant`),
and `fence()` lets a signed issue through when the id carries this start's tag, the request was minted here after the
start, the signed `shown` names exactly the minted block (not the KV record) and `t` is no earlier than the mint less
the drift bound ahead (`lifted_minted_here`). Pages touched: `docs/features/grants.md`, `consent-certificates.md`,
`docs/guide/21-mandates.md`, the plan's §9 O6.

**Durable knowledge:**
- **An HLC tick is not unique across restarts.** The HLC is in memory only, and a peer's stamp can push it up to the
  drift bound ahead, so a restarted node can tick again to a value an earlier process handed out — and with
  `decision_now_ms` it can reproduce that process's expiry too. An id that must mean "minted by this process" carries
  something drawn at this start (`SpentDecisions::start_tag`: the start's time and a `grant/start-tag` seam draw). The
  test pushes a restarted gateway's clock back to the earlier id with `Hlc::force_state_for_tests` and shows the
  earlier signed issue replayed without the tag.
- **"This process minted it" is in-process memory, so the owner-signed rule is not engaged**: no KV record decides the
  lift, and a member's write can neither add an entry nor change the block it is compared with.
- **papaya 0.1.9's `HashMap::retain` aborts under debug assertions** (a misaligned read of a tagged entry pointer in
  `raw/mod.rs`): collect the keys with `iter()` and `remove` them instead.
- **Not built:** a request created on another node (an agent on a member, decided at a gateway elsewhere) stays fenced
  for the drift bound after the gateway's start where it cannot remember; closing it needs the requester to sign it.
