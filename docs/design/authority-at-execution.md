# Authority at execution (ADR, Boundary H item A1)

**Status:** **adopted and implemented** 2026-09-25 (`src/mandate/authority.rs`;
`ReferenceEvaluator::allowances_without_mandate` in `src/agent/action_evaluator.rs`). Plan:
[`plans/boundary-h.md`](../plans/boundary-h.md) §7 A1 (rev 0.4). It builds on the
[scoped-mandates ADR](scoped-mandates.md) (`ResourceAuthority`), the [AE2 ADR](action-envelope-ae2.md) (tiers), and
the [issuer-binding ADR](knowledge-issuer-binding.md) (P1 verification).

> Posture, once: **stopping new admissions is not stopping admitted work**, and **expiry is not revocation**.
> Authority is re-established at every point where work acts, never inherited from the moment it was admitted.

---

## 1. The problem

Letting a mandate expire stopped **new admissions** wherever a mandate was checked. It did not stop work **already
admitted**:
- a task admitted a second before expiry ran on;
- a queued item dequeued an hour later ran on;
- a retry ran on;
- delegated work could outlive its parent.

A revocation that never reached a disconnected reader was also indistinguishable from "nothing revoked". In
the Hugging Face counterfactual, this was the one thing standing between "stops new work" and "stops the fleet".

## 2. Decision: the five-part contract

| # | Rule | Where |
|---|---|---|
| 1 | Every protected operation requires an established mandate | `ExecutionGate::check` → `NoMandate`; `ReferenceEvaluator::allowances_without_mandate` lists policy holes |
| 2 | Missing or unverifiable authority prevents execution | Unknown revocation standing → `RevocationUnknown` (denied) |
| 3 | Validity is checked **at the execution boundary** | `ExecutionGate::check` re-runs `ResourceAuthority::check` (epoch, scope, window, operation) every time. The gate declares the resource's **AE2 tier**, and `ExecutionGate::strict` refuses an **Advisory** resource |
| 4 | Queued, retried and delegated work keeps the requirement | Call `check` at dequeue and at every retry. `AuthorizedWork::new` clamps to the mandate's window, and `delegate` can never extend the parent's |
| 5 | Long-running work declares a continuation policy | `Continuation::ReauthorizeAt { interval }` or `RunToCompletion { max_duration, enforced }`. `StopContract::drain_bound` gives a bound, or `Unbounded` with the reason: an unenforced duration, an undeclared cancellation latency, or an unconfirmable stop |

**Two measurements, kept apart.** `drain_report` gives **T_admit** (expiry to the last admission) and
**T_drain** (expiry to the last *confirmed* stop). A stop that was requested or acknowledged but never confirmed is
counted as **unconfirmed**, never as stopped.

## 3. Decision: expiry and revocation

**The clock model.** *s* bounds each clock's deviation from real time, so any two clocks differ by at most 2*s*.
Expiry is local: a reader admits while its clock is at or before `valid_until_ms`, so admissions stop within *s* of
the real expiry instant.

**Revocation needs an authoritative freshness mechanism.**
- `RevocationCheckpoint { authority, scope, seq, issued_at_ms, revoked }`, signed by the establishing authority and
  verified through P1. It is issued at least every *I*, **even when nothing is revoked**.
- **The freshness predicate, exactly:** fresh iff `(a − r) ≤ 2s ∧ (r − a) ≤ F − 2s`, where *a* is `issued_at_ms`
  and *r* is the reader's clock.
  - *Safety:* accepted ⇒ real age ≤ *F*.
  - *Liveness:* real age ≤ *F* − 4*s* ⇒ accepted.
- **The profile refuses to start** unless *F* > 4*s* and *I* + *D* ≤ *F* − 4*s* (`FreshnessPolicy::validate`).
- **Replay protection:** the reader retains the newest `seq` per `(authority, scope)`. A lower or equal `seq` is
  `Replayed`, and cannot refresh freshness.
- **Silence is not evidence.** No checkpoint, or no fresh one, means `Unknown`, which is denied. So a partition
  stops protected work, which is the intended failure direction. **When, exactly:** the reader stops once the
  newest checkpoint is more than *F* − 2*s* old **by its own clock**. In real time that is when the checkpoint is
  **at most *F* old** (the safety bound) and **at least *F* − 4*s* old** (the liveness bound), depending on the two
  clocks' errors. *F* − 2*s* is the reader-clock threshold, not a real-time bound. (Corrected 2026-09-25 after an
  external review; the earlier text stated it as a real-time partition bound.)
- **Future-dated:** `a − r > 2s` is refused as a clock fault or forgery.
- **A revocation, once seen, stands** regardless of later freshness, and regardless of later checkpoints that omit
  it: revocation is monotonic. The view keeps every revoked term per `(authority, scope)` apart from the newest
  checkpoint. It kept only the newest until 2026-09-25, when the wiki store's tests found that a later checkpoint
  omitting a term reinstated it.
- **Scope binding:** a checkpoint for scope X says nothing about scope Y.

**Nothing here reads a clock.** Every `now_ms` is the caller's, so the contract replays deterministically and both
clock extremes are testable exactly.

## 4. What this does not claim

- **That every resource uses it.** A1 is the contract a resource applies at its effect boundary by calling
  `ExecutionGate::check`. The **gateway** applies it (§6), so do the **wiki's git store** (§7) and, when enabled, the **provider** (§8). Other
  resources apply it only when wired, and until then keep "expiry stops new admissions" only.
- **Restart** (closure plan C8). The revocation view is in memory, so a restarted reader starts at `Unknown`. It now
  also knows when it started (`RevocationView::started_at`; the gateway marks it at `with_execution_authority`,
  the wiki store at construction), and refuses for freshness any checkpoint issued before then (less 2*s*). A replayed
  pre-revocation checkpoint therefore leaves it `Unknown`, which denies, until the authority's next checkpoint. This
  rests on **checkpoints being cumulative**: each lists every revocation in force in its scope. That is the
  authority's contract, and a reader cannot check it. **Installed epochs** survive a restart through
  `DurableEpochs` (the node-local journal): journalled before they take effect, reloaded as a floor.
  Found by an external review, 2026-09-25.
- **Order.** An authentic revocation counts whatever order its checkpoint arrives in, and even when the
  checkpoint is refused as replayed or future-dated for freshness (fixed 2026-09-25, same review).
- **Timing by deployment.** T_admit and T_drain are measured on a live node (`examples/authority_drain`, §10); the
  same measurement in the confined-fleet cluster is still open.
- **The Cedar adapter.** `allowances_without_mandate` checks the reference evaluator only. The private Cedar adapter
  needs the same check over its own policy.

## 6. Wired at the gateway (2026-09-25)

**The gap.** AE1 gave the action envelope a slot for the enforcement point's finding about a mandate, and the
gateway always filled it with `None`, because it held nothing it could verify. A policy rule that **requires** a
mandate could therefore never be satisfied at the gateway: it always answered `Indeterminate`.

**The wiring.**
- `GossipAgent::with_execution_authority(ExecutionAuthority)` attaches A1's `ExecutionGate` and P2's
  `GrantVerifier`. `offer_revocation_checkpoint` feeds the revocation view.
- In `ae_preflight`, the one function all three doors (`/mcp`, `/a2a`, federation calls) go through, a grant
  presented in `params._meta.mandate` is assessed:
  1. the grant's **holder must be the authenticated caller**, as the auth layer resolved it, never what the request
     asserts;
  2. P2 checks it: issued, entitled by configuration, current, and possessed. The possession proof is bound to
     **this call** by `possession_request(operation, resource, arguments_digest)`, which binds the operation, the
     resource before `@`, and the arguments digest;
  3. A1's gate checks it at dispatch: the resource's epoch, scope, window and operation, and fresh revocation
     standing;
  4. the result is bound as `Established`, `Refused` or `Unknown`, and the envelope's `not_after_ms` is clamped to
     the mandate's window.
- The operation a grant enumerates is `{operation}:{resource before @}`, e.g. `skill.invoke:skill:depot/dispatch`.
  The resolved provider after `@` is not something a caller can know in advance, so neither the grant nor the proof
  binds it.
- **No authority attached: exactly the behaviour before.**

**SDK parity.** `mycelium-py` and `mycelium-ts` accept `mandate=` on `A2aClient.send`/`stream`, and export
`arguments_digest` and `mandate_request_bytes`, so a holder can compute exactly what to sign. The SDKs do not sign.
**Golden vectors** (the canonical arguments digest, and the request bytes) are pinned identically in the gateway's
Rust tests and both SDKs.

**Gates.**
- `gateway_authority::tests`: no presentation binds nothing; a valid grant is established; a grant held by someone
  else is not; a proof for other arguments does not carry; no fresh revocation view means not established; a
  superseded appointment is refused; a revoked one is refused by name; both golden vectors.
- `test_boundary_h_a1_gateway_establishes_mandates_end_to_end`, through the real `/a2a` door with a bearer token
  and a mandate-requiring policy:
  - no grant → not established, and **the skill is never reached**;
  - a valid grant → established, permitted, dispatched;
  - after a signed revocation checkpoint → refused, and the skill is not reached again.
- `mycelium-py/tests/test_mandate.py` and `mycelium-ts/tests/mandate.test.ts`: the same vectors.

**Which clock.** A1's decisions need a clock that moves when nothing else does. The gateway read
`Hlc::current()`, the last value the clock *ticked* to. A node with no event traffic stops ticking, so a check
against `current` sees time stand still: a mandate never expires and a checkpoint never goes stale, which fails
**open**. An external review found it on 2026-09-25, and the fix, `Hlc::decision_now_ms()` (then the later of the wall
clock and the HLC's physical time; since 3.0.0 the highest wall time this node has read, [§312](../guide/deprecations.md#312-a-node-decides-by-its-own-clock-300)), lands separately in #405 (`fix/preflight-reads-a-live-clock`),
covering `ae_preflight`, the caller envelope's `issued_at_ms` and `offer_revocation_checkpoint`. The clock model's
*s* is therefore a bound on the **host wall clock's** error (NTP or equivalent), which a deployment must provide.
The wiki store's `ExecutionGateAuthority` takes the deployment's clock as a closure, and the same rule applies to
it: a wall clock, never a value that advances only on events.

**The audit (closure plan C11).** Every remaining read of `Hlc::current()` was classified. The nonce seen-set's
TTL (seven sites) is a decision that **fails closed** on a frozen clock: entries age slower, so nonces are
remembered longer, never shorter. It stays on the atomic load because it is the per-message hot path. *(Corrected
2027-01-01: it failed open. The eviction's cutoff came from the wall clock, so a nonce marked on a quiet node was old already, and
a flood could have it forgotten at once. The seen-set has a monotonic clock now, `seen::now_ms`.)* The rest are
stamps. `consensus::causal_now_ms` now calls `decision_now_ms`. `scripts/check-hlc-current.sh` (in CI) fails on a
new read that is not classified. The node's confinement report states `clock_sync: Unverified`, since a node
cannot vouch for its own clock. Gate: `test_c11_a_quiet_gateway_still_sees_a_mandate_expire`, where the HLC is
forced an hour into the past and an expired mandate is still refused.

**Not claimed.**
- The gateway is a route-level enforcement point (AE0 §7). An effect reached without passing through it is outside
  this, which is H7's job.
- The member-key view is the live identity view only under `compliance`. Without it, holders and authorities must
  be configured external issuers.

## 7. Wired at the wiki's git store (2026-09-25)

**The gap.** The wiki's mandate fence (`mycelium-wiki::mandate_fence`, scoped-mandates ADR §5) puts one check inside the
git transaction: is the appointment ref still the one this curator was configured with? That stops a **superseded**
curator. It cannot stop the others, because git has no clock it trusts:
- a curator whose mandate has **expired**;
- a curator **revoked** by a checkpoint, when nobody has moved the appointment ref yet;
- a curator that has **heard nothing** from its authority for longer than the freshness bound.

All three kept writing. The queue drained, compare-and-swap retries retried, and a publish pushed commits made earlier
under an authority that had since lapsed.

**The wiring.**
- **The seam** is `mandate_fence::WriteAuthority`, a one-method trait in the wiki's data plane, which has no Mycelium
  dependency. `GitStoreConfig::authority` holds one, and `None`, the default, is today's behaviour exactly.
- **Where it is asked.** `GitStore` asks it:
  - on **every commit attempt**, after the commit object is built and immediately before the `update-ref`
    transaction;
  - before **every push attempt**, including after a splice.

  So a retry, a round drained long after its proposals were queued, and a publish of earlier commits are each checked
  afresh. A commit made under authority does not carry that authority to the shared remote.
- **The implementation** is `ExecutionGateAuthority` (feature `execution-authority`): A1's `ExecutionGate` over the
  curator's mandate, which must enumerate `wiki.write`, plus a `RevocationView` fed by `offer_checkpoint`. The
  deployment supplies `now_ms`, so nothing reads a clock.
- **The refusal names itself.** `WikiError::authority_refused` is neither a conflict (retrying will not help) nor a
  gate refusal (the content is not at fault). The curator therefore **leaves the proposals queued** for a curator
  that does hold authority, and stops the round.
- **It composes with the fence.** The time check is made just before the transaction, and the fence's `verify`
  holds through it. Neither alone is the contract.

**Gates** (`mycelium-wiki/tests/git_store_authority.rs`):
- with no checkpoint, nothing is written, and no commit reaches any ref;
- the plant: with present authority, the same write lands;
- an expired mandate writes nothing, even with a fresh checkpoint;
- a revoked curator writes nothing, and a later checkpoint that omits the revocation restores nothing;
- silence past the freshness bound stops writes (at the bound it still writes, one millisecond past it does not), and
  the next checkpoint restores them;
- a superseded epoch writes nothing;
- a commit made under authority is not published after revocation, and the remote never receives it;
- end to end through the curator, proposals stay queued, not dropped, while there is no present authority, and land
  once the checkpoint arrives.

**Not claimed.**
- `FsStore` takes the same seam since closure plan C6 (`FsStore::with_authority`); it has no appointment fence, so
  there the authority is the whole check.
- The remote's side, which is whether it honours `--atomic` and whether a pre-receive hook re-checks, is unchanged
  from §5 of the scoped-mandates ADR.

**A stated limit: the check comes before the transaction, not inside it** (answered in §9). The authority is asked, then git
updates the ref. Normally that gap is milliseconds, but **normal latency is not a safety bound**: a process that
pauses between the two (GC, swap, a stopped process) can write after its mandate expired, or after a revocation
it would otherwise have seen, by the length of the pause. The fence's `verify` catches only an appointment ref
that moved. `a_pause_after_the_check_is_not_caught_locally` pins this limit as a test, so it cannot be mistaken
for a closed one. Git has no clock this check can sit inside; the closure plan's C9 records late writes after
the fact and moves prevention to the remote's pre-receive hook. (Corrected 2026-09-25 after an external review;
an earlier revision of this section called the gap "not a gap".)

## 8. Wired at the provider (closure plan C3, 2026-09-25)

**The gap.** A provider checked *who* was calling and ran the call. Whether the caller *may* was decided only at
the gateway, so a member calling `rpc_call` directly skipped the decision, and revoking an agent's mandate stopped
it at the gateway and nowhere else.

**The wiring.**
- **Opt-in:** `GossipAgent::with_provider_enforcement()`. With it on, every **protected** RPC the node receives
  (`mcp.invoke`, `skill.invoke`, and any kind in `protected_rpc_kinds`) runs **the gateway's own preflight**, as the
  enforcement point `provider`, before any handler sees it. The node's action evaluator decides, the node's own
  `ExecutionAuthority` verifies a presented mandate (P2 and A1), and the decision goes to the node's evidence journal.
- **Where it runs:**
  - the MCP tool loop, and the bridged external-MCP loop;
  - every `rpc_rx` receiver, so any serve loop in this crate or a companion gets it without calling anything;
  - the SDK serve stream (`/gateway/rpc/serve`), which never streams a refused request.
- **What the call is,** derived as the gateway derives it, so policy and proof mean the same at both doors:
  - `mcp.invoke`: the tool from the payload;
  - `skill.invoke`: the envelope's resource claim (C2 carries it), confirmed as `skill:{ns}/{name}@{self}` for a
    capability this node advertises;
  - any other protected kind: the claim, confirmed as `…@{self}`.
- **Fails closed:** with enforcement on and no evaluator, protected work is refused. A claim that names another
  node, or a skill this node does not serve, is refused before any policy question.

**Gates.**
- `test_c3_provider_enforcement_decides_direct_member_calls`:
  - a direct member call with no grant is refused and the tool never runs;
  - under the member's own grant it runs;
  - after revocation it is refused;
  - a skill claim for another node, or an unserved skill, is refused;
  - an operator-listed kind is refused at `rpc_rx` and the serve loop never sees it.
- The `/a2a` end-to-end test: with enforcement on at the provider as well, an established call passes both doors,
  which shows the gateway carries enough for the provider to verify for itself.

**Not claimed.**
- **`llm.invoke` is not checked at the provider.** The LLM provider loop registers its own receiver, and neither the
  LLM gateway route nor its SDK carries mandates. It is protected on the raw routes (C1) and gated by `llm:invoke`.
- **The provider records its decision, not the execution outcome.** For work served through `rpc_rx`, the handler is
  the application's.
- **A node that is both gateway and provider decides twice** and records twice: two enforcement points, by design.
  A policy that counts calls counts both.

## 9. The check-then-act window, everywhere (closure plan C9, 2026-09-25)

**The limit, stated once.** Wherever authority is checked and then acted on as two steps, a process that pauses
between them acts late by the length of the pause. Normal latency is not a bound: a pause (GC, swap, a stopped
process) has none. No local fix exists where the effect has no clock of its own, so each site takes the strongest
answer available to it: **prevent** at a component with a clock the actor does not control, **cancel** work once it
is running, or **detect** a late act afterwards.

| Site | Check, then act | Answer |
|---|---|---|
| Wiki git store, locally | `authorize()`, then `update-ref` | **Detect.** The store asks again after the commit lands; a refusal is a counted, logged late write (`GitStore::late_writes`) |
| Wiki git store, published | the curator's push | **Prevent.** The reference hook `mycelium-wiki/hooks/pre-receive-mandate-window` refuses the push once the appointment recorded on the mandate ref has expired, by the **remote's** clock |
| Gateway | `ae_preflight`, then dispatch | **Prevent, later.** With provider enforcement on (§8), the provider re-checks when the call arrives, so the gateway's window closes at the provider's check. The provider's own window is the next row |
| Provider | the provider check, then the handler | **Cancel** (closure plan C10) |
| Queued and retried work | a check at dequeue and at each retry | Rule 4 of §2; each attempt has the window of the site it runs at |

**Gates.** `a_pause_after_the_check_is_not_caught_locally` asserts that the late write is **counted**.
`the_remote_hook_refuses_a_push_after_the_appointment_expired` runs the real hook in a bare remote. The plant: a
current appointment admits the same push.
## 10. Cancelling admitted work (closure plan C10, 2026-09-25)

**The gap.** A1 checked authority at admission, dequeue and retry, and `StopContract` modelled a stop, but nothing
stopped a handler already running when its mandate lapsed. Revocation stopped new work; old work ran on.

**The mechanism.** `StopContract`'s `ReauthorizeAt` continuation, made real:
- **Registration.** When the provider check (§8) admits a call acting under an **established** mandate, the
  node's `ExecutionAuthority` registers it as running (`begin`) and returns a `WorkGuard`.
  Registration re-assesses the mandate; if the preflight's permit was decided on an established mandate and the
  re-assessment no longer finds it established (a revocation, expiry or new epoch in between), the call is refused
  as authority not established (`detail` `mandate_lapsed_before_run`; a revoked one as `action_denied`, `mandate_revoked`), nothing runs, and the provider's journal
  records `execution: none` beside the permit. Before 2026-11-07 it ran unregistered, out of the sweep's reach.
  `a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call` is the gate.
- **The sweep.** The agent sweeps running work every `sweep_interval_ms()` (*F*/20, within 100 ms and 5 s), re-running
  A1's check on each item. One sweep catches expiry, revocation, a stale revocation view and a superseded epoch alike.
  The first failed check **cancels** the work.
- **Where cancellation lands:**
  - **MCP tool handlers:** the handler's future is **dropped**, a confirmed stop, and the call answers that its
    authority lapsed;
  - **`rpc_rx` serve loops:** cooperative. `RpcRequest::authority_lapsed()` resolves, and a loop that races it stops
    and answers. A loop that ignores it runs on, and its stop is unconfirmed until it drops the request.
- **Measurement.** Each stop is recorded as requested (the sweep), acknowledged (the work observed it) and confirmed
  (the guard dropped), kept apart as §2 requires. `stop_records()` feeds `drain_report`.

**The drain bound**, for a cancellable handler: the sweep interval, plus *s*, plus the handler's own time to stop.
For a cooperative loop it is that **only if the loop races `authority_lapsed()`**; otherwise it is `Unbounded`, as the
model already says of a continuation that cannot confirm.

**Measured** (closure plan C12). `examples/authority_drain`, run in CI, measures on a live node: calls admitted under a
mandate, the term revoked, T_admit and T_drain taken from the node's own records and checked against
`StopContract::drain_bound`. A first local run: T_drain 25 ms against a declared 300 ms, T_admit none, no unconfirmed
stops. The same measurement in the confined-fleet cluster is open (it needs a node image in that job).

**Gates.** `test_c10_running_work_stops_when_its_authority_lapses`:
- the plant: a sweep with nothing revoked cancels nothing;
- after revocation, the next sweep cancels an MCP handler (its future dropped, the call answered) and a cooperative
  skill (which observes the lapse and answers);
- both stops are recorded with requested, acknowledged and confirmed times.

**Not claimed.**
- **The SDK serve stream does not forward cancellation** to the agent behind it: work handed to an SDK agent is
  unconfirmed. Forwarding it needs an SDK change on both sides.
- **The bridged external-MCP loop is not cancelled**: the external server is outside the node.
- Spawned tasks a handler starts are its own to stop: dropping the handler's future stops only that future.

## 5. Gates

`mandate::authority::tests` (19) and `a1_policy_tests` (1):
- the profile refuses bad parameters and advisory resources;
- safety at the extreme that understates age;
- liveness at the extreme that overstates age;
- a future-dated checkpoint is refused;
- a replayed checkpoint does not refresh freshness;
- silence and partition deny;
- a checkpoint for one scope does not refresh another;
- a revoked appointment is denied, and a later checkpoint that omits it does not reinstate it;
- a revocation in a late-arriving older checkpoint still revokes; a future-dated checkpoint's authentic revocation
  stands, and a forged one revokes nothing;
- a forged checkpoint is not accepted;
- a protected operation without a mandate is refused;
- queued and retried work is refused after expiry;
- delegated work cannot outlive its parent;
- work is clamped to its mandate's window;
- a re-authorising task fails its first check after expiry;
- drain bounds per continuation, and unbounded classes;
- the drain report keeps requested, acknowledged and confirmed apart;
- policy holes (an allowance without a mandate, including through `*`) are reported.
