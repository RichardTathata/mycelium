# Mandates and authority drain

## What it is

A [mandate](../guide/00-concepts.md#mandate) is one appointment: enumerated operations, no wildcard, under a term and
an epoch. The protected resource checks it inside its own atomic boundary, and once it has installed a newer epoch
nothing authorised only under the old one commits there, whether its holder retries, reconnects or restarts. A
stale mandate is refused as superseded, never as a conflict a retry loop would consume. Work already running keeps
its authority only by its [continuation](../guide/00-concepts.md#continuation) — re-checked on an interval, or run
to a declared limit — and stops when that lapses. A successor's eligibility is decided from verified history, and
unknown history is never eligible ([strict eligibility](../guide/00-concepts.md#strict-eligibility)).

## When to use it, and when not

- **Use it when** one holder at a time may act on a resource (a curator, a scheduler, an operator role), and a
  revocation must stop that holder's writes and running work, not only new calls.
- **Not when** you need an approval for one call: that is a [grant](grants.md), a mandate for one call.
- **Not for authority, a `call:` mandate:** a gateway's cancellation handle for one call it dispatches. No rule can
  require one, and it is verified apart from every other mandate
  ([I4](../plans/identity-and-lifecycle.md#3--rows), row I4, D-1 and D-6).

## Turn it on

This feature is turned on in code, in a build with `gateway` and `tls`.

- [`ExecutionAuthority`](../../src/agent/gateway_authority.rs): verifies a presented mandate; attach it with
  [`with_execution_authority`](../../src/agent/mod.rs), and a call that presents a mandate gets a finding —
  established, refused or unknown — in its action envelope.
- [`SignedMandateGrant::sign`](../../src/mandate/grant.rs) and
  [`SignedRevocationCheckpoint::sign`](../../src/mandate/authority.rs): how the authority appoints and revokes, each **for one
  fleet**, whose id it is given ([guide 21](../guide/21-mandates.md)). What it signed for another fleet counts for nothing here, and
  a node without `[tls]`, which is in no fleet, establishes no mandate.
- [`with_durable_epochs`](../../src/agent/gateway_authority.rs), over
  [`DurableEpochs::open`](../../src/mandate/authority.rs): installed epochs journalled first, so a restart does not
  restore revoked authority.
- [`ResourceAuthority::check`](../../src/mandate.rs): the check a protected resource runs inside its own boundary.
- [`Continuation`](../../src/mandate/authority.rs): how admitted long-running work continues; a declared limit the
  resource does not enforce is not a bound.
- [`eligible_strict`](../../src/mandate/eligibility.rs): a successor's verdict per incumbency rule, from a verified
  term history.
- [`with_provider_enforcement`](../../src/agent/mod.rs): so the mandate is checked at the provider as well
  ([provider enforcement](provider-enforcement.md)).
- [`assess_call`](../../src/agent/gateway_authority.rs): verifies a gateway's `call:` mandate
  ([`PresentedCallMandate`](../../src/agent/gateway_authority.rs)) from the checkpoint carried beside it, and holds
  its scope until the mandate's window ends. Work registered under it stops when its term is revoked. This one needs
  a build with `compliance` as well: the mandate is verified against the gateway's member key, which a node holds
  only there, and without it every `call:` mandate reads unknown.
- `an_installed_epoch_survives_a_restart_as_a_floor`, in
  [`src/mandate/authority.rs`](../../src/mandate/authority.rs).
- `a_revocation_written_during_admission_is_read_or_fed_never_missed`, in
  [`src/agent/call_mandate_tests.rs`](../../src/agent/call_mandate_tests.rs), for the `call:` mandate.

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`curator_handover`](../../examples/README.md#the-capability-matrix): a wiki curator's appointment changes while a
write is in flight, and the single transaction that checks the appointment and moves the content has one outcome.
CI runs it. [`strict_eligibility`](../../examples/README.md#the-capability-matrix) shows a successor refused on
unknown history; [`authority_drain`](../../examples/README.md#the-capability-matrix) measures the stop of running
work.

## What it guarantees, and what it does not

- **Guarantees:** [`authz.execution_authority`](../reference/guarantee-catalogue.md#authz.execution_authority) —
  mandates established and verified at this node; [`authz.durable_epochs`](../reference/guarantee-catalogue.md#authz.durable_epochs)
  — a restart does not restore revoked authority.
- **Not built:** [guide 21 § What this does not establish](../guide/21-mandates.md#what-this-does-not-establish).
  The check-then-act window is narrowed and stated, not eliminated, and the wiki store counts its late writes
  rather than promising none ([what-is-proven § the check-then-act window](../operations/what-is-proven.md#check-then-act-window)).
- **The `call:` mandate's gateway half** ([§110](../guide/deprecations.md)): with
  [`gateway_mint_call_mandates`](../reference/configuration.md#gateway_mint_call_mandates) on, a gateway mints one
  for each protected call it dispatches ([`mint`](../../src/agent/call_issuer.rs)), puts the call on its own disk and writes its
  checkpoint and a signed `window` record before sending it, re-asserts its checkpoint when another value lands at
  its key, and collects the `call/` and `grant/` families past D-5's floor (`max_drain_secs`,
  `grant_retention_secs`). Tests: [`src/agent/call_mint_tests.rs`](../../src/agent/call_mint_tests.rs).
- **Cancelling a call** ([§114](../guide/deprecations.md)): A2A `tasks/cancel`, MCP `notifications/cancelled` at
  `/mcp`, and `GossipAgent::cancel_call` ([`call_cancel.rs`](../../src/agent/call_cancel.rs)) revoke a minted call's term,
  **forward the revocation to the provider the call went to at once** (the cancel-forward, `sys.call-cancel.v1`,
  accepted only from the issuing gateway — `cancel_not_from_issuer` otherwise) and record it on disk beside the
  forward; the caller's acknowledgement waits for the disk, the provider's stop does not
  ([§124](../guide/deprecations.md); identity-and-lifecycle §9 O10). **At the doors the acknowledgement is bounded**
  (§9 O17, [§231](../guide/deprecations.md#231-a-cancels-answer-is-bounded-past-the-bound-it-is-delivery_unknown-and-notificationscancelled-answers-at-once-2440-identity-and-lifecycle-9-o17)): the durable write runs on a task of its own, never dropped, and `/a2a` `tasks/cancel` answers within
  [`cancel_answer_timeout_ms`](../reference/configuration.md#cancel_answer_timeout_ms) (default 5 s) — past it the task
  as it stands, marked `metadata.mycelium.cancel = "delivery_unknown"` ([A2A](a2a.md)); `/mcp` `notifications/cancelled`
  answers `202` at once; the dispatch-side revokes of a call cancelled before it was sent and of a call `not_sent` answer
  within the same bound, counted `revokes_past_bound`. `cancel_call` is not bounded: its receipt exists only once the
  revocation is on disk. A cancel the disk refuses has still been
  forwarded: `cancel_call` answers `NotDurableForwarded` with the provider's class (A2A `-32603`, the task kept — it reads as working in `tasks/get` until `A2A_TASK_TTL`, 300 s), the stop held in memory only. At `/a2a` a send that answers while its cancel is recorded is decided by the provider's answer to the forward: `Stopped` — the stop's, the task `canceled`; `NotRunning` on the term's first forward — the call completed, its result kept, the cancel `-32002`; anything else (a lost answer, `Forgotten` among them) — outcome unknown, the task kept and the cancel answered delivery-unknown (§231; `-32603` before), never *canceled* or *completed* ([§208](../guide/deprecations.md), [§211](../guide/deprecations.md)). `cancel_call` returns a
  `CancelReceipt` whose class is the provider's own answer — `Stopped` only where the agent doing the work promised
  to stop and it ended, `StopRequested` where it had not ended when the provider's wait ran out (an end in that very instant
  included), `Unbounded` where it made no such promise, `DeliveryUnknown` for no answer (never a
  negative), `Forgotten` where the provider saw the call and no longer keeps how it ended (#956). A `not_running`
  is read only from the first attempt of the term's first forward: answered to a repeated cancel or a re-send it is
  `Forgotten`, since the earlier forward may have stopped the work and the provider evicted that stop's record. Tests: [`src/agent/call_cancel_tests.rs`](../../src/agent/call_cancel_tests.rs).
- **After a gateway's restart its calls can still be cancelled**, under `[persistence]`: by the same principal, with the task id or the
  MCP session and request id it used, or by `cancel_call`, for as long as the call's window lasts. Before a call is sent the gateway
  writes one synced entry to a journal of its own ([`call_journal.rs`](../../src/agent/call_journal.rs)): the call's term, its provider,
  its window, and a salted digest of who asked for it under which id, never the names themselves. No member can write there, so a
  member that writes over the call's records in the KV stops no cancel; the gateway writes them again.
  - `tasks/cancel` answers `canceled` where the provider stopped the work, `-32001` where the work had ended by itself, and
    delivery-unknown for anything else. The result of a call from before the restart is lost: `tasks/get` does not find it, and after a cancel whose
    outcome is not known it reads `working`, as the gateway last knew it.
  - An id given to another call after the restart means that call, once that call is on the gateway's disk. One that is refused leaves the
    earlier call its name. A caller with no identity cannot cancel after a restart.
  - Without `[persistence]`, or where the journal cannot be read, only `cancel_call` works, from the KV records, and it does not know the
    provider: the revocation reaches it by gossip. The start is not refused; `GET /stats` `call_journal` and `mycelium doctor` say it.
  - After one failed write the journal takes nothing more: each new call is refused `call_mandate_not_durable` until a restart, and
    `call_journal.open` is `false`. Behind thousands of calls that wait for the disk, a cancel can take longer than its entry may, and is
    answered as not durable; the provider has it all the same.
  - The gateway cancels no call by itself when it comes back. A cancel it had made is forwarded again after each restart, while the call's
    window lasts, since the journal does not say whether the provider heard of it. The provider answers what it did.
  - An entry that the disk took too late to be answered is refused, and its call is not sent, but it is on the disk. After a restart its id
    means that call, which nobody runs, and no longer the earlier call of the same id.
- **No member can hide a cancel from a provider for long** ([`call_cancel_kept_tests.rs`](../../src/agent/call_cancel_kept_tests.rs)).
  The gateway writes the signed revocation at two keys, over the call's checkpoint and at `call/{gateway}/{term}/revoked-{tag}`. Whatever stands at the
  second refuses a call that has not begun, a deletion too, under any rule (cause `barred`). A call that runs is stopped by the gateway's signature
  alone. The gateway writes both again while the call's window lasts: at once, then after 1 s, 2 s, 4 s and so on to 30 s, however often a member writes.
  - `cancel_call` answers `NotStanding`, and A2A `-32603` with `data.reason` `cancel_not_standing`, where the cancel is made and forwarded and the KV does not hold it: the
    store has no room, or a member keeps writing. Asked again it says so again. It is written again meanwhile.
  - A gateway without `[persistence]`, or whose journal cannot be read, does this only until it stops. While the gateway is down nothing is written
    or forwarded again: a member can hide a cancel that has not reached the provider, and the call runs to the end of its window.
  - The `tag` is a hash of the signature on the call's mandate. No record says it, so nobody can write there for a call to come. The gateway and the
    provider know it, and a node that relays the call: that one can end the call, if its write reaches the provider before the call does.
  - Without its journal a restarted gateway does not know the tag: it writes the cancel over the checkpoint alone, or also at the second key where it finds
    an earlier cancel of its own, among the 256 newest records there. A member that copied that cancel to another tag has the copy taken for the
    real one, and the gateway keeps that key instead. Nor does it know the provider, and `NotStanding` says that nothing was forwarded.
  - After a restart the cancels made before go out at once, 64 waiting for an answer at a time. For a call that had finished the answer
    is `Forgotten`: a repeated cancel cannot tell a finished call from a stopped one.
  Tests: [`src/agent/call_journal_tests.rs`](../../src/agent/call_journal_tests.rs).
- **An unanswered cancel-forward is sent again** (identity-and-lifecycle §9 O13, the maintainer's decision of
  2026-11-22): the forward is a best-effort signal on the gateway's outbound queues, which drop a frame when full, so
  the gateway re-sends until the provider answers, on a back-off it paces itself: 500 ms, each gap twice the last, to
  30 s (`CANCEL_FORWARD_RETRY_MS`, `CANCEL_FORWARD_RETRY_CAP_MS`; attempts at 0, 0.5, 1.5 and 3.5 s — **three inside
  *F* = 2 s**, four while the receipt waits), at most 16 attempts (`MAX_CANCEL_FORWARD_ATTEMPTS`; §9 O14, the decision
  of 2026-11-30, [deprecations §180](../guide/deprecations.md#180-a-cancel-forward-is-signed-once-and-re-sent-on-a-back-off-a-provider-answers-an-exact-repeat-from-its-own-answer-2410-identity-and-lifecycle-9-o14)).
  **A re-send is the same signed bytes:** the envelope is signed once per forward and signed again only at 270 s
  (`CANCEL_FORWARD_RESIGN_AFTER_MS`, one cap gap inside the provider's 300 s freshness bound), or for a provider that has restarted (at the end of this point). **The provider answers an
  exact repeat of a frame it verified from its own answer** — given, or still in progress — before its receive
  boundary: no signature check, no new work, the answer by the shared path to the envelope's own `via` only. The match
  is the SHA-256 of the whole frame, and only a frame that verified enters the set, so a forged copy sent first enters
  nothing and never suppresses the genuine cancel; a captured frame replayed is answered only what was already answered;
  only a frame the cancel's own check accepted is remembered, no correlation nonce is answered twice, and a lead whose
  answer never comes abandons its entry so the next copy is processed afresh; a repeat is answered the first answer
  even if state has since moved on (it matters only where that answer was lost); the set is bounded (16 384) and its
  entries expire with the replay window — at the cap the provider behaves as an older one, a lost answer then
  `DeliveryUnknown` and the KV carrying the revocation. Measured structurally: 64 cancels at a
  provider that drains nothing send at most four attempts each by their receipts (ten before), and the provider serves
  exactly one frame per forward once it drains. The lookup runs after the provider's 256-deep subscriber channel, so it
  frees that channel faster but does not widen it; the back-off is what sends fewer. **No attempt after the first** is sent once the call's window has ended — the
  first always goes, and the provider answers it from what it holds — and none once the node is shutting down. One
  forward runs per term: a cancel asked while the term's forward still waits for its receipt joins it; one asked after
  replaces it. The provider holds a repeat idempotently and joins it to the answer already in progress for the term,
  so a re-send is answered what the first attempt is. **What the caller is answered, and when:** the first answer
  within 5 s (`CANCEL_FORWARD_TIMEOUT_MS`), else `DeliveryUnknown`; an answer after that is counted, not reported. A
  re-send's answer stands where the first attempt or its answer was lost. Two edges: a re-send reaching a provider
  that no longer keeps the stop record (the newest 1 024) is answered `forgotten`, and a gateway reads any re-send's
  `not_running` as `Forgotten` — not known, at `/a2a` the task kept (#956, [§211](../guide/deprecations.md)); and a
  re-send reaching a **restarted** provider while unanswered plants its hold there, so a call re-presented later is
  refused `revoked` — better than the crash bound below, which is unchanged for a gateway crash. Before B1's second PR a
  forward delayed in order behind the gateway's own gossip was not made faster (behind a flood of mints the stop was
  inside *F* in 5 runs of 10, the test passing 4 of 10); the forward now also rides the control lane (below). `GET /stats` `call_cancel_forwards` (`attempts`, `retries`, `answered_first`,
  `answered_on_retry`, `answered_after_receipt`, `unanswered`, `superseded`, `joined`, `provider_joined`, `resigned`,
  `provider_exact_repeats`, `provider_exact_repeats_unanswered`, `provider_exact_repeats_not_held`,
  `provider_exact_repeats_promoted`) and three
  counters ([metrics](../operations/metrics.md#contracts-axis--receipts-control-envelope-authorisation)) are the
  evidence on which a lane of its own for control signals is to be decided
  ([ledger](../operations/what-is-proven.md#call-cancel-forward-resent)).
  One that the provider answers as another process than it was signed for, because it has restarted, is signed anew for the process that is there and sent at once
  (`a_cancel_signed_for_the_providers_last_process_is_signed_again_for_the_one_there`, `src/agent/call_cancel_tests.rs`): that takes an answer to this attempt
  in the provider's name, which is not signed, so a false one can cost a few more signatures and no more attempts. A call that only the provider's last process ran is unknown to the one there now: the receipt
  says `not_registered`, or `forgotten`, and not that the call ended (`a_cancel_of_a_call_that_only_the_last_process_ran_is_answered_not_registered`).
- **The cancel-forward rides the [control lane](../guide/00-concepts.md#control-lane)** (B1, `docs/design/control-lane.md`,
  [deprecations §169](../guide/deprecations.md#169-the-cancel-forward-and-its-reply-ride-the-control-lane-a-gateways-cancel-opens-a-second-connection-to-the-provider-2410-b1-pr-2)): each attempt is sent by the shared path and, as the same encoded frame,
  on the gateway's second connection to the provider, so it waits behind none of the gateway's gossip in its writer nor
  behind the provider's reader of it. The provider's answer rides its lane back **only** for a request that passed the
  receive boundary signed as its own sender (`via` is the frame's `sender`); a receive-boundary refusal goes by the shared path only, so a
  forged sender cannot make a provider dial an address of its choosing. **A cancel can now overtake its call** (M6):
  the provider holds the revocation of a term it has not registered, answers `NotRegistered`, and refuses the call
  `revoked` when it arrives. Behind the gateway's own concurrent mints (on main, without #824's group commit: bursts of 460 to 726 mints) the stop came inside *F* in every run that reached the cancel — 10.8 to 35 ms after it, 28 of 30 debug runs and 10 of 10 release runs passing, the two failures in the test's setup before any cancel; behind #824's 12 000-mint flood it is still to be run
  ([ledger](../operations/what-is-proven.md#call-cancel-forward-resent)). **The lane opens with the call's dispatch**, not
  with its cancel (#952, [deprecations §209](../guide/deprecations.md#209-a-gateway-opens-its-control-lane-to-a-provider-when-it-dispatches-a-cancellable-call-not-at-the-calls-cancel-2430-952)):
  the lane's TCP and mTLS handshake, run by the cancel's own frame on a gateway saturated by its own mints, had put
  seconds inside bound 1 (a 2 317 ms connect in a 2 467 ms stop on CI). The warm-up queues nothing and opens a lane only
  beside a connected data writer to the provider. A cancel still meets the connect where the lane was evicted after 30 s
  with no cancellable dispatch to the provider and no frame (warm-ups hold it open while calls keep coming), where there was no connected data writer at the dispatch, or where it is asked before the
  warm-up's connect completes. It costs one more connection per provider a
  gateway sends cancellable calls to, idle-evicted, against the provider's `max_connections_per_source` (allow 2 per node). Tests:
  [`src/agent/call_cancel_lane_tests.rs`](../../src/agent/call_cancel_lane_tests.rs).
- **Not built, for the `call:` mandate:** a receipt on the A2A or MCP wire (by decision, Q2: the doors answer what
  the gateway did). The authority's half and the provider's admission are
  built ([provider enforcement](provider-enforcement.md))
  ([I4](../plans/identity-and-lifecycle.md#3--rows), row I4, *The build*; [§100](../guide/deprecations.md#100-the-execution-authority-verifies-a-call-mandate-a-call-mandate-in-the-first-slot-is-never-established-the-call-key-family-is-owned-2410-identity-and-lifecycle-i4-pr-1a)).
- **A `call:` checkpoint in the KV is verified at read:** a copy its gateway did not sign, or that names another
  call, is treated as absent and counted in `GET /stats` `call_checkpoints_refused`; an older copy written back and
  a tombstone are counted in `call_checkpoints_stale` and `call_checkpoints_missing`. What is left to a member
  ([ledger](../operations/what-is-proven.md#call-checkpoint-replay))
  ([§100](../guide/deprecations.md#100-the-execution-authority-verifies-a-call-mandate-a-call-mandate-in-the-first-slot-is-never-established-the-call-key-family-is-owned-2410-identity-and-lifecycle-i4-pr-1a)).
- **Evidence:** the ledger rows [running work stops](../operations/what-is-proven.md#running-work-stops) and
  [after a revocation every door runs nothing](../operations/what-is-proven.md#revocation-every-door-runs-nothing);
  for the `call:` mandate, [the soak](../operations/what-is-proven.md#call-soak) (10⁵ cancellable calls over two
  nodes, half cancelled while running, run once over a gateway with no `[persistence]`; 10³ on every merge,
  [`src/agent/call_soak_tests.rs`](../../src/agent/call_soak_tests.rs)), [its costs](../operations/what-is-proven.md#call-mandate-carried-checkpoint-cost)
  and [the memory a held window takes](../operations/what-is-proven.md#call-window-memory).
- **What a cancel's forward-first order costs — the crash bound** (§9 O10, stated and tested): the forwarded
  revocation is in no KV until its sync returns, so a gateway that crashes between the forward and the sync answers
  its caller **nothing** — no acknowledgement, not a "not durable" one — and has no record of the revocation after its
  restart; the provider holds it in memory only (D-4), and after a provider restart the call, presented again inside
  its window, is admitted. Such a cancel lasts as long as the provider process that holds it, at most to the call's
  window. A cancel asked again writes it durably, forwards it, and stops the call
  (`a_gateway_crash_between_the_forward_and_the_sync_leaves_no_record_and_a_restarted_provider_admits_the_call_again`)
  ([ledger](../operations/what-is-proven.md#call-cancel-behind-collector)).
- **Closed for the `call:` mandate by §9 O11** (identity-and-lifecycle): the revocation no longer waits a sync per
  synced append ahead of it at the gateway's WAL (PR 1, group commit), and under `sync_mode = "flush"` the gateway's
  connection reader no longer waits on the WAL for each inbound record, so the provider's answer to the forward does
  not queue behind a burst's syncs (PR 2, `deprecations.md` §207). Still open (§9 O13): behind the gateway's own gossip
  flood, best-effort signals other than the cancel-forward and its reply (which ride the control lane) can be delayed
  or dropped; a receipt that misses its window is `DeliveryUnknown`, never a negative
  ([ledger](../operations/what-is-proven.md#call-cancel-behind-collector)).

## Go deeper

- **Guide:** [21, mandates and resource fences](../guide/21-mandates.md), including
  [§ Eligibility](../guide/21-mandates.md#eligibility-unknown-history-is-never-eligible-2240).
- **Runbook:** [audit § 9, Mandate lifecycle](../operations/audit.md#9-mandate-lifecycle--three-endings-recorded-apart).
- **Design:** [`scoped-mandates.md`](../design/scoped-mandates.md) and
  [`authority-at-execution.md`](../design/authority-at-execution.md).
- **Code:** [`src/mandate.rs`](../../src/mandate.rs) and [`src/mandate/`](../../src/mandate/authority.rs),
  [`src/agent/gateway_authority.rs`](../../src/agent/gateway_authority.rs).
