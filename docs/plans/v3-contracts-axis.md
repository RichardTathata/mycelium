# Mycelium v3.0 — the contracts axis: roadmap and implementation plan

**Status:** **delivered — all eight items shipped across v2.5.0 → v2.12.0**, wire v12 unchanged; §10 is the
state of play and §10.2 names the four things that remain (none blocked on unwritten code). Adopted plan —
**approved by the reviewer as the strategic baseline at rev 1.2** · rev 1.3 records their four implementation requirements · rev 1.4 adds §12, the delivery surfaces · rev 1.5 adds item 3's two gates and §13 · rev 1.6 adds the RA slice (§6.7, D29–D32) and records `mycelium-reason` 0.6.2 · rev 1.7 adds the *identifiers in paths* rule (§9) · **rev 1.8, 2026-09-09** records §13's second question — reversible components and the three scopes of undo (§§13.4–13.5, D33–D35) (§11 lists changes) · **rev 1.9, 2026-09-12** adds the authorisation and evidence slice (§6.8, D36), requested by the project owner · **rev 1.10, 2026-09-13** pulls a **thin AE slice (AE-T)** forward to Phase B with the gateway as the first, declared enforcement point (§6.8, D37–D38) · **rev 1.11, 2026-09-13** restores the **coordination sense of "contract"** — the thesis in §1.2 and the **commitment companion** (contract net) in §6.9, D39 · **rev 1.12, 2026-09-13** brings §12 (delivery surfaces) up to date with revs 1.9–1.11: AE, AE-T and CN examples, chapters, runbook rows; the decks lead with the wedge · **rev 1.16, 2026-09-24** records **D40** — *supersede, do not reverse*: §13.4's own replacement transaction smuggled a scope-3 promise, and "drain" has no terminal condition where resolution is by need · **rev 1.15, 2026-09-23** rewrites §10 as the delivered state (the queue it replaced was nine releases stale) and records two structural corrections: items 2/3/4/5 shipped in core, not as companions · **Owner:** Mycelium maintainers · **Version of record:** this file
(`docs/plans/v3-contracts-axis.md`); `ROADMAP.md § v3.0` carries the index and points here.

**Provenance.** On 2026-09-05 an external reviewer (a) found five defects in v2.4.1 — three P1 persistence
faults, an unauthenticated tool-invocation surface, and a blocking async path — all fixed and released the same
day (v2.4.2, v2.4.3, `mycelium-py` 0.2.4, `mycelium-ts` 0.1.1); and (b) proposed **six enhancements** for the
next epoch, each with a seven-PR implementation plan. Those six documents are vendored unmodified under
[`docs/plans/external/`](external/) with attribution. This document is *our* plan: what we adopt, what we
decided differently and why, how the six compose, and the order we will build in. Every divergence from the
reviewer's text is marked **⚠ Divergence** and collected in [§7, the decision register](#7-decision-register).

**"v3.0" is a roadmap epoch, not a version.** The released substrate is `mycelium` **2.12.0** (wire v12, PREV 11).
Nothing in this plan changes the wire. **The one compatibility rule, used throughout (rev 1.3):** *ship compatible
additions on 2.x; assess any incompatible public-API or protocol change on its merits* — §4.2 names the one
*protocol* candidate; §9 states the rule for public types. Deliverables ship as companion crates on their own version lines and as
additive core APIs on the 2.x line.

---

## 1. Why this axis, and its posture

### 1.1 The evidence that motivates it
The snapshot/WAL race fixed in v2.4.2 was **deterministic on a single-thread runtime, shipped in every release
with persistence, and invisible to a suite of ~800 tests** — it was found by an external probe. The `>=`
quorum acknowledgement (`set_with_min_acks` counts *any newer* peer write as an ack, and no ack says anything
about disk) is a second overclaim of the same family, still live. `/mcp` invoked any cluster tool *with the
node's own identity* for any unauthenticated caller. The common thread: **the substrate had mechanisms whose
contracts were stated by folklore, not by executable tests.** This axis makes the contracts explicit and gives
the project a way to attack them before a reviewer does.

### 1.2 What it is
Six items, in the reviewer's numbering (kept so the external documents cross-reference cleanly):

| # | Item | One line | Kind | First deliverable |
|---|------|----------|------|-------------------|
| 1 | **Contracts** | typed receipts for what an acknowledgement means; one complete external-effect adapter | core (additive) + companion | contract ADR + regression floor |
| 6 | **Deterministic replay** | run production decision logic under controlled time/RNG/scheduling/storage; replay a failure from a bundle | core seams + `mycelium-sim` | nondeterminism inventory + trace schema |
| 2 | **Federated domains** | a domain = one independently admitted mesh; federation = explicitly exported services over an authenticated edge protocol | companion `mycelium-federation` | domain ADR + two-mesh harness |
| 3 | **Knowledge layer** | claim · observation · assessment · acceptance as attributable records; reader-specific acceptance | companion `mycelium-knowledge` | contract ADR + typed records |
| 4 | **Adaptive stability** | a shared admission contract for every governor; strict budgets as allocated rights | agent-layer interfaces + `mycelium-control` | ADR + actuator inventory + fixture contract |
| 5 | **Scoped mandates** | authority checked by the protected resource, never inferred from a role advertisement | wiki + consensus + companion | ADR + exhaustive wiki mutation-path inventory |
| 7 | **Gateway caller identity** *(rev 1.2, near-term)* | every gateway-originated call carries the client's identity to the provider; the node never acts *as itself* on a client's behalf | core gateway (additive) | `GatewayCaller` context on rpc/scatter/propose/tool-call |
| 8 | **Threat model rev 2** *(rev 1.2, gate)* | foreign principals, authenticated-but-abusive clients, evidence confidentiality, a compromised former holder | `docs/threat-model.md` | one revised document cited by items 2, 3, 5 |

**Two senses of "contract", and which one this axis serves *(rev 1.11)*.** The v3.0 epoch began with
*programming by contract rather than by specification*: an application is not a workflow someone writes, it is
what emerges when participants coordinate through a shared medium under contracts — the tuple space (Linda),
the blackboard, and the **contract net** (announce a requirement · receive offers · award to one acceptor ·
receive a report). Two of the three shipped in v2 as companions; the third never got a slot. The items above use
"contract" in a second sense — what an acknowledgement, an identity or a mandate *proves* — and that sense
captured the axis's name. The relation between them is the point of the whole programme: **the verification
contracts exist to make the coordination contracts trustworthy.** A contract-net award is only a programming
model if the award is a receipt (item 1), the acceptor's authority is checked where the work happens (items 5,
7), and the arrangement can be replayed (item 6). §6.9 gives the third coordination model its slot; §13.2 is the
same idea stated as a hypothesis.

### 1.3 Posture: the rules every item obeys
These are the philosophy's litmus tests applied once, so the six entries do not each re-argue them.

1. **Substrate untouched.** No item conditions signal propagation or KV replication. Core changes are limited to
   (a) *honesty* fixes — what an ack means, what a receipt carries — and (b) *seams* — clock/RNG/filesystem
   injection points. Both are additive on the 2.x line.
2. **Composition before primitives.** Each plan was reconciled toward existing pieces: the durable log verb, leased
   consensus slots and the commit-HLC fencing token, the schema registry, the guardrails strength tiers, the A2A
   and OIDC edges, the egress policy. A new primitive needs a written argument that composition cannot express it.
3. **Prevention is permitted in exactly three shapes — and never taught to Layer I.** The hot invariant is
   *detection, not prevention*. Three items introduce prevention; they are admissible because each is
   (i) **requested by the caller as a contract** (a required-sync write that refuses when persistence is off),
   (ii) **enforced at the resource the caller already trusts** (a mandate checked inside the store's own atomic
   boundary), or (iii) **an opt-in profile with a declared promise strength** (allocated rights, `enforce-allocated`).
   Every prevention mechanism states its strength in the guardrails crate's tier vocabulary
   (`HardPrevention` / `SelfImposedPrevention` / `SelfImposedTransition`).
4. **Expressible ≠ supported.** A contract, a decision, a boundary exists when a CI-tested example or gate exercises
   it. Each item's decisive demonstration ships as a gallery entry at the coop/blackboard bar, or it stays a claim.
5. **Roles evaporate; authority expires; attribution does not.** Every role this axis introduces — gateway, curator,
   holder, observer — carries an expiry, and its authority is recomputed, not inherited, on renewal. Three lifecycles
   are distinct and never conflated: the *permission to issue new statements* (expires with the role), the
   *evidential freshness* of an existing statement (expires on its own validity), and the *historical attribution* of a
   statement (never expires — an observation keeps its provenance after its observer's appointment ends).
6. **A named mechanism is not the composed guarantee.** Consensus, a lease, a CAS, a signature — each proves what it
   proves and no more. Every composed guarantee in this plan is established by an explicit safety argument *and* a
   replay/CI gate, never by the presence of an appropriately named primitive.

### 1.4 How this is the philosophy's own trajectory
The axis is not an import. Item 5's term/epoch split with incumbency rules **is Property 6** (the mandate-TTL
principle) made structural. Item 5's handover journal and item 3's provenance records **are Property 7**
(epistemic symmetry: causal history replicated, not just current values — the failure mode the philosophy says
TTL alone cannot fix). Item 2 is the **subsidiarity table's third row** — the higher layer invoked only for
cross-boundary problems local governance cannot resolve, and *never* by merging the villages. Item 1 is
subsidiarity applied to consistency: *coordinate only where the application's invariant requires it.* Items 4
and 6 are the *legible emergence* commitment carried into control and verification.

### 1.5 What this changes strategically
The v3.0 epoch had one axis — the companion/DX axis (`mycelium-reason`, `mycelium-guardrails`, the pattern
gallery), shipped July 2026. This adds a second, and moves the epoch's centre of gravity from *coverage and DX*
to *contracts and verification*. That is a deliberate response to §1.1. The gallery discipline is unchanged and is
what each item's demonstration must meet.

**The wedge is the gateway, not the fleet *(rev 1.10)*.** Enterprises will not rewrite their agents onto
Mycelium to trial governance. They will put a gateway in front of the MCP tools and A2A endpoints their agents
already call, and Mycelium already fronts both. **"Enforce your remits where the agents actually act"** is the
entry sentence; the full fleet story (allocated rights, resource fences, federation) comes after, from the same
components. AE-T (§6.8) is this sentence made runnable, and §12's decks lead with it.

---

## 2. The map: dependencies and order

| Item | Depends on | Provides to |
|------|-----------|-------------|
| 1 Contracts | — (Phase 0 done: dir fsync, read-back abort, honest WAL acks) | 6 (durability oracle receipt) · 2 (effectful retries) · 3, 5 (durable evidence/proposals) · 4 (actuator receipts) |
| 6 Replay | — | 4 (the combined-feedback harness = replay stage 6) · 5 (scenario B = the decisive handover test) · 3 (clock seam for expiry timers) |
| 2 Domains | 1 (only for effectful profile) | 5 (cross-scope mandates need explicit recognition) · 4 (future allocation scope) |
| 3 Knowledge | 1 (receipts) · 6 (clock seam) | 5 (optional provenance refs) · 4 (optional observation provenance) |
| 4 Stability | 6 (harness) · 1 (action-ID / unknown-outcome conventions) | — |
| 5 Mandates | 1 (receipts) · 6 (scenario B) · 2 (cross-scope, later) | 3 (adoption decisions, later) |
| 7 Gateway caller identity | — (standalone; Phase A) | 2 (the federated-caller adapter is this, across a boundary) · 5 (who invoked a mutation) |
| 8 Threat model rev 2 | — (document; Phase A) | 2, 3, 5 (each PR 1 cites it) |
| **RA** Resource accounting *(slice, rev 1.6)* | 1 (receipts, identities) · 7 (caller context) · 4 (rights ledger — RA1 after 4·PR1) · 6 (seams) · 2 (federated variant only) | a read plane for cost evidence; item 4's first externally-priced dimension |

| **CN** Commitment companion — contract net *(rev 1.11)* | 1·PR2 (receipts, `operation_id`) · existing signal / `append` / lowest-wins election · 5 (mandate check at award, when available) · 3 (signed acceptance, when available; a plain signed KV record before that) | the executable form of §13.2; the third coordination model beside tuple space and blackboard; the gallery entry §13.3's four-arm harness runs on |
| **AE** Authorisation and evidence *(slice, rev 1.9)* | 1/5/7 (identity, receipts, resource fences) · 4 (allocated bounds) · 6/8 (replay/threat model) · 2 (cross-domain variant) | protected action contract and attributable execution/outcome evidence; §6.8 phase gates |

**Order.** Items **1 and 6 first, together**: one states what must hold, the other attacks it. Then **2** as the
structural investment. **3, 4, 5** follow as companions above the substrate, each once its dependencies' first
releases exist. Within each item, the first two-to-three PRs are the usable release; the rest are gated on
demonstrated semantics.

**Phases with exit gates** (no calendar estimates — the reviewer was right that none is justified before each
ADR):

| Phase | Contents | Exit gate |
|-------|----------|-----------|
| **A** | **RA0 (done: reason 0.6.2)** · 1·PR1–3 (ADR, identities + receipts incl. `operation_id`/`attempt_id`, required local sync) · 6·PR1–4 (inventory, kernel, persistence adapters, WAL/snapshot scenario) · the cooldown parameter (4, standalone) · **7 gateway caller identity** · **8 threat model rev 2** · **V1 the nightly scale runner green** · **V2 on-disk golden fixtures in CI** | typed local durability usable from Rust; the WAL/snapshot race replays from a bundle and its merge-removed witness fails; **item 7's four negative cases + the `authorized_callers` gate pass in CI and the secure profile refuses legacy dispatch**; **item 8 published and cited by items 2/3/5's PR-1 ADRs**; **V1: three consecutive green nightlies (`resilience` + `entries`; `scale` classified)**; **V2: every released WAL/snapshot format replays in CI** |
| **B** | 1·PR4a (exact-identity ack on the existing quorum path) · 1·PR4b (persisted-by-peer protocol) · 2·PR1–3 (domain profile, trust bundles, filtered catalogs) · **AE-T T1–T4 (the thin slice, rev 1.10)** | `set_with_min_acks` acknowledges the *exact* payload only; **a peer that acknowledged persistence holds the record across its own crash/restart** (a crash-before-ack peer does not count); two meshes discover selected exports without merging; **AE-T: scenario 2 runs end-to-end locally against the stub consumer with the gateway as the sole, declared enforcement point** |
| **C** | 1·PR5–7 (effects companion, tuple-space consumer, SDK parity) · 2·PR4–7 (calls, gateways, partition, example) · 3·PR1–3 · 5·PR1–2 · **RA1–RA3** (after 4·PR1) · **CN1–CN3 (the commitment companion, rev 1.11; may begin after 1·PR2)** | the adversarial release demos of 1 and 2 pass in CI; **RA3: crash after ingest-before-ack replays safely, a retention gap is explicit**; **CN-gate: the redistribution demo re-run under contract net — announce, offers, one award, one receipt, one assessment — with the award replayed and a double-award witness that fails** |
| **D** | 3·PR4–6 · 5·PR3–6 (on replay scenario B) · 4·PR1–5 · 6·PR5–6 · **RA4** | evidence-aware resolution and curator handover both replay deterministically; **item 3's semantic gate: misleading evidence cannot erase a conflicting observation, refresh expired evidence, or confer authority (three replayed negative cases, rev 1.5)** |
| **E** | 3·PR7 · 4·PR6–7 · 5·PR7 · 6·PR7 · **RA5–RA6** | combined-feedback scenario green; shadow-mode rollout documented; **RA6: two budgeted domains keep working while the consumer is disconnected and reconcile without double counting** |

*(rev 1.4)* Every phase exit also requires the **§12 alignment gate** for the items it ships: the gallery entry,
the doc-coverage row with no missing cell, the runbook rows, and — at A and C — the re-linted decks.

---

## 3. Item 1 — Contracts

**Adopt.** Four receipts kept strictly separate: *local application* (applied / superseded under LWW) · *local
sync* (the exact operation crossed the local persistence barrier) · *replica sync* (named distinct peers, origin
excluded, persisted that exact operation) · *destination commit* (the destination committed the business change
**and** its dedup result in one transaction). Every operation gets a caller-generated identity before dispatch,
stable across retries and worker replacement; same id + different content is a conflict; a timeout returns partial
evidence or *uncertainty*, never "nothing happened". One effects companion with a transactional reference
destination; one tuple-space consumer with effect recovery; HTTP/py/ts parity. The reviewer's ordering.

**Verified against code (2026-09-05).** `WalMsg::Append { force_sync }` exists since v2.4.2 — PR 3's mechanism is an
API exposure, not a redesign. `kv_quorum.rs::observe` counts `timestamp >= write_ts` from any peer — the overclaim
is real. The snapshot path lacked a directory fsync — fixed 2026-09-05 (#183).

**Sequence.** PR1 ADR + regression floor · PR2 operation identity, typed receipts, failure vocabulary · PR3 required
local sync + retained operation status · **PR4a** exact-identity ack on the existing quorum path *(done 2026-09-15; it also measured that the path can establish nothing — §8, ADR §1a)* · **PR4b**
persisted-by-peer protocol *(done 2026-09-15 — the origin asks rather than watches; §10.12.15)* · PR5 effects companion + SQLite reference destination · PR6 tuple-space consumer ·
PR7 gateway/SDK parity. PRs 2–3 are the first usable release.

**⚠ Divergences.**
- **Ordering of the strong path.** Reviewer: persist → sync → apply. We keep v2.4.2's *apply → persist* as the
  invariant and permit persist-first on the strong path **only because the snapshot's WAL-tail merge holds**; the
  ADR states that dependency and a test pins it. *Why:* two write orderings drifting apart is how the race shipped.
  **Rev 1.1 — the application-visible half.** The orderings are not only a snapshot detail: an apply-first operation
  is *observable* (readers, subscribers, effects) before its sync can fail, so a caller receiving a durability
  failure cannot infer that nothing happened. The ADR defines, independently, for each receipt kind: when the value
  becomes visible · when the exact operation becomes durable · whether subscribers or effects may run before
  durability · what remains true after a synchronisation failure. Both orderings may have legitimate contracts;
  they may not silently share one meaning.
- **`persisted` becomes a representational tri-state (item 1, PR 2) — additively (rev 1.3).** Today it reads `true`
  when persistence is unconfigured. Replacing the public `bool` field with an enum is **not** additive under Rust's
  compatibility rules; the migration is a **new** field/result representation (`local_durability: LocalDurability
  { OnDisk, Failed, NotConfigured }`) beside the old one, `persisted` kept and `#[deprecated]` on 2.x, gateway JSON
  gaining the new key beside `"persisted"`, SDKs exposing the new state (they already model absence). Removal is a
  §6.6 ledger entry.
- **PR 4 split.** Reviewer: one "explicit peer persistence service" PR. We split 4a/4b. *Why:* 4a fixes a live overclaim
  on a shipped API in a few lines; 4b is a new protocol (negotiation, authenticated peers, failure-domain metadata,
  status retention) and the bulk of the plan. Pulling 4a forward is the honest priority.
- **Directory fsync is Phase 0, not a caveat.** Done.
- **Reconcile with a prior "declined" decision.** `docs/design/exactly-once-effect.md` declined to extract the
  claim/ack/requeue shape as code, with evidence. The effects companion adds destination-side dedup — related but
  distinct; the ADR must say why this extraction is justified when that one was not.
- **Additions the plan lacked:** a core API to submit a *pre-stamped* update (retries must not tick a fresh HLC);
  a mapping of the existing at-least-once primitives (`emit_reliable`, mailbox, tuple-space lease) into the receipt
  vocabulary; citation of in-tree prior art (the wiki's idempotent bulk ingest; the v2.4.0 exactly-once work-
  distribution proof) stating what a SQLite destination adds.

---

## 4. Item 6 — Deterministic replay

**Adopt.** A `mycelium-sim` harness with three modes — *exploration* (seeded schedules + faults), *exact replay*
(pinned build, stop at first divergence), *scenario replay* (same causal workload against changed code) — because a
seed alone is not a durable reproduction artefact. Production decision logic runs unchanged behind replaceable
adapters: monotonic and wall clocks separately, named RNG streams, scheduling/channel readiness, network, storage
(volatile bytes · durable bytes · directory entries distinct; process death ≠ power loss; write completion ≠ sync),
external work. Failure bundle + minimisation. First scenario: the WAL/snapshot race as a controlled schedule with a
merge-removed witness that must fail; then partitioned ownership handover (item 5's decisive test); then interacting
governors (item 4's harness). The reviewer's ordering.

**Verified.** The storage section already paid for itself: it flagged that the v2.4.2 merge's read-back mapped a read
error to an empty tail — a real data-loss path, fixed the same day (v2.4.3). Entanglement measured: HLC reads
`SystemTime::now()` at one site (a clean seam); `persistence.rs` holds ~25 `tokio::fs` calls in one module (the
right first target); `tasks.rs` ~6 `fastrand` + ~6 timers; `connection.rs` ~9 `Instant::now`;
`membership_governor::decide` and `tuning_governor::gate` are already pure.

**Sequence.** PR1 nondeterminism inventory + coverage map + trace schema *(done 2026-09-13)* · PR2 event kernel + clock/RNG interfaces +
record/replay *(done 2026-09-16 — `mycelium-sim`; the gate is the same-length/different-content divergence test, and the crate was gated in `make check` and CI from its first commit)* · PR3 storage/channel adapters + WAL writer seams **+ the static forbidden-call check** · PR4 WAL/snapshot
scenario + fault sweep + witness · PR5 handover (on item 5's real code) · PR6 interacting governors *(done 2026-09-18 —
`src/control/scenario_c.rs`, a schedule sweep over the three governors' shipped decisions; what it does not prove is in
the ADR's §5 note)* · PR7 CI corpus + tooling *(done 2026-09-18 — the checked-in scenario A bundle and its gate, which
replays it on the running machine and compares a fresh recording effect for effect; the recorder is the tooling, the
minimiser is not built)* · **the scheduler seam's first arm** *(done 2026-09-19 — `pause_clock_for_replay`: each recorded wait taken on tokio's paused clock, so a whole node's tasks keep their recorded order; CN2's pin flipped into the claim, §3.1.1 of the inventory)*.

**⚠ Divergences.**
- **Inventory additions.** Papaya `compute` CAS retries (the wiki's recurring race family) cannot be represented by a
  one-transition kernel — the coverage map assigns them to Loom/real-thread tests explicitly. `AHashMap` iteration
  order is per-process random except where the store fixes the seed (consensus voter maps iterate randomly).
  Clock injection must reach `causal_now_ms` lease-expiry reads in consensus, not only the HLC.
- **Static check moves from PR 7 to PR 3.** *Why:* without it the seams erode while the harness is built.
- **The witness is a `cfg(test)` toggle**, not a manual edit (the 2026-09-05 fix was verified by hand-disabling the merge).
- **Bundle format ships light first — but sufficient for *exact* reproduction from PR 2**: build identity, configuration,
  initial state (disk images / fixtures), the choices trace (scheduling, time, RNG, faults) and every external input
  are captured or reproducibly derived; boundary-event views and checkpoints follow when a real failure needs them.
  Exact replay **detects divergence** (each requested effect is checked against the recorded next effect) — it never
  merely consumes the same seed.
- **4.2 — the `3.0.0` candidates.** Nothing here changes the wire. The only *protocol* change anywhere in this axis is a
  *later* authenticated, domain-bound SWIM/handshake (item 2's deferred milestone). A substrate major can also be
  triggered by an incompatible *public-API* change; each such change is assessed on its merits under the one rule
  (header), and none is planned — every public change in this axis is designed as a compatible addition with the
  old surface deprecated (§6.6, D24).

---

## 5. Item 2 — Federated domains

**Adopt.** A domain is one independently admitted gossip mesh (its own membership, replication, dissemination,
policy, electorate); federation connects explicitly exported services between meshes over a separate authenticated
protocol and never joins the transports — foreign nodes never enter membership, native `cap/`/`grp/`/`sys/`/
`consensus/`, anti-entropy state or a quorum. `DomainId` + signed `DomainDescriptor` + revisioned `DomainPolicy`;
three trust relationships kept apart (membership · federation identity · service authorization); allowlist catalogs
as attributable per-gateway observations; a distinct `RemoteCapability`; origin preserved to the provider through a
federation-aware adapter; ≥ 2 replaceable gateways with no federation leader; failover only for repeatable exports;
`DeliveryUnknown`; fixed per-gateway quota slots; on disconnect discovery expires and calls fail explicitly, issued
authority lasts only to its expiry, reconnect refreshes before new work and never merges. `cluster_name` stays a label.

**Verified.** SWIM control datagrams are **unauthenticated UDP** (`swim.rs` signs nothing) — "disable SWIM in the enforced
v1 profile" is grounded. Intra-domain admission is a per-node CA `RootCertStore`. The `mycelium-agentfacts` crate + guide 17 are
the starting point *(anchor corrected 2026-09-13: there is no `federation_facts.rs`)*. `FACTS_PREFIX` is the full board the plan says not to export by default.

**Sequence.** PR1 domain ADR + enforced profile + two-mesh harness · PR2 identity, trust bundles, typed policy, vectors ·
PR3 filtered catalogs + remote resolver · PR4 authenticated unary calls + provider adapter · PR5 two-gateway operation,
budgets, outcomes · PR6 partition/reconnect, revocation, rotation · PR7 example, SDKs, diagnostics, docs · **PR8 the
transport's first arm** (edge + client + the two-mesh test with bytes crossing — landed 2026-09-18; record §13) · **PR9
the gate's choreography** (enforced profile, two CAs, lose/replace a gateway, sever, work locally, change the grant
mid-partition, reconnect; the traces leg from the connection tables — landed 2026-09-18: **the gate is met in its
in-process form**) · PR10a the signed catalogue reply · **PR10b the two-mesh Docker suite** (process isolation +
`docker network disconnect`; `make test-federation`, CI job `federation` — landed 2026-09-18: **the release gate is
met without a caveat**) · PR11 SDK verbs + a hostile network + more than two domains. Release gate:
the two-mesh demonstration — discover, invoke, lose a gateway, sever every link, keep working locally, change permissions
mid-partition, reconnect, and prove from membership tables, consensus state and traces that the meshes never merged.

**⚠ Divergences.**
- **Compose with the A2A adapter before defining a second call protocol.** `/.well-known/agent.json` + `/a2a` is the
  standards-based inter-agent invocation edge already shipped. Either the federation call *is* A2A with domain-bound
  origin credentials, or the ADR states why `POST /federation/v1/call` must exist. *Why:* two invocation edges with
  different auth models is the drift the gateway-auth fixes just cleaned up.
- **Reuse the OIDC verifier's cryptography — not its trust policy.** `jsonwebtoken`, JWKS refresh and the algorithm
  allowlist are shared; federation objects carry their own issuer, audience, object-type and authority rules, so a
  token valid for one purpose is never valid for another through shared verification code. **Extend
  `EgressPolicy`** (`allow_hosts`) for the source-side rule; **AgentFacts stays the public well-known descriptor** via
  a filtered builder. *Why:* three existing mechanisms, three proposed duplicates — reuse the code, not the trust.
- **No `federation/` KV prefix — as an explicit invariant.** Foreign observations live in the companion's cache. The
  wiki lint's namespace sweep checks it.
- **Our own correction.** We had recorded domains as "the one item likely to touch the wire". Withdrawn: v1 federates over
  HTTPS at gateways (separate roots + SWIM off) and leaves the wire untouched.
- **Process isolation is the example deployment's claim, not the library's.** The plan says so; we hold it in every doc.
- **The NANDA boundary (rev 1.3, D25).** The AgentFacts companion already is Mycelium's NANDA edge: self-certified,
  publicly fetchable, pulled by a quilt, deliberately un-gated, NANDA's field names isolated in one serializer.
  Federation must not become a second discovery edge: the `DomainDescriptor`'s **public** subset is an AgentFacts
  profile (no second well-known), trust bundles stay **bilateral operator configuration** (no registry, no TRS),
  and item 3's assessments reach AgentFacts `certification` only through explicit export projections. NANDA =
  what a domain says about itself, verifiable by any fetcher; federation = who may invoke what, between partners.
  If NANDA later standardises attestations or cross-registry federation, we adapt the projection — edges are
  adopted, not competed with.

---

## 6. Items 3, 4, 5 — the companions above the substrate

### 6.1 Item 3 — Knowledge layer
**Adopt.** `mycelium-knowledge`: four record types — claim · observation · **assessment** (judging is not recording) ·
acceptance decision — as signed immutable records with explicit links (`supports` · `challenges` · `derived_from` ·
`supersedes` · `retracts` · `adopts`); an issuer retracts only its own statements; gossip KV carries bounded signed
discovery heads (`knowledge/head/{issuer}/{stream}`), records and evidence live in an authorized store, so LWW moves a
pointer without erasing competing statements and equivocation is preserved, never HLC-resolved; evidence-aware
resolution wraps `resolve_for_caller` (native gates first, then bind to the exact release, verify/classify, evaluate a
deterministic reader policy, return `Accepted` / `Rejected` / `InsufficientEvidence` / `Conflicted` **with reasons**,
compose with load/locality; evidence never grants what authorization denies); competence stays contextual (no reputation
scalar); identity ≠ independence (reader-configured control groups); missing evidence is uncertainty; expiry and
correction are active with a dependency index; refreshing an advertisement never refreshes evidence. Deferred:
aggregated reputation, inferred independence, mandatory LLM judgment, consensus over truth.

**Verified.** `resolve_for_caller` applies `is_fresh` + schema gates (the wrap point). The capability refresh is the
evaporation lease. `blob.rs` verifies on read behind `llm:read` — the hash is still the credential, so the plan's
opaque-address rule for confidential evidence is necessary. AgentFacts is Ed25519 self-signed; `tls::verify_bytes` is
public; the wiki mints `SectionId`s. **`TraceEvent { hlc, node, kind, detail }` has no parent link** — its "causal story"
is HLC adjacency.

**Status wording.** PR 1's typed records are an *initial API release*, not completion of the knowledge contract; the
contract is complete at PR 6 (the demonstration), and adapters (PR 7) extend it.

**Two gates, not one *(rev 1.5)*.** The knowledge layer's most attractive claim — *substantive disagreement is
preserved while useful coordination continues* — is also its least evidenced, so it gets a **semantic gate** and a
**behavioural experiment**, and they are not confused with each other. *Semantic (a Phase D exit condition, in
CI):* misleading evidence cannot silently erase a conflicting observation, cannot refresh expired evidence, and
cannot confer authority — three negative cases, replayed. *Behavioural (research track, §13):* whether
evidence-sensitive resolution improves outcomes under **misleading self-advertisements, correlated observers, stale
successful histories and contradictory task-specific results**, compared with ordinary `resolve_for_caller` on the
same resources; measured as **errors and opportunity costs** — bad selections, unnecessary refusals, completion
quality, evaluation overhead — because a resolver that rejects everything looks safe while being useless. The
second gate supports a *bounded* empirical claim; it can never establish that evidence-aware selection is always
better, and the plan does not say it is.

**⚠ Divergences.** Reserve `knowledge/` in the namespace table and both front-door lists at PR 1 · the trace adapter adds
`derived_from` links rather than importing HLC order as causation · reuse `schemas/{schema_id}` as the schema *locator*
plus a content digest, not a second registry · expiry timers on the replay clock seam, not `tokio::time` · rank *within*
the accepted class, then hand survivors to the reasoning router's load/reservation ranking (composition order in the
ADR) · the decisive demonstration is a CI gallery entry.

### 6.2 Item 4 — Adaptive stability
**Adopt.** Three promises kept apart — hard bounds (exclusive rights + durable accounting) · stability objectives
(spacing, hysteresis, settling, combined testing) · service objectives (admission control, fair scheduling; **rejected
work reported beside completions**). A `ControlSpec` per governor and the flow observe → propose → reserve → act →
reconcile with stable action IDs and one owner per actuator. `ViewConfidence` made actionable and per-input, driving
policy predicates with the asymmetry: **uncertainty holds speculation and routine scale-down, never protective
shedding or rescue from zero capacity.** Strict budgets as fixed, disjoint allocated rights, counted across
installing/warming/serving/draining/unknown, persisted before acting, never reclaimed because an owner vanished from
discovery. Concrete loop-breaking points. Profiles `legacy` / `observe` / `enforce-local` / `enforce-allocated`, shadow
before enforcement. The reviewer's fixture targets are targets, not guarantees.

**Verified.** `demand.rs` is a declaring-node/provider count (not work). The provisioner self-elects probabilistically
with an `Installing` reservation. `opacity.rs` is a 100 ms loop with a pure decision and the full-channel veto override.
**`ViewConfidence::max_staleness_ms` is 0 when no peers were heard.** **The membership cooldown is
`3 × health_check_interval`, computed once at start** from the immutable config snapshot, and `converge` checks
elapsed monotonic time against that fixed `Duration`. **Rev 1.1 correction:** rev 1.0 claimed a timing intent that
shortens the interval shortens the cooldown *live*; it does not — the timing governor writes `ctx.hot`, which this
governor never reads. What is true: the cooldown *derives* from the health-check interval at configuration time (a
coupling worth removing), and this governor ignores live timing intents altogether (its tick is also fixed at start),
which is a separate consistency gap against the timing governor's "live re-timing" claim.

**⚠ Divergences.** Promise strength stated in the **guardrails tier vocabulary**, not a new one (a self-enforced budget is
Tier A; a fleet ceiling holds only with exclusive rights) · the workload probe **consumes the companions' existing depth
signals** (`TupleSpace::depth`, `Blackboard::depth`, KV-ring stages) before a new metric · the combined-feedback harness
**is replay stage 6**, built once, reusing the governors' pure decision functions · **make the cooldown an explicit parameter with a declared bound** (an absolute `Duration`, not a multiple of the
health-check interval), and decide in the same change whether this governor honours live timing intents — small,
standalone, gateable now · give staleness a
"no observation" state (`staleness_known`) · one owner per deficit named in the ADR · detection-not-prevention for
everything except the rights ledger.

### 6.3 Item 5 — Scoped mandates
**Adopt.** A common mandate contract (holder, establishing authority, purpose, scope, enumerated operations, **authority
epoch** and a separate **term identity**, validity, renewal/revocation/outstanding-operation policies, provenance) shared
by curator / primary / proposer without shared powers. **CAS ≠ authorization**: the wiki's section/manifest CAS defeats
stale content, but a former curator who re-reads fresh content passes it, so every canonical mutation checks *both*
current revision and current mandate, and a stale mandate is `MandateSuperseded`, never a `Conflict` fed to the retry
loop. Every mutation path protected (apply, bulk ingest, erase, bootstrap, imports, admin, raw credentials). The three
lifecycle events recorded separately: role expiry · permission withdrawal · outstanding-operation invalidation. A
handover journal the successor inherits **as history, not as conclusions**, behind a readiness gate. Incumbency rules
(consecutive terms, cumulative tenure, cooling-off, eligibility, affiliated principals). Fail-closed authority restart.
The reviewer's partition table and decisive test.

**Verified.** The curator's write entitlement is `is_curator: AtomicBool` — the indicted inference. Store CAS returns
`Conflict` on version only. `GitStore` serialises through `update-ref` CAS + push under a single-writer assumption.
Proposals are **evaporating KV** — a delivery hint. `LockService`'s fencing token is the commit HLC (#166).

**⚠ Divergences — including the one architectural disagreement of the axis.**
- **The decisive invariant (rev 1.1, adopted verbatim from the reviewer's response):** *once the protected resource
  acknowledges installation of epoch E2, no operation authorized only under E1 can commit there — even if its holder
  refreshes the content revision, retries, reconnects or restarts.* Every mechanism below is judged against this
  sentence, and the partition policy follows from it: a disconnected curator may prepare proposals but cannot promise
  canonical acceptance without reaching the enforcing resource.
- **No resource-authoritative service process.** Reviewer: v1 puts the mandate and the canonical commit in a new
  SQLite-backed daemon per wiki scope. That is a control plane for the scope — *"No daemon, no orchestrator, no control
  plane"* (philosophy § Not a platform). We put the check **inside the canonical store's own atomic boundary**: for
  `GitStore` a `refs/mycelium/mandate/{group}` object updated under the *same* `update-ref` CAS as content, and on the
  shared remote a **pre-receive hook** verifying the signed epoch (that remote already is the external authority in that
  deployment); for `FsStore` the epoch in the same mutator critical section. A SQLite service is acceptable **only as an
  application-owned reference resource** (the effects companion's destination shape). *Why:* the reviewer's own
  criterion — "the resource must enforce" — is met by the store that already serialises the bytes; adding a process to
  hold the truth is the coordinator arriving through the side door. **Rev 1.1 — what "inside the boundary" must mean,
  per mechanism (the reviewer's qualification, accepted):** *(i) `GitStore`:* the mandate check and the content commit
  are **one git ref transaction** — `git update-ref --stdin` (`start` / `prepare` / `commit`) updating
  `refs/mycelium/mandate/{group}` and the content ref together, each with its expected old value, so two separately
  successful CAS operations can never interleave; *(ii) the shared remote (rev 1.3 — precise):* the curator pushes with **`git push --atomic`** so the remote updates
  all requested refs or none, and asserts the mandate ref's current value with
  **`--force-with-lease=refs/mycelium/mandate/{group}:<expected>`** on **every** push — including ordinary content
  writes that leave the mandate unchanged — so the mandate check is part of the same remote ref transaction as the
  content update, not an earlier hook-time read; the **pre-receive hook** additionally verifies the signed epoch and
  rejects the whole atomic push on any mismatch. **Fail closed:** a remote that does not honour atomic pushes (the
  client learns this from the push result) is not a supported strict-profile remote; the write is refused, never
  downgraded to a non-atomic push. Locally, every content transaction carries `verify refs/mycelium/mandate/{group}
  <expected>` in the same `update-ref --stdin` transaction, so the unchanged mandate is still checked *through
  commit*, not before it; *(iii)
  `FsStore`:* its mutator `Mutex` is per store instance and does **not** serialise separate processes, so the strict
  profile on `FsStore` is **out of scope** unless an OS-level exclusive lock is added; legacy semantics are declared,
  not implied. The replay gate (scenario B) covers competing appointments, delayed holders, resource restart, expiry,
  and revocation with no subsequent content write.
- **Establishment via the substrate's own consensus — conditional (rev 1.1).** A mandate *may* be a **leased consensus
  slot** `mandate/{scope}` whose committed value is (holder, epoch), the commit HLC as epoch, `committed_lease_secs` as
  term — **only after** its safety assumptions (membership, quorum overlap, durable state) and the resource's
  installation protocol are shown to satisfy the handover contract under the replay gate. Until then **owner-authorized
  appointment is the supported baseline.** *Why:* the consensus module's own commentary describes near-simultaneous
  optimistic commitments that later converge on a holder; eventually agreeing on a holder does not prove that
  conflicting holders could never both act, and a commit HLC orders epochs without proving its bearer was authorized
  to establish one. D2 is therefore conditional on D4.
- **Durable proposals via the existing log verb** (`KvHandle::append` → `log/wiki/{group}/proposals`) plus item 1's
  receipts — not a service database; the evaporating queue becomes the discovery hint the plan wants.
- **Do not build a second fence beside `LockService`.** The plan declines to certify its converged-view issuance; we audit
  it under the replay harness (scenario B) before certifying or replacing.
- **The decisive test is replay scenario B** — built once, there.
- Reserve `mandate/` + `log/wiki/` at PR 1 · hold claims at "enforces configured eligibility rules".

### 6.4 Item 7 — Gateway caller identity inside a domain *(rev 1.2)*
**Why it is missing from the six.** The `/mcp` finding (fixed 2026-09-05) was a confused deputy: the gateway dispatched
`tools/call` *as the node*. That class is not specific to MCP. Every gateway-originated RPC, scatter, proposal or
tool call from a Python/TypeScript client runs under the node's identity, so provider-side `authorized_callers`
sees the node and never the client. Item 2's `FederatedCaller` adapter solves this across a domain boundary;
nothing solves it inside one. **Adopt (rev 1.3 — the contract):** a `GatewayCaller` context carried from the auth middleware to the provider on
every gateway dispatch path, distinguishing **three things a provider can verify**: the *originating principal*
(who the client is — the resolved bearer/scoped-token/OIDC principal, never a client-supplied string), the *gateway
acting on its behalf* (this node's identity, bound in), and the *authority granted for this request* (the scopes
the resolved credential actually holds, intersected with what the route needs). The context is **constructed only
by the auth layer** and is attested to the provider by the node's identity over the request digest — a struct
containing a principal name and a digest, supplied by anyone else, is not evidence. The node's own identity is used
only for the node's own actions. **Secure profile rejects:** a client-supplied (forged) caller context · a missing
context falling back to the node's identity · a gateway asserting more scope than the client's credential holds ·
an older provider that cannot enforce the context (the call is refused, not silently run as the node). **Legacy
node-as-caller dispatch** stays available only under an explicit `legacy` profile and is a §6.6 removal-ledger
entry — compatibility never silently preserves impersonation in the secure profile. Small, standalone, Phase A;
the precursor to item 2's adapter. **Gates:** a provider restricting `authorized_callers` rejects a gateway client
outside the list although the node is listed; each of the four negative cases above is a CI test.

### 6.5 Item 8 — Threat model rev 2 *(rev 1.2)*
`docs/threat-model.md` models an admitted mesh with cooperative members (the crown-jewel work). Items 2, 3 and 5
each state a threat model in prose — foreign principals and authenticated-but-abusive clients (2), evidence
confidentiality and hash-as-credential (3), a compromised former holder and a forged epoch (5) — with no single
document they cite. **Adopt:** one revision of `docs/threat-model.md` covering the three, written in Phase A and
cited by each item's PR 1 ADR. Not code; a gate. *Done 2026-09-13:* `docs/threat-model.md` revision 2 — §5
Boundaries D–G (domain edge · authenticated-but-abusive client · evidence confidentiality and the hash-as-credential
· compromised former holder and forged epoch) and §6 (verified claims · scoped attestations · redaction rules ·
protected reproduction artefacts, the §9 rule); items 2, 3, 5 cite it from their PR 1 ADRs.

### 6.6 The `3.0.0` removal ledger *(rev 1.2)*
"Additive only on 2.x" is a slogan until the list of what a substrate major would remove exists. Seeded now,
maintained in `ROADMAP.md`:

| Candidate for removal at `3.0.0` | Since | Replacement |
|---|---|---|
| `system_propose` (`#[deprecated]` alias) | 2.1.0 | `cluster_propose` |
| `cluster_name` as a cosmetic label with no isolation | — | item 2's `DomainId` (the label may stay as a display name) |
| the inferred `>=` acknowledgement in `set_with_min_acks` | **resolved 2026-09-15 (PR 4a)** | replaced by the exact-identity (`content_hash`) ack; no legacy flag was needed, because the success path it would have preserved was unreachable (§8, ADR §1a) |
| `ConsensusResult::Committed { persisted: bool }` — **removed for 3.0.0** (`deprecations.md` §263) | 2.4.2 | the D24 tri-state |
| `GatewayAgent`-as-caller dispatch (the node acting for gateway clients) — **removed in 3.0.0** (`deprecations.md` §261) | — | item 7's `GatewayCaller` |
| `BoardConfig` gaining `high_watermark: Option<u64>` while not `#[non_exhaustive]` (item 4 PR 5, 2026-09-18) — **`#[non_exhaustive]` for 3.0.0** (`deprecations.md` §266) | 2.8.0 | `BoardConfig::default()` plus assignment. Every struct literal breaks, `..Default::default()` included: Rust refuses any struct expression outside the defining crate. (This row said until 2026-12-25 that the `..Default::default()` form keeps working. It does not.) |
| `Execution` gaining AE0 §5's remaining execution states (`not_dispatched`) | 2.10.0 | marked `#[non_exhaustive]` in 2.10.0 before the variants arrive. **The `_` arm must fail safe**: an execution a reader does not recognise is *we did not look*, never *nothing ran* — omitting the field is the stronger claim and belongs only to `None` |
| `RecordKind` gaining AE0 §5's remaining record kinds (*requested*, *blocked*, *outcome observed*) | 2.10.0 | marked `#[non_exhaustive]` in 2.10.0 **before** the variants arrive, so their arrival is additive; a downstream exhaustive `match` needs a `_` arm from 2.10.0 on. The variants themselves wait on the evidence consumer's contract 1.2 (`not_dispatched`, handover seam 2) — minting them earlier would put a distinction in our records that nothing downstream could read |
| `GossipConfig` (and the operator-constructed config structs beside it) **not** being `#[non_exhaustive]` — **done**: four types in 2.41.0 (`deprecations.md` §109), the rest for 3.0.0 (§266) | — | `default()`, or `new(…)` where a field is required, plus assignment. Every release adds config fields, and each such addition silently broke an exhaustive struct literal (found by an external review of WP5, 2026-09-14). One announced break ends a series of unannounced ones; it is a break for `..Default::default()` too, and only `default()` plus assignment is unaffected |

None of these *requires* `3.0.0`; each is additive-with-deprecation on 2.x. The ledger exists so the major, if
D23's trigger ever fires, is a removal of announced things and nothing else.

---

### 6.7 The RA slice — attributable resource accounting *(rev 1.6)*
**Provenance.** A third-party proposal of 2026-09-06 (vendored:
[`external/2026-09-06-ra-resource-accounting.md`](external/2026-09-06-ra-resource-accounting.md)) written for a
FinOps consumer that wants to know *which attempt consumed what, for which operation, under whose authority, with
what uncertainty*. It describes itself as one cross-cutting slice over items 1, 4, 6 and 7, not a new mechanism —
we agree, and it is **a slice, never item 9**: it is cross-referenced from the §2 tables and §12, and nothing is
renumbered.

**Adopt.** Compose item 1's receipts and stable identities, item 7's caller context (`origin_principal` ·
`acting_gateway` · `provider_principal`, all verified, never copied from the client), item 4's allocated-rights
ledger, and item 6's seams. Three profiles — **observe** (export what is available; gaps visible; no blocking) ·
**enforce-local** (a durable local authority admits against its envelope; a bound only over the dispatch paths it
controls) · **enforce-allocated** (fixed, disjoint rights per authority; every covered call traverses enforcement;
ownership survives restart) — each stated in the guardrails tier vocabulary, no new strength scale. **Hard bounds
exist only in native units with an enforceable maximum**: attempts; capped tokens where the backend honours the
cap; a documented provider-specific maximum charge. *A price estimate is not a monetary guarantee*, and an adapter
that ignores an output limit, charges uncapped external tools, or cannot bound downstream retries **cannot offer
the strict profile** (posture rule 6). The admission machine: reserve the resource vector atomically with the
dispatch intent and the export-outbox record *before* dispatch; settle within the reservation on a definitive
report and release the verified remainder; on timeout mark `outcome_unknown` and **retain the exposure** — a new
attempt needs new rights, never recycled ones; a crash between recorded intent and the network send preserves
uncertainty rather than reissuing. Per unit, `available + outstanding + settled = assigned`, every unit in exactly
one bucket; rights are never reclaimed because discovery expired (item 4's rule); an actual cost above a claimed
maximum is **recorded at its true value** and fails closed for new admissions in that profile — accounting never
clips reality to the budget. **Missing is unknown, never zero**; cumulative and delta reports are distinguished;
a correction supersedes, never adds; redelivery of an event adds no charge; the same id with different content is
quarantined. Export is a durable outbox committed with the ledger, **authenticated pull** with opaque cursors,
at-least-once with acknowledge-after-durable-ingest, explicit gap responses, a retention floor. **Detailed records
stay outside gossip KV**; a consumer outage never stops already-authorized local work while ledger capacity
remains; strict mode refuses new admissions it cannot account for durably. A **coverage** event names covered
adapters, instrumentation version and known gaps, so "no usage" is never mistaken for "no cost". Cross-domain
export uses item 2's permissions; denied evidence access is not evidence of zero spend. Business acceptance and
invoice reconciliation are application concerns the records may *reference*.

**Verified (2026-09-06, HEAD `8f2498d`).** The OpenAI façade reported `prompt_tokens: 0, completion_tokens: 0`
beside a real total — **true, and fixed the same day as `mycelium-reason` 0.6.2** (the keys are now absent and
`mycelium.usage.split_known: false` says so; gate `regression_unknown_usage_split_is_omitted_not_zero`). The
router has failover depth and reports the answering attempt but **no logical operation identity survives a retry**
— true; that is an item 1 concern (stable identities), assigned to 1·PR2. The guardrails `tool_budget` is a count
— true; Tier A self-restraint, not a fleet ceiling. `TraceEvent::llm_call` carries a token count per attempt and
no billing — true. Item 4 already owns *hard bounds = exclusive rights + durable accounting, persisted before
acting, never reclaimed on disappearance*; RA is that ledger's **first resource dimension with an external cost**
plus one enforcing adapter and a read plane.

**⚠ Divergences (D29–D32).** The proposal's *Resource Accounting Contract 0.1* is a standard, not a slice: five event
families, an envelope of ~25 fields, money arithmetic with rate cards and rounding stages, `invoice_reconciled`
states, business tags mapped to organisational cells, and two external specification mappings. **We keep the
identity envelope and the reservation · attempt · usage · coverage families (and `admission.rejected`, because a
rejected work item is a visible outcome — item 4's rule), and take money out of the hard-bound vocabulary
entirely:** native units only; an *estimate* is a claim in item 3's sense that an adapter may attach with its
basis; a `provider_reported_charge` exists only when a provider reports one; rate cards, FOCUS, invoice states and
business-tag mapping belong to the consumer. OpenTelemetry GenAI is a *derived*, version-pinned export an adapter
may offer, never the ledger (D29). **RA1's fixtures do not precede item 4's ADR** — a contract written before the
ledger's own vocabulary would define the ledger from the accounting side; RA1 follows or is co-authored with
4·PR1, and the ledger's backend is 4·PR1's decision, not RA's. RA0 (the façade fix) and attempt identity go first
because they need neither (D30). **The repository's acceptance artefact does not depend on the external consumer**:
RA6's handoff runs against a **stub consumer in CI** (the fetch-recorder pattern); the consumer's conformance is
its own evidence, and the co-op scenario below is ours (D31). **Five named maintainer roles → responsibilities,
not people**; there is one maintainer, and the per-PR five-part statement (§9) already names the enforcing
component (D32).

**PRs and phases.** **RA0** *(done 2026-09-06)*: façade honesty, `mycelium-reason` 0.6.2; `operation_id` /
`attempt_id` conventions land in **1·PR2** (identities + receipts). **RA1** ADR + the minimal contract + paired
producer/consumer fixtures (retry, duplicate, null usage, corrected cumulative report, conflicting id) — after
4·PR1. **RA2** attempt instrumentation in the reason router (every retry/failover its own attempt; failure with
unknown usage stays unknown; no synthetic splits) + the one reference external-call adapter (item 1's effects
companion) + additive SDK fields under the parity gate + item 7's negative identity tests covering accounting.
**RA3** durable outbox + authenticated cursor export (crash after ingest-before-ack replays safely; a retention gap
is explicit; an export outage preserves local evidence; no secrets in fixtures or bundles). **RA4** ledger
integration: an enforceable native **attempt cap** plus one documented charge-capable adapter (concurrent branches
cannot exceed allocated rights; failed attempts consume rights; an unsupported hard-money profile is *rejected*).
**RA5** replay and reconciliation — streaming corrections, clock and restore-from-stale-backup cases, every
transition checking the conservation identity. **RA6** the co-op gallery entry, SDK/operator parity, the
stub-consumer handoff; its federated variant needs item 2. **Phases:** A — RA0 · C — RA1–RA3 (after 1·PR2–3, 7,
4·PR1) · D — RA4 · E — RA5–RA6. Observe mode ships first with covered adapters listed; strict mode is opt-in behind
configuration validation, supported provider limits, durable ownership and a recovery runbook; rollback disables
new enforcement admissions and deletes nothing.

**The decisive scenario** (constructive, at the gallery bar): two co-op domains prepare catalog entries for member
requests; A holds seven attempt rights, B five, no transfers; each attempt reserves a conservative provider maximum
independently of the count. One worker retries after a known failure; another times out with unknown charge; two
branches race for A's last right; the ledger owner is killed after a reservation and restarted; the consumer is
disconnected, then fed duplicated, out-of-order cumulative reports and a later correction. Required: at most twelve
admitted attempts; never negative availability; unknown work never released; identical accounting on replay;
redelivery adds no charge; a legitimate retry's cost stays separate; an estimate is never shown as an invoice; the
consumer learns accepted *and* unsuccessful costs after catching up; **a deliberately disabled reservation guard
must make the overspend test fail.** Also: stalled provider, partial cancellation, invalid origin scope, obsolete
provider limits, outbox exhaustion, unsupported schema, failure-domain independence. Bounded dispatch does not
claim eventual cancellation of all external activity.

**Deferred, by decision:** invoice processing; exchange-rate policy; chargeback; business-acceptance scoring;
automatic model or topology changes; dynamic rights reallocation; any claim of complete fleet cost without
coverage evidence.

### 6.8 The AE slice — runtime authorisation and evidence *(rev 1.9)*

**Status: adopted V3 scope, not implemented or accepted.** Requested by the project owner on
2026-09-12 following the NovusLens remit-authoring discussion. This composes items **1, 4, 5, 6,
7 and 8**, with item **2** for cross-domain calls and item **3** for evidence interpretation.
It is not a ninth primitive, a new policy language, or a central runtime control service.
Existing §6.3 resource-atomic enforcement and §6.7 allocated-rights rules remain authoritative.

**Objective.** A participating service can establish who is asking to do what, under which
scoped authority, refuse an unauthorised effect at its own resource boundary, and publish
attributable evidence of the request, decision, execution and independently observed outcome.
Capability discovery is not permission. A signature authenticates its signer; separate admission
and issuer-authority checks establish whether that signer may grant the claimed authority.

**Minimal contract (ADR before API).**

- An action envelope binds the logical operation and attempt identities from item 1, verified
  actor and represented principal/delegation chain from item 7, operation, exact target resource,
  security-relevant arguments or their canonical digest, mandate identity/epoch, policy revision,
  validity and correlation context. Unverified caller-supplied identity never becomes authority.
- A replaceable evaluator receives authenticated facts and versioned policy and returns
  **permit, deny or indeterminate**, with the checked constraints, reason and policy revision.
  The adapter also reports policy evaluation errors and unrecognised clauses. Indeterminate is
  not permit. The secure profile refuses effects when required authority cannot be established.
- The protected service enforces the decision and relevant epoch/constraints within its own
  effect boundary. A remote decision is bound to actor, operation, resource, arguments and
  validity; a reusable bearer or preflight check alone is insufficient. Address replay, argument
  substitution and check/use races explicitly. For an external API without such a boundary,
  state the weaker guarantee and use item 1's adapter contract; never label it hard prevention.
- Records distinguish **requested, permitted/denied/indeterminate, execution attempted,
  execution completed/failed/unknown, and outcome observed**. Acceptance remains a separate
  attributable decision. A permit does not prove execution; timeout does not prove no effect;
  an execution receipt does not prove the intended outcome. Reuse item 1's receipts and RA
  identities/delivery conventions instead of creating a parallel ledger.
- Evidence carries source identity, event/receipt time, policy and mandate revision, coverage,
  correlation and correction/supersession references. Sensitive payloads stay outside gossip KV;
  export only authorised references/records through durable delivery. Producer signatures never
  manufacture observational independence. Export failure must not create an unrecorded effect:
  each profile declares its durable audit-before-effect boundary or refuses where required.

**Standards-based application profile, not a new universal ontology.** AE0 specifies the
connections between established mechanisms and the existing Mycelium contracts. Pin the selected
specification versions and supported subsets, with executable positive and negative fixtures:

- **Identity:** integrate verified workload identities from SPIFFE or the customer's existing
  identity system through item 7. Document trust-domain, subject and delegation bindings;
  workload identity alone does not confer authority.
- **Decision and enforcement:** use the separation described by XACML as an architectural
  reference; it does not require an XACML engine or XML on Mycelium's wire. Ship the evaluator
  interface, a deterministic reference and **one real Cedar or OPA adapter selected in AE0**.
  Other engines remain replaceable integrations, not claimed shipped adapters.
- **Remit interchange:** define an ODRL-aligned profile for permissions, prohibitions and
  constraints, explicitly documenting completeness, precedence and unsupported semantics.
  PROV may inform lineage. Alignment is not blanket standards conformance.
- **Delegated requests:** use OAuth Rich Authorization Requests where the adopter's
  authorisation infrastructure supports them; otherwise document the structured binding used.
  OAuth support is an integration choice, not a mandatory central service or a substitute for
  mandate establishment, identity verification or resource fencing.

References: [SPIFFE](https://spiffe.io/docs/latest/spiffe-specs/),
[XACML](https://www.oasis-open.org/tc-xacml/),
[ODRL 2.2](https://www.w3.org/TR/odrl-model/),
[OAuth RAR, RFC 9396](https://datatracker.ietf.org/doc/html/rfc9396),
[PROV](https://www.w3.org/TR/prov-overview/).
No lossless translation between ODRL, XACML, Cedar and Rego is promised. Unsupported clauses,
changed defaults and conflict rules remain explicit; reject an enforcement export that would
silently weaken the required boundary. MCP/A2A declarations are not business permission.

**Reviewed business-to-action mappings.** A versioned catalogue binds business activities to
native operations, resources, destinations and security-relevant arguments. Each mapping records
its reviewer, revision, basis and coverage gaps. Ship one complete procurement mapping. Generic
calls such as email cannot establish business purpose by name alone: use a structured protected
operation, an authorised approval step, or declare the semantic gap. Ambiguous/unmapped behaviour
remains unknown to the evidence consumer; a secure resource refuses actions whose required
authority cannot be established. LLM suggestions retain attribution and uncertainty and cannot
activate policy. Corrections export the mapping revision and supersession link so consumers can
re-evaluate support without rewriting history. A reviewed mapping is not assumed infallible.

**Declared, deployed and observed are separate.** Customer-facing authoring belongs to the
adopting product. An approved declaration or generated policy is not proof of activation. The
runtime exports a deployment report binding the declaration and mapping revisions, exact policy
digest, target enforcement points, activation/effective times, issuer and route coverage. Action
decisions bind the policy actually evaluated. Execution and outcome remain separate records.
An authority-grant record alone does not prove that a whole remit was deployed: numerical grants
may not express its operation/resource/destination sets. Missing, conflicting or stale deployment
reports are explicit. A signed deployment report is attributable testimony about activation,
not proof that every alternative route is controlled; tests and observations qualify coverage.
NovusLens may export an artifact for customer deployment but never deploys it, operates an agent,
or assumes the export was applied. No mandatory callback to NovusLens is introduced.

**Local operation and failure policy.** No mandatory fleet-wide decision point. Resources may
use locally verified policies within explicit validity/freshness bounds. Offline authority is
permitted only where the declared profile allows it; immediate revocation during a partition
cannot be promised by a disconnected evaluator. State which operations wait/refuse and which
continue. Resources enforce epoch fencing against paused former holders; expiry of new-action
permission, revocation, and invalidation of outstanding operations are separate transitions.
Strict shared budgets use item 4's allocated spending rights and reserve before dispatch; local
counters cannot establish a fleet bound. Unconditional forwarding within a domain is unchanged.
Alternative effect routes must be covered or declared outside the enforcement guarantee.

**Implementation and phase gates.** Responsibilities are assigned to components, not invented
maintainer roles; each PR uses §9's five-part statement and SDK/operator parity gate.

| Step | Dependency / phase | Deliverable and acceptance |
|------|--------------------|----------------------------|
| AE0 | Phase A; items 1/7/8 ADRs | contract, threat-model extension, strength profiles, reviewed action catalogue, pinned standards/profile matrix, adapter choice and negative fixtures; no new wire semantics |
| AE1 | Phase C; usable items 1, 5 and 7 | authenticated action envelope, evaluator interface and reference evaluator; substitution, impersonation, missing facts and unsupported-policy cases refuse correctly |
| AE2 | Phase D; item 5 resource fence, item 4 rights for budgeted actions, item 6 replay | real protected-service enforcement and selected policy adapter; check/use race, duplicate attempts, stale holder, timeout and partition behaviour replay deterministically |
| AE3 | Phase D; item 1 receipts and RA delivery, item 3 interpretation where used | correlated declaration/deployment/decision/execution/outcome evidence and mapping/observation correction export; crash-before/after effect and acknowledgement retain honest states; consumer sees gaps rather than an invented all-clear |
| AE4 | Phase E; AE1–3, item 2 for domain-crossing variant | CI gallery and operator/SDK examples; both scenarios below and a replacement evaluator pass the same contract fixtures |

These AE exit requirements supplement §2: **Phase A requires AE0; Phase C AE1; Phase D AE2–3;
Phase E AE4; Phase B additionally requires AE-T (rev 1.10).** Neither API merge nor a simulated event generator closes a scenario gate.

#### AE-T — the thin vertical slice *(rev 1.10, 2026-09-13)*

**Why it exists.** AE1–AE4 sit at Phases C–E, behind items 1, 5 and 7. The NovusLens loop —
declared remit → exported policy → enforced action → signed evidence → assessed page — is the
commercially decisive demonstration of this axis, and under rev 1.9 it is the furthest thing from
runnable. AE-T cuts one honest vertical through the loop as soon as item 7 lands, at the **gateway**
as the sole enforcement point, and says so. It does not pre-empt AE1–AE4; it is a strict subset of
them with its guarantee stated at the strength it actually has (posture rule 6).

**Where it sits in the code (verified 2026-09-13).** The gateway already fronts every route a
foreign agent uses to act: `POST /mcp` `tools/call` is dispatched at `src/agent/http.rs:1307`
through `rpc_call_ctx` (`src/agent/rpc.rs:131`), behind `gateway_auth` (`src/agent/http.rs:431`)
and the `mcp:invoke` scope (`required_scope`, `src/agent/http.rs:587`); `POST /a2a` is
`src/agent/a2a.rs:462`. The tamper-evident audit chain (`src/agent/audit.rs`: `AuditRecord`
with `principal` · `action` · `target` · `outcome`, `AuditSink::export` per sealed record at
`audit.rs:260`, keys under `sys/audit/`) is the evidence source the handover's unsigned
`mycelium-audit` connector already reads. Item 7's `GatewayCaller` is the missing fact: today the
dispatch runs as the node.

| Step | Depends on | Deliverable | Gate |
|------|-----------|-------------|------|
| **T1** caller reaches the dispatch | item 7 (Phase A) | `GatewayCaller` present on the `tools/call` and `/a2a` paths; the originating principal is the `subject` of every record below | item 7's four negative cases (already Phase A) |
| **T2** evaluator at the gateway | T1 · AE0 contract | the `ActionEvaluator` interface (permit · deny · indeterminate, with checked constraints, reason and `policy.revision`), a deterministic reference evaluator, and **one in-process Cedar adapter** (D37) evaluated between `gateway_auth` and `rpc_call_ctx` for MCP tool calls; policy loaded from a versioned local artifact whose `sha256` is `policy.revision`; secure profile refuses on indeterminate, on evaluator error and on an unrecognised clause | substitution, impersonation, missing-facts and unsupported-clause fixtures refuse; an export whose header lists uncarried clauses is refused unless the operator accepts the listed loss explicitly |
| **T3** signed exporter | T2 · the handover §1 envelope | an `AuditSink` implementation that batches sealed records into NovusLens `activity_observation` and `policy_deployment` envelopes (Ed25519 over canonical JSON, ≤ 1000 records / ≤ 2 MiB, cursors advancing, same `batch_id` ⇒ byte-identical body); `mapping.status: unmapped` for any tool outside the catalogue; `coverage.complete: false` naming the gateway route as the only observed enforcement point | every batch passes the consumer's conformance checker in local CI (the D31 stub); a retry with a changed body is refused |
| **T4** one reviewed mapping | T3 · handover seam 1 | the procurement catalogue subset needed by scenario 2, carrying NovusLens's `activity_catalogues` identity and revision — no second identity | a mapping correction exports the supersession link; the original is retained |
| **T-gate** | T1–T4 | **scenario 2 (functional remit) end-to-end locally**: a maintenance co-op agent's benign job outside its remit is refused at the gateway (`deny`, effect `none`); an explicit prohibition; an incomplete allow-list reads as *authority not established*; a shared identity reports without `execution_identity`; the unobserved route stays unobserved | the stub consumer renders the page with no false within-remit or enforcement claim; recorded as the **Phase B** AE exit |

**What AE-T is not — stated in every artefact it ships.** It is *not* resource-side enforcement:
a gateway decision is a preflight at one route, and a process that reaches a tool or an endpoint
without traversing the gateway is outside its guarantee. That is exactly the weaker contract
posture rule 6 and the handover's *coverage* field exist to express, and AE-T's deployment
report names it. Resource fencing (AE2), grants, budgets and intervention (scenario 1, needing
items 4 and 5) and the domain-crossing variant (item 2) are unchanged in phase. AE-T introduces
no wire change, no daemon, no callback to NovusLens, and no KV prefix (records leave through the
sink, never through gossip — §6.7's rule).

**Why the gateway first, commercially.** An adopter will not rewrite an agent fleet onto
Mycelium to trial governance; it will put one gateway in front of the MCP tools and A2A
endpoints its agents already call. Both edges are the gateway's today. "Enforce the declared
remit where the agents act, and export evidence that admits what it did not see" is the entry
sentence; the fleet story follows from the same components.

**Decisive demonstrations.** Use constructive co-operative settings and harmless controlled
activity, in keeping with §12. The runtime consists of actual Mycelium participants invoking
protected services, not merely pre-authored evidence replayed into a consumer.

1. **Procurement authority.** Begin with an approved declaration, reviewed activity mapping,
   customer-deployed policy and runtime activation report. A purchasing co-op agent attempts
   an approval above its grant.
   Show a valid permitted operation, a refused over-limit action with no business effect, and
   a deliberately misconfigured test route whose recorded effect exposes the enforcement gap.
   An authorised person intervenes through the resource's runtime mechanism. Show authorisation,
   execution and outcome separately, then correct one observation and retain the original history.
2. **Functional remit.** A maintenance co-op agent attempts a benign job or communication to an
   owned test endpoint outside its recorded remit. Test explicit prohibitions, incomplete
   allow-lists, missing destinations, shared identities and overlapping policies. Record one
   partial intervention and an unobserved route; no broad containment claim follows from them.

Both scenarios exercise expiry, revocation, disconnection, delayed execution, policy revision,
retry, alternative-route coverage and a paused holder. Also test an export never deployed, a
stale deployment report, an unsupported clause, an ambiguous business mapping and a mapping
correction; none may yield a false enforcement or within-remit claim. The local CI gate uses a contract stub
consumer (D31), so Mycelium acceptance does not depend on NovusLens availability.

**Joint deployment acceptance, additionally required.** The adopter pack must provide deployable
AWS and GCP configurations with Mycelium running the entities: **both scenarios on both clouds**.
Include infrastructure, least-privilege setup, actual collectors, safe scenario drivers, cleanup,
operational recovery and an exact-version evidence manifest. NovusLens demonstrates the declared
boundary, responsible person, separate intervention/outcome records and correction propagation.
Record these four runs as joint acceptance evidence, separate from Mycelium's local CI gate;
fixtures, a stub consumer or one cloud do not complete that pack. No cloud/NovusLens conformance
is claimed until the corresponding deployed run passes. This pack extends §12's delivery surfaces.

**Boundary.** Mycelium supplies reusable runtime mechanisms; the customer establishes authority
and its protected resources enforce effects. NovusLens records intent and assesses evidence;
it does not issue containment. No new central planner, universal enforcement engine, automatic
policy author, semantic intent detector, fleet-wide consensus requirement or propagation filter
is introduced by this slice.

### 6.9 The commitment companion — contract net *(rev 1.11, 2026-09-13)*

**Provenance.** The v3.0 packaging-candidate table (ROADMAP) listed an *auction / bidding companion*
(`mycelium-auction`?) as the contract-net packaging; rev 1.0 marked it *subsumed* because the award
needs item 1's receipt. Subsumed became unscheduled. This section restores it under its proper name —
it is the third of the three coordination models the epoch was named for (§1.2), and the executable
form of §13.2's five records. "Auction" framed it as pricing; the model is *commitment*: declare, offer,
accept, fulfil, assess.

**What it composes (verified 2026-09-13; nothing new in core).** Announce = a signal
(`emit_reliable`, `src/agent/service_handle.rs:180`) or a `declare_requirement` filter
(`src/agent/capability_handle.rs:235`) · offers = `kv().append("cn/{requirement}/offers", …)`
(`mycelium-core/src/kv_handle.rs:247`, read back with `subscribe_log`) · award = the deterministic
lowest-candidate-wins rule the tuple-space primary election already runs
(`mycelium-tuple-space/src/lib.rs:728`), **or** a `group_propose` round where the award must be
linearizable · fulfilment = item 1's receipt against the award's `operation_id` · assessment = a
signed record (item 3's `assessment` when it exists; a signed KV record under the companion's prefix
before that). The overlay scenario `s11_task_auction.py` is the existing exact-once precedent. The
mapping to §13.2 is one-to-one:

| Contract net | §13.2 record | Mechanism |
|---|---|---|
| announce | declared requirement | signal / `declare_requirement`; `cn/{req}` head with terms, deadline, acceptance criteria |
| offer | (an offer is not yet an obligation) | `append` to the requirement's offers stream; evaporates with the requirement |
| award | acceptance under a mandate and an allocation | deterministic rule or consensus; **the award is a receipt-bearing operation**, never a KV write alone; checked against the acceptor's mandate epoch (item 5) where a mandate exists |
| report | receipt | item 1 — outcome, uncertainty, never "nothing happened" |
| evaluation | assessment | signed; the requirement's declarer is not the only permitted assessor |

**Rules.** No component assigns another participant's obligation (§13.2): an award only records an
*offer* the participant made. A requirement with no offers is a visible state, not a retry loop. An
awarded participant that vanishes leaves an award with no receipt — reported as such; re-announcement
is the declarer's decision under its own policy, never automatic reassignment by the companion. One
award per requirement per epoch: a double award is the companion's defining failure and gets a replay
witness. Detailed offers and reports stay in the companion's streams under one prefix (`cn/`, added
to the namespace-ownership table); the gossip KV carries heads and terms only.

| Step | Depends on | Deliverable | Gate |
|---|---|---|---|
| **CN1** ✓ *(2026-09-18)* | 1·PR2 | `mycelium-commitment` companion on the public API: announce · offer · award (deterministic rule) · report · assess; `cn/` prefix registered. *Landed:* `ContractNet` over `kv().set` / `append` / `scan_log` / `set_with_receipt`; `AwardRule::LowestParticipant` (pure); a second award **refused** (`AlreadyAwarded`), never overwritten; `NoOffers` and a late offer are visible states; assessments Ed25519-signed with a caller's key, unsigned = unproven | the redistribution example re-run as contract net, in CI (`examples/redistribution_cn.rs`, the `commitment` job); the award is a receipt (`Awarded { award, receipt }`, `application == Applied`) |
| **CN2** ✓ *(2026-09-18; replay leg closed 2026-09-19)* | CN1 · 6·PR2 kernel | the award replays; a double-award witness (award rule removed) fails under replay. *Landed:* `commit_award_linearizable` — the award through a consensus round on `cn/{req}/award`, `Superseded` → `AlreadyAwarded` with the committed award, a timed-out round `AwardUnknown`; the witness as an **explicit interleaving** (two declarers plan, then commit: the plain KV path lets both commit and LWW keeps one; the linearizable path refuses the second). *The replay, landed 2026-09-19:* the scheduler seam's first arm (`pause_clock_for_replay`) takes each recorded wait on a paused clock, and the whole-node recording replays without divergence — the day-old pin is now the claim, with the unarmed replay kept beside it as the plant. What the pin said while it stood: the divergence so the seam's arrival flips it | witness fails, real rule passes — **met by explicit interleaving, not under the kernel** |
| **CN3** ✓ *(2026-09-18)* | CN1 · 5·PR1 where present | award checked against the acceptor's mandate epoch; a stale holder's award is `MandateSuperseded`. *Landed:* `commit_award_under_mandate(award, acceptor: &Mandate, authority: &ResourceAuthority, now_ms)` — the mandate must be the acceptor's own (`MandateNotTheAcceptors` by name otherwise), `ResourceAuthority::check(…, "accept", now)` runs **before any write**, a stale holder is `Mandate(Superseded { installed, presented })`, a passing check commits linearizably | one negative case in CI (`a_stale_holders_award_is_refused_as_superseded_before_any_write`); item 5 is present in this tree, so nothing is skipped — a deployment without mandates uses `commit_award_linearizable`, which is a check not called rather than one faked |
| **CN-gate** | CN1–CN3 | Phase C exit; the gallery entry §13.3's four-arm harness runs on | §12 alignment gate as for every companion |

**Why now and not after Phase D.** §13.3 waits for items 3, 4 and 5 to run the *experiment*; the
*mechanism* needs only receipts, and every other ingredient shipped in v2. Building it early gives the
experiment its instrument, gives AE-T's scenario 2 its natural shape (the maintenance agent's job is an
award checked against a remit), and makes the epoch's thesis visible in the gallery beside its two
sibling models.

## 7. Decision register

Every place this plan departs from the reviewer's six documents. "Kept" means we adopt their text; the rest are ours.

| # | Item | Reviewer proposed | We decided | Why |
|---|------|-------------------|------------|-----|
| D1 | 5 | A resource-authoritative **service process** (SQLite daemon) holds mandates + canonical commits | Fence **inside the canonical store's atomic boundary** (mandate ref under the same `update-ref` CAS; pre-receive hook on the shared remote; epoch in `FsStore`'s mutator section). SQLite only as an application-owned reference resource | *Not a platform*: no daemon, no control plane. The store already serialises the bytes; put the fence where they serialise |
| D2 | 5 | Owner-signed appointment as the establishment mechanism | **Rev 1.1:** owner-authorized appointment is the **baseline**; a leased consensus slot becomes the establishment mechanism **only after** D4's replay gate + an explicit safety argument (membership, quorum overlap, durable state) | A commit HLC orders epochs; it does not prove its bearer was authorized. Conditional on D4 — **D4 discharged 2026-09-17, and it confirms this worry rather than removing it**: the audit demonstrates that the lock's holder is selected by an LWW-HLC race with no appointing principal anywhere in the mechanism. So the **baseline stands**: owner-authorized appointment. A leased consensus slot still needs the explicit safety argument, and the audit narrows what that argument must supply — entitlement at establishment, not ordering |
| D3 | 5 | A durable proposal journal in the authority service | `KvHandle::append` log stream + item-1 receipts | Composition over a new store |
| D4 | 5 | The lock service's issuance is "insufficient" for strict mode; build the new fence | Audit `LockService` under replay scenario B first; no second fence — **discharged 2026-09-17**, `src/mandate/lock_audit.rs`: **no second fence.** The audit found the premise wrong: `distributed_lock` reads back the converged value and hands a guard **only** to the proposer whose own value survived, so losers get `Superseded` and never hold a token — two concurrent holders cannot both stamp writes. The fence exists for the *stale* holder (Kleppmann), and it delivers the decisive invariant for a reason independent of issuance. What `LockService` does **not** supply is *entitlement*: no appointer (the winner is whoever won an LWW-HLC race) and no purpose/scope/operations (a token is a `u64`). That is a layer, not a fence | Two fences beside each other is how guarantees drift |
| D5 | 2 | A new `POST /federation/v1/call` protocol | Compose with the shipped **A2A** edge, or write the ADR argument for a second protocol | Two invocation edges with different auth models is the drift we just cleaned up |
| D6 | 2 | New JWS / signed-object stack; new egress rule; new public descriptor | Reuse the **OIDC verifier's cryptography** (not its trust policy — federation objects carry their own issuer/audience/type/authority rules), extend **`EgressPolicy`**, keep **AgentFacts** as the public descriptor via a filtered builder | Reuse the code, never the trust |
| D7 | 2 | (implicit) foreign observations disseminated in KV later | **No `federation/` KV prefix** as an explicit, lint-checked invariant | Foreign state never enters the medium |
| D8 | 1 | Strong path: persist → sync → apply | Keep **apply → persist** as the invariant; persist-first permitted only because the WAL-tail merge holds; dependency pinned by a test. **Rev 1.1:** the ADR defines visibility, durability, pre-durability effects and post-failure truth *independently* per receipt kind | The race shipped because two orderings drifted; the orderings are also application-visible |
| D9 | 1 | One PR for the peer-persistence service | **Split 4a/4b**; 4a (exact-identity ack) pulled forward | 4a fixes a live overclaim cheaply; 4b is a protocol |
| D10 | 1 | Directory fsync noted as a caveat | **Phase 0 fix** — done 2026-09-05 | A few lines; the difference between a power-loss claim we can and cannot make |
| D11 | 1 | (absent) | Reconcile with `exactly-once-effect.md`'s **declined** extraction; add pre-stamped updates; map `emit_reliable` / mailbox / tuple lease into the vocabulary; cite in-tree prior art | Two design records must not contradict; retries must not tick a fresh HLC |
| D12 | 6 | Static forbidden-call check in PR 7 | **PR 3** | Seams erode while the harness is built |
| D13 | 6 | (absent from inventory) | Add **papaya CAS retries** (owned by Loom), **`AHashMap` iteration order**, **lease-expiry clock reads** | Real nondeterminism sources in the covered paths |
| D14 | 6 | Full failure-bundle format from the start | Minimum bundle **sufficient for exact reproduction** from PR 2 (build, config, initial state, choices, external inputs) with divergence detection; event views/checkpoints later | Ship the reproducible core early — but reproducible, not merely re-seeded |
| D15 | 3 | (absent) | Reserve `knowledge/`; reuse `schemas/` as the schema locator; **trace `derived_from` links** rather than HLC order as causation | The trace has no parent link today; HLC adjacency is not causality |
| D16 | 3 | A second ranker in the resolver | Rank **within the accepted class**, then hand survivors to the reasoning router | Two rankers must compose in one stated order |
| D17 | 4 | A new promise-strength vocabulary | The **guardrails tiers** | One vocabulary for "how strong is this promise" |
| D18 | 4 | A new `WorkloadProbe` metric | Consume the companions' **depth** signals first | Backlog is already measured where work queues |
| D19 | 4 | A bespoke combined-feedback harness | **Replay stage 6**, built once | One harness, one clock seam |
| D20 | 4 | Cooldown coupling listed as a design concern | **Rev 1.1:** an explicit cooldown parameter with a declared bound, decoupled from the health-check interval; decide whether the governor honours live timing intents | Small, standalone, gateable. *Rev 1.0 overstated this as a live runtime feedback defect — corrected, see §8* |
| D21 | 4·6 | Combined tests as their own rigs | Every item's decisive demonstration is a **CI gallery entry** | *Expressible ≠ supported* |
| D22 | all | Six separate seven-PR plans | **One plan, one dependency graph, one posture** (this document); the six kept vendored for attribution | The six overlap at receipts, clock, harness, namespaces — one order avoids six orderings |
| D23 | 2 | ("4.0", "5.0" epochs) | Roadmap **epochs, not versions**. **Rev 1.3, one rule:** ship compatible additions on 2.x; assess any incompatible public-API or protocol change on its merits — the one *protocol* candidate is a later authenticated domain-bound SWIM; public-type changes are designed additive (D24) | Version numbers follow breaking changes, not ambitions; and "additive" is Rust's definition, not ours |
| D24 | 1 | `persisted: bool` documented as "true = no promise broken" when unconfigured | A **new** `local_durability` representation beside the old field, `persisted` deprecated on 2.x, removal in the §6.6 ledger (rev 1.3: an enum-for-bool swap is not additive) | Documentation is inadequate for a contracts programme; Rust's compatibility rules define "additive" |
| D25 | 2 | A second public well-known descriptor (`/.well-known/mycelium-domain`) and trust bundles | **NANDA stays the public discovery edge** (AgentFacts, self-certified, pull); federation is the authenticated export-and-invoke edge; the descriptor's public subset is an **AgentFacts profile** through the existing serializer; **no second well-known, no registry, no TRS**; "trust is the fetcher's decision" holds on both sides; assessments reach AgentFacts `certification` only through explicit projections | Two public descriptors and a trust index are how federation leaks into NANDA space |
| D26 | 5 | "both refs in the same push" | **`git push --atomic` + `--force-with-lease=<mandate-ref>:<expected>` on every push, incl. ordinary content writes; fail closed on a non-atomic remote; local `verify` of the mandate ref inside every `update-ref` transaction** | An ordinary push is not atomic; a hook-time read is not a check through commit (the reviewer's requirement) |
| D33 *(rev 1.8, rewritten the same day)* | beyond | A general `ctx.effect` inverse accumulator described as the primitive Mycelium *lacks* | **"Undo" names three scopes, and only the first admits restoration:** (i) **local teardown** of a component on a live node — bounded, ordering is the only hard part, largely covered by guard types today; (ii) **absence** — the node stopped refreshing, answered by evaporation, which needs nobody alive; (iii) **an effect another participant has acted on** — *not undoable*, compensable only, at a cost that scales with the effect's causal cone. Restoration vocabulary stays in (i); *inverse* never travels to (iii) | **Promise Theory** (the philosophy's own fourth derivation): an agent promises only its own behaviour and the assessment lives with the observer, so a promise given and observed **cannot be negated** — scope (iii)'s downstream state was never yours to write, and an inverse reaching into it is an imposition. Scopes (i) and (ii) do not compete; rev 1.8's first draft wrongly opposed them |
| D34 *(rev 1.8)* | beyond | A new `mycelium-context` / `mycelium-component` companion crate | The local fiber runtime is the **in-process half of item 1's effects companion**; no new crate, one effect vocabulary | *Composition before primitives*; a second vocabulary before the contract ADR is D30's error |
| D35 *(rev 1.8)* | beyond | "Unusually high leverage" — build it next | Gated on item 1's ADR (Phase A) + effects companion (Phase C), **not** on all of v3; only the WASM-host **replacement transaction** may ride inside the axis, and only as a §12 gallery demonstration | Sequencing, not merit: the ADR defines what an effect receipt means |
| D28 *(rev 1.5)* | beyond | A *commitment* subsystem as the central application abstraction; "the system constructs coordination arrangements" | A commitment is a **composition** of five existing records (requirement · acceptance · mandate/allocation · receipt · assessment) plus a correlation record; obligations arise only by authorized acceptance; no planner — **agreed with the reviewer after one exchange** (§13.2) | *Composition before primitives*; the planner is the ceremony the philosophy strips |
| D29 *(rev 1.6)* | RA | *Resource Accounting Contract 0.1*: five families, ~25-field envelope, money arithmetic, rate cards, invoice states, business-tag mapping, OTel GenAI + FOCUS | The **minimal** contract: identity envelope + reservation/attempt/usage/coverage (+ `admission.rejected`); **money out of the hard-bound vocabulary** — native units only, an estimate is a claim with a basis, a reported charge only when a provider reports one; rate cards/FOCUS/invoices/tags → the consumer; OTel a derived, pinned export | *Composition before primitives*; a named number is not a guarantee (rule 6) |
| D30 *(rev 1.6)* | RA | RA1 fixtures-first, in Phase A; "one transactional embedded backend chosen by its ADR" | RA1 **after or with 4·PR1**; the ledger's vocabulary and backend are item 4's decisions; RA0 + attempt identity go first | The ledger must not be defined from the accounting side |
| D31 *(rev 1.6)* | RA | RA6 = the external consumer's end-to-end handoff | A **stub consumer in CI**; the co-op scenario is the acceptance artefact; external conformance is the consumer's evidence | The repository's gate cannot depend on a system it does not run |
| D32 *(rev 1.6)* | RA | Five named maintainer roles | Responsibilities, not people; the per-PR five-part statement names the enforcing component | One maintainer |
| D27 | 7 | (a struct with principal + digest) | The context is **constructed only by the auth layer and attested by the node over the request digest**; four negative cases in CI; legacy node-as-caller only under `legacy`, never in the secure profile | Receiving a struct is not verifying a relationship |
| D36 *(rev 1.9)* | AE | A universal policy engine or prompt guards as the authority boundary | A compositional action/evidence contract; replaceable evaluator, one real adapter, resource-enforced authority and honest receipts; §6.8 | Local autonomy remains; effects are checked by the resource, not by Layer I. Local CI is self-contained; AWS/GCP plus NovusLens runs are separately required joint delivery evidence |
| D37 *(rev 1.10, provisional until the AE0 ADR)* | AE | OPA/Rego as the one real adapter | **Cedar**, in-process via the `cedar-policy` crate: deterministic, no sidecar or daemon (philosophy § Not a platform), and the NovusLens export is already engine-checked for it. Rego stays a replaceable integration (the wasm host could run OPA-compiled policies later; not claimed). | The one adapter must not arrive as a process |
| D38 *(rev 1.10)* | AE | AE-T waits for Phases C–E | A thin slice at the gateway, Phase B, with its guarantee stated as a route-level preflight and `coverage.complete: false` naming the unobserved routes; AE1–AE4 unchanged | Posture rule 6: the composed guarantee is claimed only where the resource enforces |
| D39 *(rev 1.11)* | CN | Leave contract net as an unscheduled "auction" packaging candidate subsumed by item 1 | The **commitment companion** (§6.9): scheduled after 1·PR2, Phase C exit, named for the model not the price; the executable form of §13.2 and the third coordination model of the epoch | Verification contracts exist to make coordination contracts trustworthy (§1.2); an award that is not a receipt is a KV write with a hopeful name |
| D40 *(rev 1.16)* | §13.4 | *(our own D35)* A WASM **replacement transaction**: mark the running version draining, switch generation, then **reverse and uninstall** the old one | **Supersede, do not reverse.** No drain, no reverse, no promise about in-flight work — only an atomic generation switch, most of which already exists (provisioner · `withdraw` · evaporation · a consensus slot). Recorded as a decision, not a backlog item | *Drain has no terminal condition here.* Resolution is **by need** against a `CapFilter`, so there is no registry of who resolved what and no way to obtain one without the coordinator this design avoids; a partitioned caller can surface after the drain would have been declared complete. And *"reverse and uninstall"* reads as scope-1 teardown at one dependent and becomes a **scope-3** claim at many — the exact smuggling §13.4 warned about, committed by §13.4 itself. Raised in review, 2026-09-24 |

**Kept without change:** the four-receipt vocabulary; the three trust relationships; the four record types; the three
lifecycle events; term ≠ epoch; fixed allocated rights never reclaimed on disappearance; the asymmetric uncertainty rule;
`DeliveryUnknown`; every "this proves X, not Y" honesty clause; every deferred list.

---

## 8. Corrections to our own claims (2026-09-05)
- We wrote that domains were "the one item likely to touch the wire — the first honest `3.0.0` trigger". Withdrawn (D23).
- Two sentences we wrote the same morning claimed a plain `set_async` surfaces a WAL error as an `Err`. It does not — its
  `bool` is the gossip-queue result and the WAL error was silently discarded. Now logged at `warn`; the receipt is item 1.
- Our `persisted` flag reads `true` when persistence is unconfigured ("no promise broken"). The SDKs model absence as
  `None`/`null`; the Rust type gains a `NotConfigured` state in item 1 PR 2 (D24).
- **(2026-09-06)** Rev 1.0 §6.2 claimed the membership cooldown shortens *live* when a timing intent shortens the
  health-check interval. False: both are fixed at start from the config snapshot; the governor never reads the hot
  timing value. Corrected in §6.2 and D20; the ROADMAP row and the wiki carry dated corrections. The reviewer found it.
- **(2026-09-15, PR 4a)** We described `set_with_min_acks` as giving *propagation evidence* with a `>=` overclaim, and
  scoped PR 4a to narrow the predicate. Both the ADR row and this plan were wrong about the composition: the verb
  **cannot observe its own write's propagation at all**, so with `min_acks >= 1` it times out however widely the write
  spreads. Measured on two connected nodes with the peer holding the value —
  `Err(Timeout { acks_received: 0 })`. Three correct facts compose into it (origin-preserving `sender`,
  fan-out that excludes the origin, anti-entropy re-attributing to the receiver); none is individually wrong, and the
  claim was assembled by reading each site rather than measuring the whole. Recorded in
  `docs/design/contracts-receipts.md` §1a. **Consequence for the plan: PR 4b is reclassified from an enhancement to
  the only PR that can make this verb succeed**, and every row in the §1 inventory now owes a measurement, not a
  reading.

---

## 9. Cross-cutting rules
- **Namespaces reserved at each item's PR 1**, in `src/lib.rs` *and both* front-door lists: `knowledge/`, `mandate/`,
  `log/wiki/`; **explicitly none** for federation, **and none for RA** (records stay outside gossip KV; a discovery
  pointer, if needed, is an existing scoped service capability — rev 1.6).
- **Versioning (rev 1.3, the one rule).** Ship compatible additions on 2.x — "compatible" by Rust's rules, so a public field or type never changes shape: a new representation is added beside the old, which is deprecated, and removal goes to the §6.6 ledger; assess any incompatible public-API or protocol change on its merits (the one protocol candidate is D23's). Companions on their own lines.
- **Every gate is a test in CI** without a live node where possible (the day's pattern: stub servers, fetch recorders,
  in-process writers); Docker suites for the two-mesh and combined scenarios.
- **Documentation ingest**: each PR updates the wiki page it touches and adds a dated `.log/` entry; the wiki lint's
  doc-vs-code sweep and the doc-coverage must-work rule apply to every instruction this plan adds.
- **The parity gate *(rev 1.2)*:** no gateway change ships without the Python and TypeScript SDKs and the operator
  docs in the **same PR**. The SDKs lagged core twice on 2026-09-05 (bearer support; the `persisted` field), both
  found by audits, neither by a rule.
- **The public surface as code *(rev 1.2, tightened 1.3)*:** one routing-defined list of public routes
  (`pub fn public_routes()`) with a test that diffs it against `docs/operations/rbac.md` and the wiki security page
  **and** an executable authentication test per route class (401 without a bearer on every non-public route; never
  401 on the public set — `regression_node_level_routes_require_bearer_when_token_set` is the seed). Code and
  documentation can agree on a wrong classification; only the executable test says what the router does.
- **Secrets never become observability *(rev 1.3)*:** `GatewayCaller` carries a resolved principal and granted
  scopes — **never the reusable credential itself**; replay bundles capture external inputs **redacted of bearer
  credentials and keys**, with a protected-artefact class for anything that cannot be redacted and still reproduce;
  audit and trace records carry verified claims and scoped attestations, not tokens. **Item 8 (threat model rev 2)
  specifies** verified claims, scoped attestations, redaction rules and protected reproduction artefacts — the
  identity and replay features both depend on it.
- **Every implementation PR states, in its description *(rev 1.3, the reviewer's discipline)*:** the guarantee ·
  its assumptions · the enforcing component · the failure behaviour · **the test that would detect its violation**.
  A PR without the five is not ready for review.
- **Verification infrastructure is a named line *(rev 1.2; owners + gates 1.3)*:** the nightly scale runner (100-node, resilience,
  entry-volume) is owned here — it has failed in its Docker image build for days and Scalability has carried a
  stale score for many runs; items 2 and 4 make scale claims that need it green. Plus **on-disk golden fixtures**
  (WAL + snapshot files from each released format) replayed in CI, since item 1 will change the format and today
  nothing tests that an old file still replays. **Owners and gates (rev 1.3):** V1 the nightly runner — owner: the
  maintainer running `scripts/launchd/`; gate: three consecutive green `resilience` + `entries` nightlies with the
  `scale` row classified, a Phase A exit condition. V2 golden fixtures — owner: item 1's PR 1; gate: a CI job that
  replays a fixture from every released on-disk format, a Phase A exit condition.
- **The research track is cross-linked *(rev 1.2; §13 rev 1.5)*:** the replay harness (6) is a reproducible-experiment engine and
  the combined-feedback scenario (4) is a case study for the three-arm work-distribution paper, the way the council
  substrate already doubles as Paper 1's case study — planned once, cited from `docs/wiki/domain/publications.md`.
- **Identifiers in paths *(rev 1.7)*:** the substrate's identifiers are hierarchical (consensus slots `lock/{name}`,
  `consistent/{key}`, `leader/{group}`; soon knowledge streams `knowledge/head/{issuer}/{stream}` and mandate refs).
  **A read route keyed by such an identifier captures the path tail** (`/consensus/{*slot}`, shipped 2026-09-06),
  so an operator types the identifier exactly as a receipt or a runbook shows it, and the percent-encoded form keeps
  working; **writes carry identifiers in the JSON body**, as `cross_group_propose` already does. Chosen over
  "encode always" because hand-typed runbook URLs are where the alternative fails silently — the one-segment
  `/consensus/{slot}` 404ed the runbooks' natural URL for two months (wiki-lint ledger 2026-09-06). Items 3 and 5
  apply the rule to their read routes at PR 1; the scope table keys on the pattern, so the key changes with it.
- **Deferred, by decision:** a policy DSL; automatic algorithm selection; distributed transactions; aggregated
  reputation; inferred observer independence; mandatory LLM judgment; consensus over truth; authenticated SWIM;
  transitive federation; dynamic quota transfer; delegation of mandates; replicated authority.

## 10. State of play — what is delivered, and what is left

*Rewritten at rev 1.15 (2026-09-23). This section had been a queue of next steps since rev 1.14
(2026-09-15) and was nine releases stale: it still opened with "Item 1, PR 1 — this unblocks
everything", which landed on 2026-09-13. **The queue is kept below as §10.1, unedited**, because the
order things were done in is part of the record — but it is history, not instructions. The gaps this
section names — V1, AE4, the oscillation not posed — are on the one dated page,
`docs/operations/what-is-proven.md`, beside every other gap the repository states; this section keeps
the detail.*

### 10.1 Delivered

**All eight items are complete**, across v2.5.0 → v2.12.0, wire **v12** unchanged throughout and
every change additive on the 2.x line:

| Item | Delivered | Where |
|---|---|---|
| **1 Contracts** | PRs 1–7: the ADR + regression floor, stable identities, typed receipts, required local sync, the exact-identity ack, persisted-by-peer, the effects companion and gateway/SDK parity | v2.5.0–v2.8.0, `mycelium-effects` |
| **6 Replay** | PRs 1–7: the inventory, the `mycelium-sim` kernel, every seam (incl. the scheduler seam), scenarios A/B/C, the checked-in corpus | v2.8.0, v2.9.0 |
| **2 Domains** | PRs 1–11: the ADR, trust bundles, filtered catalogues, the A2A-carried credential, gateways and budgets, partition/revocation, the transport, the release gate over a two-mesh **Docker** suite, the signed catalogue, body binding, TLS pinning, **and row 11** — SDK verbs and a third domain | v2.8.0 → 2026-09-23 |
| **3 Knowledge** | typed records, evidence-aware resolution, the semantic gate's three negatives | v2.8.0 |
| **4 Stability** | the ADR, the control contract, the allocated-rights ledger, every governor and the provisioner through the contract, companion admission control, the §7 profile ladder + shadow-mode runbook | v2.8.0, v2.9.0 |
| **5 Mandates** | PRs 1–5 + D4: the fence inside the store's own atomic boundary, lifecycle events, the handover journal, scenario B | v2.8.0, v2.9.0 |
| **7 Caller identity** | `GatewayCaller` on every dispatch path, four negatives, the secure profile — and, at row 11, the same rule across a domain boundary | v2.5.0, 2026-09-23 |
| **8 Threat model rev 2** | published and cited by items 2/3/5 | v2.5.0 |

Beside them: **CN1–CN3** (`mycelium-commitment`, the contract net — the epoch's thesis made
executable), the **AE slice's public half** (the evaluator seam, the evidence journal and its
reader, the execution record, AE1's mandate binding, `mycelium::ae_contract`), **RA0–RA6 and
AE-T/AE1–AE4 privately**, and **§12 complete** — the demonstration gallery, guide chapters 18–24,
the ops runbooks, both decks, the philosophy, the front door, the companion onboarding checklist,
the Phase-C adversarial self-audit and twelve fuzz targets.

**Two structural corrections the plan carried for weeks**, recorded because the plan was wrong and
the code was right: items 2, 3, 4 and 5 shipped **in core** (`src/federation/`, `src/knowledge/`,
`src/control/`, `src/mandate/`), not as the separate `mycelium-federation` / `mycelium-knowledge` /
`mycelium-control` companions §1.2 names; the three crates that did appear are `mycelium-sim`,
`mycelium-effects` and `mycelium-commitment`. And §6.6's `3.0.0` removal ledger is complete with its
non-warnings costed, rather than open.

### 10.2 What is left

Two things, and **neither is blocked on code we have not written** (a third and fourth were closed
on 2026-09-23 and are struck through below):

1. **V1 — the nightly scale runner.** A **Phase A** gate that has never been met: the self-hosted
   box is offline, so the job queues silently. Nothing scale-related can be evidenced until it is
   green, and it is the one gate in the whole axis that is infrastructure rather than engineering.
2. **The four joint AWS/GCP runs** of the AE slice (§6.8, AE4). Both scenarios pass locally against
   the stub consumer; §6.8 says in as many words that neither a fixture nor one cloud closes that
   gate. It needs the counterparty, not another commit. AE4's operator and SDK examples travel with
   it.
3. ~~**Two open design questions**~~ — **both decided and implemented 2026-09-23** (PR #365).
   `mycelium-commitment`'s offers and awards now carry provenance: the crate's first rule (*no
   component assigns another participant's obligation*) had nothing enforcing it, and a forged
   offer would have **passed the award's own check**, because a pure rule over forgeable inputs
   verifies that the rule was applied and not that the inputs were real. Signing was chosen over
   binding a record to its writer because **anti-entropy carries no author** — writer-binding would
   have held on the gossip path and evaporated on the repair path. And the **federation edge now
   meters calls per partner** (`CallPolicy::max_in_flight_per_partner`, an RAII slot, `AtCapacity`
   / -32004), the mirror of `GatewayPool` on the other side of the same edge; the M7
   shared-observation alternative was rejected because it would put foreign domain names into
   `sys/` (D7) and is unbuildable without this counter anyway. Both carry stated limits rather than
   implied ones: a signature's strength rests on `require_identity_proofs`, which is **default-off**
   — it was flipped on 2026-09-23 and reverted on 2026-09-24; the cause stated here at the time (two
   independent gossip writes, a window a leader election could be decided inside) was **wrong** — the
   failure it was blamed on ran without TLS, where the flag is inert — and the two-writes window was
   closed by construction in 2.14.0's sealed record (`sys/identity-signed/`); what keeps the default
   off is the residual the security page states, trust on first sighting of an unseen node, which
   anchors close and proofs do not (`docs/wiki/dev/security.md` § *The identity-proof window*,
   corrected 2026-10-09) — and the cap is per gateway (N gateways ⇒ N × cap) and
   bounds concurrency rather than rate. Note that even *with* proofs required the signature would
   not establish identity: first sighting remains trust-on-first-use, which anchors close, not
   proofs. The caveat is therefore still live, and acting on it means anchors.
4. **§13's two recorded questions** — the composition hypothesis and reversible components — which
   are explicitly *not* v3 deliverables and open the next epoch.

**One claim to read precisely.** Phase E's *"combined-feedback scenario green"* is met **in the
bounded sense scenario C states**: with the loop-breakers on every swept schedule settles and with
them off at least one does not, under the shipped decision functions. The ADR's sharper sentence —
*several loops can oscillate together while each is stable alone* — is **not shown**, and the
2026-09-22 measurement recorded why: the three loops share one state variable, so neither isolation
method available can pose the question. That is a known limit of the demonstration, not a gap in the
control work.

### 10.3 The original queue, as it ran *(kept verbatim; history, not instructions)*

1. **Item 1, PR 1** — the contract ADR (with D8, D11) and the regression floor. *(This unblocks everything.)*
2. **Item 6, PR 1** — the nondeterminism inventory with D13 and the trace schema.
3. **Item 4's cooldown fix** — standalone, this week.
4. **Item 1, PR 4a** — the exact-identity ack; fixes the live `>=` overclaim.
5. Item 2's ADR (D5–D7) in parallel, since it has no code dependency on 1 or 6 for its discovery release.
6. **Item 7 (gateway caller identity)** — small, standalone, closes a live security-design gap *(rev 1.2)*.
7. **Item 8 (threat model rev 2)** — a document; gates items 2, 3, 5 *(rev 1.2)*.
8. **Fix the nightly scale runner's image-build deadline** — nothing scale-related can be evidenced until it is green.
9. **RA0 done 2026-09-06** *(rev 1.6)*: `mycelium-reason` 0.6.2 omits the unknown token split. **`operation_id` /
   `attempt_id` go into item 1's PR 2** with the other stable identities; RA1 waits for 4·PR1.
10. **Phase A's §12 lines** *(rev 1.4)*: the philosophy revision and the concepts-chapter vocabulary travel in item 1's
   ADR PR; the receipt-ladder example is item 1 PR 3's gate; the core deck's federation and PAIR slides are re-linted
   at the Phase A exit.
12. **Rev 1.10 re-sequence (2026-09-13) — the queue as it now runs, in order:**
    1. **Item 7** first, not sixth: `GatewayCaller` on `tools/call` and `/a2a`, four negative cases, secure profile refuses legacy dispatch. Small, standalone, and the precondition of everything commercially visible.
    2. **Item 1 PR 1** in parallel (the contract ADR carries AE0's action-envelope identities — `operation_id` / `attempt_id` — so AE-T never mints a second identity scheme).
    3. **AE0** as a one-page ADR beside item 1's: the envelope, the evaluator interface, D37's adapter choice, the catalogue identity (handover seam 1) and the negative fixtures. No code.
    4. **AE-T T2–T4** directly after item 7 lands: evaluator + Cedar adapter at the gateway, the signed `AuditSink` exporter, the procurement mapping subset; the T-gate closes Phase B's AE line.
    5. **The cooldown parameter** (item 4, `membership_governor.rs:216`) and **item 8** travel alongside; neither blocks AE-T.
    6. Item 6 PR 1 and item 1 PR 4a keep their places; nothing else in this list moves.
13. **Rev 1.11 (2026-09-13):** the **commitment companion** (§6.9, contract net) enters the queue directly after item 1 PR 2, as CN1; it is the first gallery entry to show the epoch's thesis (§1.2) executable.
15. **Rev 1.14 (2026-09-15) — PR 4b done; the Phase B replica-sync line is closed.** The origin
    **asks** rather than watching: each peer is sent the operation's identity, checks its store for
    that exact stamp and content, forces an `fdatasync`, and answers. No wire change (it rides the
    existing RPC layer), no retained operation status, no per-entry durability tracking — the three
    properties that made a simpler design unnecessary are in ADR §1a. The verb **moved up a layer**:
    `KvHandle` holds only `CoreCtx` and core knows nothing about RPC by design, so
    `GossipAgent::set_with_replica_sync` replaces `KvQuorumExt::set_with_min_acks`, which is now
    `#[deprecated]` and still cannot succeed. Phase B's gate — *a peer that acknowledged persistence
    holds the record across its own crash/restart* — is met by
    `an_acknowledged_replica_still_holds_the_record_after_restart`. PR 4a's pin was replaced in the
    open by `a_peer_holding_the_write_acknowledges_it`.
14. **Rev 1.13 (2026-09-15) — PR 4a done, and what it changed about 4b.** Item 1 PR 4a landed: the ack requires the
    payload's `content_hash`, the newer-overwrite false positive is gone, and the §8 floor row moved with it. It also
    established that `set_with_min_acks` **cannot succeed on today's substrate** (§8 correction, ADR §1a), which
    promotes **PR 4b** from "the persisted-by-peer protocol, later" to the next item on the item 1 line: it is the only
    work that can make a shipped verb return what its name says. The gap is pinned by
    `a_peer_holding_the_write_still_produces_no_acknowledgement`, which 4b flips.
11. **Done 2026-09-06:** `set_with_min_acks` documented honestly at all seven sites (rustdoc, both SDK READMEs and
   docstrings, two guides) — the reviewer's "document its actual semantics immediately".

## 11. Revision log

- **rev 1.15 (2026-09-23):** **§10 rewritten as a state of play.** It had been a queue of next steps
  since rev 1.14 and was nine releases stale — opening with *"Item 1, PR 1 … this unblocks
  everything"* ten days after PR 1 landed. All eight items, CN1–CN3, the AE slice's public half and
  §12 are delivered (v2.5.0 → v2.12.0, wire v12 unchanged); item 2's **row 11 closed 2026-09-23**
  (SDK verbs, a hostile network, more than two domains). Two structural corrections recorded: items
  2/3/4/5 shipped **in core** rather than as the companions §1.2 names, and the `3.0.0` ledger is
  complete. What is left is named in §10.2 and is four things, none blocked on unwritten code: **V1**
  (the offline nightly runner, a Phase A gate), the **four joint AWS/GCP runs** (AE4 — it needs the
  counterparty), two open design questions, and §13's recorded questions. Phase E's combined-feedback
  claim is restated in the bounded sense scenario C actually supports. The original queue is kept
  verbatim as §10.3, because the order things were done in is part of the record. No engineering
  change; `ROADMAP.md § v3.0` and `CLAUDE.md` updated in the same pass, both of which were carrying
  the same staleness.
- **rev 1.12 (2026-09-13):** §12 brought up to date with revs 1.9–1.11 — three gallery rows (AE-T at the gateway on
  the public reference evaluator; AE scenario 1; the redistribution workload re-run as contract net beside its tuple-space
  and blackboard versions), the boundary note (public entries demonstrate the seam; adapters, exporter and cloud pack are
  private), concepts vocabulary for AE and CN, two guide chapters (authorising actions at the gateway; commitments), guide 16's
  tier cross-reference, runbook rows (evaluator profile, evidence export, decision counters, `cn/`), an Ops Console panel, and
  the decks leading with the wedge. Delivery surfaces only; no engineering change.
- **rev 1.11 (2026-09-13):** the coordination sense of "contract" restored. §1.2 states the two senses and their
  relation (verification contracts serve coordination contracts); **§6.9** gives contract net its slot as the
  **commitment companion** (CN1–CN3, Phase C exit, may begin after 1·PR2) with the one-to-one mapping to §13.2's five
  records and verified anchors; D39. §13.2 now points at §6.9 as its executable form. No phase moves.
- **rev 1.10 (2026-09-13):** **AE-T**, the thin vertical slice — item 7 moved to the front of §10's queue;
  an `ActionEvaluator` + one in-process Cedar adapter at the gateway (D37, provisional), a signed `AuditSink`
  exporter to the handover's envelope, one reviewed mapping subset, scenario 2 end-to-end locally as a new
  **Phase B** exit (D38). Code anchors verified. Guarantee stated as a route-level preflight; AE1–AE4 and the
  four-run joint pack unchanged. Motivation recorded: the NovusLens loop is the axis's decisive commercial
  demonstration and was its furthest-from-runnable item.
- **rev 1.9, same-day refinement (2026-09-12):** standards/profile matrix, reviewed business
  mappings, distinct deployment reports and negative acceptance cases added to AE; no new
  universal policy language or NovusLens runtime responsibility.
- **rev 1.9 (2026-09-12):** project-owner-requested runtime authorisation and evidence slice,
  §6.8 / D36. Adds AE0–AE4 phase exits, a replaceable policy evaluator, protected-resource
  enforcement, separate outcome evidence, two real runtime scenarios and the four-run AWS/GCP
  joint acceptance pack. Adopted scope only; no implementation or acceptance asserted.

- **rev 1.8 (2026-09-09)** — §13 becomes **two recorded questions**. New **§13.4**: a third-party "context paradigm"
  paper (reactive dependencies + `ctx.effect` inverses composing LIFO on unload) assessed against Mycelium — the
  spatial half already ships (the three capability watchers, schema-filtered `CapFilter`, the confined WASM host,
  catalogue + provisioner as a distributed loader, `withdraw` → `uninstall` → tombstoned advertisement), and three
  divergences are recorded: **D33** "undo" names three scopes — local teardown (modest gap: non-lexical ordering,
  teardown that must await, an inspectable ledger), absence (evaporation, needs nobody alive), and an effect others
  have acted on (**not undoable**: by Promise Theory, the philosophy's own fourth derivation, a promise given and
  observed cannot be negated, so the downstream state is another agent's and an inverse into it is an imposition —
  compensation, a *new* promise, is the only permitted move) — so restoration vocabulary stays in the first and
  *inverse* never travels to the third; **D34** no new crate — the local fiber
  runtime is the in-process half of item 1's effects companion, **D35** the
  gate is item 1's ADR, not all of v3, with only the WASM-host replacement transaction eligible to ride inside the
  axis as a §12 gallery entry. The gossip KV must not become the unified context (read-then-restore is a stale-read
  hazard; contribution-keyed state, as `facts/{node}/{field}` already does). New **§13.5**: the research question —
  *which composability results survive when undo is evaporative rather than inverse-applied* — answerable with no
  code, recorded on the research track. The paper itself is not in the repository; vendor the reference before
  pursuing it.
- **rev 1.7 (2026-09-06)** — **identifiers in paths** (§9): read routes keyed by a hierarchical identifier capture
  the path tail; writes carry identifiers in the body. Shipped for `/consensus/{*slot}` the same day (the runbooks'
  natural lock URL had 404ed since 2026-07-10; found by wiki-lint). Items 3 and 5 inherit the rule at PR 1.
- **rev 1.6 (2026-09-06)** — the **RA slice** (§6.7) from a third-party resource-accounting proposal, vendored under
  `external/2026-09-06-ra-resource-accounting.md`: attributable resource accounting composed from items 1, 4, 6 and 7
  — three profiles in the guardrails tier vocabulary, hard bounds in native units only, reserve-before-dispatch with
  retained exposure on timeout, the conservation identity, true-value overspend recording, a durable outbox with
  authenticated pull, records outside gossip KV, a coverage event. Verified against HEAD `8f2498d`; the façade's
  fabricated token split fixed the same day (**`mycelium-reason` 0.6.2**, RA0). Four divergences: **D29** the minimal
  contract with money out of the hard-bound vocabulary, **D30** RA1 after item 4's ADR, **D31** a stub consumer in
  CI, **D32** responsibilities not roles. Cross-referenced from §2 (map + phases A/C/D/E), §9 (no namespace), §10 and
  §12.1; nothing renumbered.
- **rev 1.5 (2026-09-06)** — from the reviewer's post-axis assessment and our exchange on it: **item 3 gets two
  gates** (a semantic gate in Phase D's exit — misleading evidence cannot erase a conflicting observation, refresh
  expired evidence or confer authority; and a behavioural experiment on the research track measuring errors *and*
  opportunity costs against ordinary resolution); **§13** records the agreed position — the axis' novelty is the
  composition, not a primitive; correctness work is not novelty; the positioning sentence; the prior-art set incl.
  the OSGi/Paremus lineage; a **commitment is a composition of five records, not a subsystem** (**D28**, the reviewer
  withdrew the planner); the composition hypothesis with the four-arm instrument, run only when items 3, 4, 5 exist;
  the co-op supply-disruption demonstration; replay's counterfactual limit. Scheduled inside phases A–E: only the
  semantic gate.
- **rev 1.4 (2026-09-06)** — **§12 Delivery surfaces**, from the maintainer's requirement that the roadmap include
  compelling examples (refresh + new), developer and operations documentation re-alignment, and both presentations:
  six lines (S1 examples — one decisive demonstration per item plus the refresh of every ack-showing example; S2 dev
  docs — concepts with each ADR, how-to chapters with each release gate, wiki pages, the audit tools' own
  inventories; S3 ops runbooks in the same PR as the knob; S4 the core and customer decks at Phase A and C exits
  under `/publication-lint`; S5 the philosophy revision with item 1's ADR; S6 front door, companion onboarding
  checklist, migration notes per deprecation, a Phase-C adversarial self-audit + fuzz targets, the analysis series,
  a research candidate). Each gated by an existing mechanism; **no phase exit while its §12 lines are open** (§2).
  No decision-register change — the reviewer's plans contain no documentation, example, or presentation lines;
  §12 is ours.
- **rev 1.3 (2026-09-06)** — the reviewer approved rev 1.2 as the strategic baseline with four implementation
  requirements, now recorded: **D26** atomic remote enforcement incl. ordinary writes (`--atomic`,
  `--force-with-lease` on the mandate ref, fail closed; local `verify` through commit); **one compatibility rule**
  (header, §4.2, §9, D23) and **D24 made genuinely additive** (new representation + deprecation, not an enum-for-bool
  swap); **Phase A's exit gate** now carries items 7 and 8 and the two verification lines (V1 nightly runner,
  V2 golden fixtures) with owners and gates; the public-surface rule requires **executable** auth tests, not doc
  agreement; a **secrets-never-become-observability** rule tying `GatewayCaller` and replay bundles to item 8;
  **D27** — item 7's contract (originating principal · gateway acting · authority for this request; auth-layer
  constructed, node-attested; four negative cases; legacy impersonation only under `legacy`); the **per-PR five-part
  statement**. Also **D25** (NANDA boundary, from our own question). Scope otherwise stable; the next action is
  unchanged: contracts ADR + replay foundation, with item 7 as immediate security work.
- **rev 1.2 (2026-09-06)** — six additions from our own 360 review after rev 1.1: items **7** (gateway caller
  identity inside a domain) and **8** (threat model rev 2) as near-term Phase-A work; the **`3.0.0` removal
  ledger** (§6.6); the **parity gate** and **public-surface-as-code** rules; **verification infrastructure** named
  (nightly runner, on-disk golden fixtures); the **research-track** cross-link. And the `set_with_min_acks`
  wording corrected at seven sites (not a plan change — a live doc overclaim the plan had deferred to PR 1).
- **rev 1.1 (2026-09-06)** — after the reviewer's response to rev 1.0. Adopted: the decisive mandate invariant and the
  per-mechanism transaction specification (§6.3, D1); D2 made conditional on D4; D8's application-visible
  visibility/durability contract; D24 (`persisted` tri-state); D6 crypto-not-trust; D14 minimum-bundle sufficiency +
  divergence detection; posture rules 5 (attribution outlives authority) and 6 (a named mechanism is not the composed
  guarantee); Phase B's peer-durability crash/restart gate; item 3's "initial API release" wording. **Corrected:** the
  live cooldown coupling (§6.2, D20, §8). The reviewer's closing risk — *treating the existence of an appropriately named
  mechanism as evidence that the stronger composed guarantee follows* — is now posture rule 6.
- **rev 1.0 (2026-09-05)** — consolidation of the six entries into one plan.

## 12. Delivery surfaces — examples, documentation, presentations *(rev 1.4)*

The reviewer's six plans are engineering plans; rev 1.0–1.3 kept that shape. That is a gap for a programme whose
posture is *expressible ≠ supported*: a contract nobody can run, read about, or see demonstrated is a claim. This
section names the **non-code deliverables** of the axis, ties each to the phase that produces the thing it
describes, and gates each with a mechanism the repository already has — the three lint skills (`/wiki-lint`,
`/doc-coverage`, `/publication-lint`) and the analysis series — rather than a new process. **Rule: no phase exit
is declared while its §12 lines are open.** The §2 table's exit gates are engineering gates; §12 is the
alignment gate that sits beside every one of them.

| Line | What ships | When | Gate (existing mechanism) |
|------|-----------|------|---------------------------|
| **S1 Examples** — refresh + new | See §12.1 | each item's decisive demonstration lands **before** that item's release gate is called met | `examples/README.md` matrix row · CI-run · `__CONCEPTS__` + Ops Console link for browser examples ([UI-example contract](../wiki/dev/ui-example-contract.md)) |
| **S2 Dev documentation** | See §12.2 | concept vocabulary with each item's PR 1 (the ADR); the how-to chapter with its release gate | `/doc-coverage` — a new matrix row per concept, no ✗ cell at the phase exit; `/wiki-lint` doc-vs-code clean |
| **S3 Operations documentation** | See §12.3 | runbook rows in the **same PR** as the operator-facing change (the parity gate, §9, already says so for gateway changes — this extends it to every operator knob) | `/doc-coverage` Ops cells; the must-work rule (an instruction that silently no-ops is *Thin*) |
| **S4 Presentations** — core + customer | See §12.4 | at **Phase A** exit (first shipped tranche) and **Phase C** exit (federation + effects demos); re-linted at every companion release | `/publication-lint` clean — every "shipped" claim cites a tag; roadmap items carry their phase status |
| **S5 Philosophy** | See §12.5 | with item 1's ADR (Phase A) | `/publication-lint` (the philosophy is a lint target); the analysis series' dimension 1 |
| **S6 The rest** | See §12.6 | as listed | as listed |

### 12.1 Examples — the gallery is the proof

*Refresh existing.* Every example that calls a verb whose ack changes meaning under item 1 shows the receipt it
gets back — the zero-setup ladder (`hello_mesh`, `distributed_lock`), `three_node_demo`, the coop suite's
consensus and mailbox demos, the LangGraph checkpointer ladder (chapter 15), and the Ops Console (an operator's
first contact with `persisted` / `local_durability`). Refresh is not decoration: an example that keeps printing
"ok" for a write the receipt says was *not* durable is an overclaim in code.

*New, one per item — the decisive demonstration, at the coop/blackboard bar (README block per the examples doc
template, constructive domain, CI-run):*

| Item | Demonstration | Kind |
|------|---------------|------|
| 1 Contracts ✓ *(2026-09-19)* | the **receipt ladder**: the same write under `none` / `local` / `required-sync` / peer-persisted, then a peer crash — which receipts survive, which were only claims | CLI + Docker (crash) |
| 6 Replay ✓ *(2026-09-19)* | **replay a bundle**: the WAL/snapshot race captured as a bundle, replayed to the failing witness, then the fix replayed green | CLI (`mycelium-sim`) |
| 2 Domains | **two meshes, one exported service**: discovery without merging, a call across the edge, a partition, a revoked gateway — as a `*_viz` browser example so the boundary is *visible* | browser + Docker |
| 3 Knowledge | in the coop world: "which pantry is really open" — claim, observation, assessment, and two readers with different acceptance policies resolving differently from the same evidence | CLI |
| 4 Stability ✓ *(2026-09-19)* | the **control-envelope viz**: allocated rights and budgets under load, the `enforce-allocated` profile versus advisory, and the combined-feedback scenario | browser |
| 5 Mandates ✓ *(2026-09-19)* | **curator handover** in the council substrate: appointment, an atomic-enforced write, expiry, revocation mid-write, attribution surviving the handover | CLI over `GitStore` |
| RA *(rev 1.6)* | **two budgeted domains**: seven and five attempt rights, a retry, a timeout with unknown charge, a race for the last right, the ledger owner killed and restarted, the consumer disconnected then fed duplicated out-of-order reports — at most twelve attempts, never negative, unknown never released, identical accounting on replay, and the disabled-guard run *fails* | CLI + Docker |
| AE-T *(rev 1.12)* | **enforce a remit at the gateway**: a maintenance co-op agent calls tools through `POST /mcp`; a benign job outside its declared remit is refused at the gateway (`deny`, effect `none`) with the checked constraints and `policy.revision` printed; an explicit prohibition; an incomplete allow-list reads *authority not established*; the exported evidence batch names the gateway as the only observed enforcement point (`coverage.complete: false`) — **runs on the public reference evaluator**; the Cedar adapter and the NovusLens exporter are private and are shown only in the private gallery | CLI (public) · browser panel in the Ops Console |
| AE *(rev 1.12)* — **CLI half landed 2026-09-22** (`examples/coop/.../procurement_authority`, on the public seam + reference evaluator, CI-run in `coop/ci_smoke.sh`; the Docker half and the four cloud runs are **not** done) | **procurement authority**: an approved declaration, a reviewed mapping, a deployed policy revision; a purchasing co-op agent's valid approval, its over-limit attempt refused with no business effect, a deliberately misconfigured route whose recorded effect exposes the enforcement gap, an authorised intervention, outcome observed separately, one observation corrected with history kept — scenario 1 of §6.8, at the gallery bar, against the stub consumer | CLI + Docker (public seam + reference) · the four AWS/GCP runs (private pack) |
| CN *(rev 1.12)* | **the redistribution example re-run as contract net** (`mycelium-tuple-space`'s `redistribution` / `redistribution_viz` today): the same surplus-food workload where drivers *offer* against announced pickups, one award per pickup (the tuple-space lowest-candidate rule), the award a receipt, a report, an assessment — beside the tuple-space and blackboard versions so the three coordination models are compared on one workload; a double-award witness in CI | CLI + `*_viz` browser |

**Boundary note *(rev 1.12)*.** Public gallery entries for AE-T and AE demonstrate the **seam** (the evaluator hook,
the reference evaluator, the `AuditSink` export shape, the stub consumer); adapters, the signed NovusLens exporter and
the cloud delivery pack are private and never a public claim. A public README block for these two says so in one line.

The Ops Console gains a panel per shipped concept (receipts, domains, mandates, **gateway decisions** — rev 1.12) — it is the operator's demo
surface and the UI-example contract's consumer.

### 12.2 Developer documentation

- **Concepts first.** `docs/guide/00-concepts.md` gains the axis vocabulary with each item's ADR: receipt kinds and
  `DeliveryUnknown` (1); the seams and what a bundle is (6); *domain* versus the NANDA discovery edge (2, D25);
  claim/observation/assessment/acceptance (3); allocated rights and promise strength (4); mandate, term, epoch (5);
  gateway caller identity (7); **action envelope · evaluator · permit/deny/indeterminate · policy revision · coverage · the
  deployment report** (AE, rev 1.12); **requirement · offer · award · report · assessment, and why an award is a receipt** (CN,
  rev 1.12). `building-on-mycelium.md` and the FAQ get the reserved prefixes and the one
  compatibility rule the day they are reserved (§9).
- **How-to chapters** with each item's release gate: a **contracts & receipts** chapter (the receipt ladder as its
  worked example); a **replay & simulation** chapter; chapter 17 (federation) restructured into *public discovery*
  (AgentFacts, unchanged) and **federated domains** (new — trust bundles, exported services, the edge protocol);
  **knowledge**, **stability & control**, and **mandates** chapters for the companions; `error-handling.md` gains
  the receipt outcomes; the cookbook gains one recipe per item. *(rev 1.12)* Two more chapters: **authorising actions at the
  gateway** (the AE-T how-to: declare a remit, load a policy revision, read a decision, export evidence, what the gateway
  can and cannot promise — the wedge chapter, written so an adopter with an existing MCP fleet can follow it end to end), and
  **commitments — contract net** beside chapter 14's tuple-space and blackboard material, completing the three coordination
  models; chapter 14 gains the one-workload comparison. Guide 16 (guardrails) gains a section relating the evaluator's decision
  to the three strength tiers, so the two vocabularies never fork.
- **SDK docs are part of the parity gate** already; this adds the *narrative* side: the Python and TypeScript
  READMEs and the LangGraph chapter show receipts, not just carry the field.
- **The wiki** gets a page per new mechanism (contracts under architecture; replay under testing; domains and the
  threat model under security; the four companions under companions) and `AGENTS.md` routing rules for them,
  ingested with the PR that ships the mechanism — the §9 ingest rule, restated because it is where rev 1.0–1.3
  stopped.
- **`CLAUDE.md`** hot invariants gain the ack-semantics rule (what a receipt proves) and the seam rule (no direct
  clock/RNG/filesystem access in production logic once item 6's kernel lands).
- **The audit tools drift too.** `/doc-coverage`'s concept inventory, `/wiki-lint`'s cited-constants and namespace
  sweeps, and `/mycelium-analysis`'s dimension prompts name the *current* concepts; each gains the axis' concepts
  the day they ship (a hardcoded inventory is the same drift bug one level up — the wiki lint's own calibration
  ledger says so).

### 12.3 Operations documentation

Runbook rows, in the PR that ships the knob: `deployment.md` (sync modes → the required-sync contract; persistence
profiles and what each receipt costs); `production-readiness.md` (durability receipt and golden-fixture replay as
checklist rows); `rbac.md` (the public surface as code; caller identity; `authorized_callers`; the `legacy` profile
and its removal date); a **new `federation.md`** runbook (trust bundles, gateway rotation and revocation, partition
behaviour, what the edge exports and never exports); `observability.md` + `metrics.md` (receipt counters, control
envelopes, evidence freshness); `diagnostics.md` (capturing a **replay bundle from production**, with the redaction
rules item 8 specifies); `audit.md` (mandate lifecycle events, attestations); `tuning.md` and `dynamic-scaling.md`
(allocated rights, budgets); the **shared-responsibility matrix** gains rows for domains and mandates; the threat
model rev 2 (item 8) lands under `docs/design/` and is linked from `crown-jewel.md` and the wiki security page.
*(rev 1.12)* `rbac.md` gains the **evaluator profile** rows (secure / legacy; what indeterminate does; refusal on evaluator error
or unrecognised clause) and the `policy.revision` / deployment-report procedure; `audit.md` gains **evidence export** (the sink,
batch identity, cursors, retention, what a gap looks like to the consumer); `observability.md` gains the decision counters
(permit / deny / indeterminate / unmapped) with the cardinality rule; the namespace table and both front-door lists gain `cn/`
at CN1. The private repository's runbooks (the Cedar adapter, the exporter's enrolment, the cloud pack) live there.

### 12.4 Presentations — core and customer

- **The wedge leads both decks *(rev 1.12, §1.5)*.** The first capability slide after the architecture is *enforce your remits
  where the agents actually act*: a gateway in front of the MCP tools and A2A endpoints an adopter already has, decisions
  and evidence with honest coverage. Receipts, replay and domains follow it as what makes that trustworthy. Labelled
  **planned** until AE-T's T-gate is met on a tag, then **in CI**, never "shipped" while the adapter is private-only.
- **Core deck** (`docs/publications/presentation.html`, engineer-facing): the architecture story gains the second
  epoch — receipts as the honest ack, replay as the verification engine, *domains are not NANDA* — with every
  claim labelled by phase status (**shipped** with a tag · **in CI** · **planned**). The deck's existing federation
  slide and the PAIR-shaped slide are the two that change first.
- **Two positioning sentences, one per deck *(rev 1.5, §13.1; customer sentence added 2026-09-06)*.** Engineer-facing
  (the core deck): *a distributed coordination substrate for autonomous agents, combining local decision-making with
  evidence-aware capability selection, scoped authority and bounded federation; its coordination contracts are tested
  through deterministic replay.* Buyer-facing (the customer pitch): *Mycelium enables independently governed agents to
  coordinate through a shared medium, with explicit evidence, bounded authority and verifiable outcomes — while
  preserving local autonomy and disagreement.* The first names mechanisms; the second names outcomes. Neither makes a
  "unique", "first", or new-category claim, and neither is used until the tagged release it describes exists.
- **Customer deck** (`customer-pitch.html`, buyer-facing): the *Honest next* card is rewritten to name **gateway
  authorisation with attributable evidence** first *(rev 1.12)*, then typed durability receipts, deterministic replay, and
  federated domains as the next capabilities; the security list gains
  caller identity and the threat model once they ship; "no third-party production deployment yet" stays until it is
  false. The deck's discipline — demonstrated versus next, never roadmap sold as shipped — is the point of
  `/publication-lint`, and the lint runs at each phase exit and each companion release, not on a calendar.
- **Derived PDFs** are regenerated from source at the same points; the source is what is linted.

### 12.5 Philosophy

§1.4 claims this axis is the philosophy's own trajectory. The philosophy must say so itself, or §1.4 is our
assertion about a document that does not make it. With item 1's ADR: the *contract* is added to the property
list (an ack names what it proves); posture rules 3 (the three admissible shapes of prevention) and 6 (a named
mechanism is not the composed guarantee) become litmus tests; Property 7's epistemic symmetry is extended to
evidence (item 3: a reader decides acceptance, the substrate never decides truth). This is the WHY cell for the
axis in the doc-coverage matrix; without it every new row is ~ at best.

### 12.6 The rest — what else belongs on this list

- **Front door refresh** at each phase exit: `README.md` (capability list, companion table), `docs/README.md`,
  `docs/plans/README.md`, and the `CLAUDE.md` on-ramp's *Active work* paragraph — the pages a newcomer reads before
  any chapter.
- **A companion onboarding checklist**, since the axis adds up to five crates (effects, `mycelium-sim`, the
  federation companion, `mycelium-knowledge`, `mycelium-control`, plus mandates over the wiki): a Cargo feature
  line, a CI job, a Docker-suite membership where it makes a cross-node claim, a row in
  `docs/operations/companions.md` and the wiki companions page, a gallery entry, an SDK verb where it has a gateway
  route. The checklist is a wiki page; a companion missing a row is a lint finding.
- **Migration notes per deprecation.** Every §6.6 ledger entry ships with a `CHANGELOG` migration note and a
  guide paragraph the day it is deprecated, not the day it is removed — the ledger is a promise to adopters, and
  the migration text is how the promise is kept.
- **An adversarial self-audit at Phase C exit**, the v2.2.0 pattern (five passes, findings fixed before the
  release), run against items 1, 2 and 7 together — because those three compose into the first *composed*
  guarantee this plan makes (a durable, attributed, cross-domain effect), and posture rule 6 says composed
  guarantees are established by argument *and* gate, never by naming. **Fuzz targets** for every new parser on a
  trust edge (trust bundles, the edge protocol frames, replay bundle decoding) join the existing input-fuzz gate.
- **The analysis series** (`docs/analysis/ratings.md`) keeps running; the axis does not get a dimension of its own.
  What changes: the rotating deep-dives take the axis' items as they ship, and the falsification quota's probes
  target composed guarantees first (rule 6).
- **Research track:** already cross-linked (§9). Added here only as a *candidate*, not a commitment: the receipt
  vocabulary and the replay harness together are the material for a third paper (typed receipts in a
  coordinator-free substrate); decide after Phase B, when the peer-persisted protocol has data.
- **What is deliberately *not* here:** a marketing site, a video, a certification programme, a training course.
  The gallery, the guide, and two decks are the whole persuasion surface, by decision (the publications README).

---

## 13. Beyond the axis — two recorded questions *(rev 1.5, 1.8; recorded now, run later)*

**Neither is a v3.0 deliverable.** The axis delivers their prerequisites and their gates; the questions themselves
open the *next* epoch, and their results decide whether there is one. **Nothing in this section is scheduled inside
phases A–E**, with one named exception (§13.4's replacement transaction, and only as a §12 gallery entry). Both are
recorded here rather than left to memory, because a five-phase programme with no calendar is exactly where an
unwritten idea is lost — and because each was argued once already and should not be re-argued.

- **Question one — the composition hypothesis** (rev 1.5, §§13.1–13.3): can local participants reorganise work
  from the axis' own records, with less manual coordination and no weakened safety boundary?
- **Question two — reversible components and the three scopes of undo** (rev 1.8, §§13.4–13.5): a
  component-lifecycle *context* paradigm assumes a component's effects can be reversed on unload. Which of its
  results survive where only *local teardown* admits restoration?

On 2026-09-06 the reviewer assessed what a completed axis amounts to and what a further step would need. We
agreed, after one exchange, on a position that §§13.1–13.3 record so it is not re-argued. It is the hypothesis the
axis exists to make testable, and the reason items 3, 4 and 5 have the gates they have.

### 13.1 The assessment we accept

A completed axis makes Mycelium a *distinctive coordination architecture*, with its novelty in the **composition**
— discovery, belief, permission and commitment kept separate, so a participant can discover a service without
trusting its competence, trust its competence without granting it authority, grant limited authority without
admitting it into its domain, and get evidence from a call without that evidence becoming universally accepted
knowledge. It does **not** introduce a new distributed-computing primitive and is not "the first system of its
kind"; the ingredients (gossip, leases, fencing, durable logs, signatures, evidence records, deterministic
simulation) are established, and the prior-art comparison starts there. **Correctness work is not novelty**: items
1, 7 and the persistence fixes remove reasons to dismiss the thesis; they are never presented as differentiation.
The engineer-facing positioning sentence we will use (§12.4 carries the buyer-facing one beside it): *a distributed coordination substrate for autonomous agents,
combining local decision-making with evidence-aware capability selection, scoped authority and bounded
federation; its coordination contracts are tested through deterministic replay.* "Unique", "first" and a
new-category claim are reserved until a source-based prior-art comparison and comparative experiments support
them. That comparison includes Linda, Zenoh, Automerge and FoundationDB **and** the project's documented governance
lineage — OSGi and the Paremus fabric, argued in
[management-as-intent](../wiki/domain/theory/management-as-intent.md) — compared from sources, not assumed
equivalent.

### 13.2 A commitment is a composition, not a subsystem

The reviewer's first proposal made a *commitment* the central application abstraction and had "the system
construct coordination arrangements". We objected that this is the deferred policy DSL plus a planner — the
supervisory machinery the philosophy strips — and the reviewer withdrew both. The agreed definition:

> A commitment links a **declared requirement**, an authorized participant's **acceptance**, the relevant
> **mandate** and **resource allocation**, and the **receipts** and **assessments** that accumulate afterwards
> establishing what happened.

Five records, each keeping its own meaning: a requirement expresses desired work (`declare_requirement`, item 4's
allocated rights); acceptance records someone undertaking it (a signed knowledge record, item 3); a mandate
establishes permission (item 5); a receipt establishes an operation's outcome (item 1); an assessment decides
whether the requirement was satisfied (item 3). A commitment has a lifecycle — at acceptance it references
requirement, authority and acceptance criteria; receipts and assessments arrive later — and needs at most a small
**correlation record** to link the five. No DSL, no new consensus, no service that assigns obligations. **Nobody
assigns another participant's obligations**: obligations arise only through authorized acceptance; a participant
may plan under a scoped mandate, and no planner is permanent. The arrangement of work is *observable through the
records*, not constructed by a component. Posture rule 2 (composition before primitives) applies in full: a
commitment subsystem needs a written argument that this composition cannot express it. *(rev 1.11)* **§6.9 is this
composition built**: the contract-net companion's announce · offer · award · report · evaluation are the five records
with a mechanism each, and no planner.

**The risk that makes it worth testing:** the absence of a planner is not evidence of coordination. The complexity
may simply have moved into participants. The experiment must show that local rules handle dependencies, prevent
conflicting commitments where required, and recover when an obligation becomes infeasible.

### 13.3 The hypothesis and its instrument

> Composing requirements, voluntary acceptance, scoped mandates, allocated resources and attributable outcomes
> allows local participants to reorganise work under changing conditions, with less manual coordination and
> without weakening declared safety boundaries.

- **Instrument:** the existing three-arm harness (`docs/plans/three_arm_workdist.md`), extended to four arms on
  identical substrate, workload, models, tools and budgets: a well-engineered **fixed workflow** · an
  **orchestrator-led** agent system · **the axis with fixed coordination policies** · **the axis choosing among a
  small number of explicit arrangements**. Measured: completion quality, cost, recovery, human interventions,
  authority violations, and performance on unfamiliar disruptions. The report **must expose the cases where the
  fixed workflow or the orchestrator wins**; a result that never does is not credible.
- **When:** record now; **run only when items 3, 4 and 5 are available** — Phase B alone does not supply the
  prerequisites (mandates, evidence, control). Earliest honest slot: after Phase D.
- **Demonstration:** self-contained, in the co-op world, at the gallery bar — three independently governed teams
  (domains) handling a **supply disruption**: a human authorizes an outcome, budget and permitted interventions;
  participants discover capabilities and accept bounded responsibilities; each team keeps its detailed evidence
  local; a key participant disappears and one domain disconnects; the remaining participants revise the
  arrangement within existing authority; conflicting assessments stay visible without stopping useful work;
  completion is established by agreed evidence; a *qualified* lesson about which arrangement helped is retained.
  Human owners can inspect, reject and interrupt at every step. Independent application evidence from a deployment
  is welcome later; the repository's acceptance artefact is this demonstration.
- **What replay can and cannot do here:** item 6 reproduces histories; it **cannot produce counterfactuals** — a
  different action changes subsequent observations and external responses, and replaying the original responses
  yields a convincing, invalid answer. Evaluating a proposed arrangement needs explicit environment models with
  stated limits, scenario variation and sensitivity analysis, item 4's shadow mode, and bounded live experiments for
  what simulation cannot establish. The output is *evidence for a decision with uncertainty attached*, never a
  post-hoc explanation. This is why "automatic algorithm selection" stays deferred (§9).
- **Not launched:** collective learning about arrangements (institutional memory with applicability conditions,
  uncertainty, provenance and expiry) and mechanically-checkable composition properties across a domain edge
  (authority exists · allocated rights cover the obligation · deadlines compatible · no obligation can be left
  unresolved · completion evidence sufficient for the receiving domain) are the two directions after the
  hypothesis holds. Both are compositions of items 2–5; neither is a new subsystem. One vertical slice, one
  bounded experiment, then decide.

### 13.4 Question two — reversible components and the three scopes of undo *(rev 1.8)*

**Provenance.** On 2026-09-09 a third-party paper on a "context paradigm" for component systems (the *Cordis*
calculus: spatial composability = components declare dependencies and activate/deactivate reactively as providers
appear and vanish; temporal composability = every context mutation goes through `ctx.effect`, which returns an
inverse the runtime owns, and a component's inverses run **LIFO** on unload) was assessed against Mycelium in
session. **Vendored 2026-09-24** — Shi, Zhang & Cui, *A Programming Paradigm for Spatiotemporal Composability*,
arXiv:**2608.25512v1** (Peking University · DeepSeek-AI): citation, abstract, stated contributions and a section
map for §13.5's classification work are at
[`external/2026-09-09-cordis-spatiotemporal-composability.md`](external/2026-09-09-cordis-spatiotemporal-composability.md).
The precondition this paragraph set on itself is met.

**The spatial half already exists, and was verified 2026-09-09.** `watch_capabilities`, `declare_requirement` and
`watch_requirement` are the reactive coeffect surface; `CapFilter` filters providers on `schema_id` with input and
output schemas on the advertisement — which the paper lists as an *open problem* for its own implementation; the
WASM host runs components in a per-component wasmtime store with capability-scoped WIT imports, a confined KV
subtree and no ambient WASI; and `InstallableCatalog` + `Provisioner` + the content-addressed artifact source are a
distributed cousin of the paper's component loader (unmet demand → catalogue lookup → verified pull → instantiate →
advertise). `withdraw` already removes the hosted entry, calls `Installed::uninstall`, and drops the registration so
the advertisement is tombstoned, with a regression for the hard case (an install withdrawn in flight must not
resurrect itself).

**⚠ The correction that matters (D33): "undo" names three different things, and only the first admits restoration.**

1. **Local teardown** — a component on a *live* node unregistering what it registered, in reverse order. This is what
   the paper is actually about, and the gap here is **modest**: guard types already do most of it (dropping the
   registration tombstones the `cap/` entry), and Rust's drop order is already last-in-first-out for locals. What an
   explicit ledger adds is ordering across effects that are **not lexically scoped**, teardown that must **await**
   (which `Drop` cannot, hence `Installed::uninstall` being a method), and a ledger an operator can inspect. Bounded
   cost, one node, no distributed claim.
2. **Absence** — the node stopped refreshing. Answered by evaporation: soft state reasserted every refresh interval
   and gone at three times that, needing **nobody alive** to run it (posture rule 5, *roles evaporate*).
3. **An effect another participant has already acted on** — **not undoable at all**, and the reason is
   *authority*, not cost. State it in the vocabulary the philosophy already adopts
   ([Promise Theory](../philosophy.md#the-promise-theory-convergence), Burgess as its fourth derivation): an agent
   promises only its **own** behaviour, and the *assessment* of a promise lives with the **observer**. So a promise
   given and observed **cannot subsequently be negated** — the downstream state is another autonomous agent's, and
   was never yours to write. An inverse reaching into it is an **imposition**, which the theory says cannot be made
   to work and which this substrate refuses by construction. The only move the theory permits is a **new promise**,
   which is exactly what **compensation** is: a fresh effect, itself observable and itself fallible. Cost is the
   secondary argument and it points the same way — unwinding scales with the effect's **causal cone**, not with the
   component, and in a gossip mesh that cone is unbounded and unknowable *by design*, which is why distributed
   transactions are deferred (§9).

Scopes 1 and 2 are **different scopes, not competing mechanisms** — rev 1.8's first draft opposed them, which was a
category error, corrected here the same day. The strategic point is the boundary between 1 and 3: restoration
vocabulary stays inside scope 1, and carrying the word *inverse* upward is how a component-lifecycle paradigm
smuggles in a system-wide rollback — an agent negating a promise others already assessed. Item 1 is already the
honest treatment of scope 3 — receipts paired with **compensation at an application-owned resource**, never with an
undo — and item 6 says the matching thing about history: replay reproduces, it cannot counterfactual. Both are the
promise-theoretic reading: you add a statement, you never retract the fact of the previous one.

**The gossip KV must not become the unified context.** An inverse computed as read-then-restore is a stale-read
hazard by construction — the recurring race family the concurrency rules exist to prevent. Concretely: A sets
`x = 1` remembering `x = 0`; B concurrently sets `x = 2`; A unloads and restores `x = 0`, destroying B's legitimate
effect. The fix is **contribution-keyed** state, which is already the in-tree pattern (`facts/{node}/{field}`, the
per-field AgentFacts CRDT): removal deletes the departing component's contribution rather than restoring a globally
observed previous value. That *is* the promise-theoretic rule expressed as a key layout — an agent writes only its
own promise and withdraws only its own promise, never another's — so scope 1's teardown stays legitimate even when
its effect is visible mesh-wide. Where genuine exclusivity is required, the effect goes through the consensus/lock overlay
**selectively** — the mesh does not become CP to gain reversibility.

**⚠ Scope (D34): no new companion crate is proposed.** A local fiber runtime with an effect ledger is the
**in-process half of item 1's effects companion** (PR 5), whose distributed half — evidence of effect, destination-side
deduplication, compensation at an application-owned resource — is already planned. Building a second effect
vocabulary before the contract ADR defines the first is exactly the sequencing error D30 corrected for RA1.

**⚠ Sequencing (D35): the gate is item 1, not all of v3.** The blocker is the contract ADR (Phase A) plus the effects
companion (Phase C), after which a local fiber runtime is buildable in one vocabulary. Waiting for Phase E adds
delay and no safety. **One piece may ride inside the axis**, and only if it earns a §12 gallery slot rather than
opening a workstream: the **replacement transaction** in the WASM host — mark the running version draining,
instantiate the replacement privately, check its requirements, switch generation through a consensus slot (a
hierarchical slot, §9's tail-capture rule), then reverse and uninstall the old one. Failure *before* the switch
leaves the old version live, which is *detection, not prevention*, done correctly; the artifact being
content-addressed makes reconstructing it free. The decisive test is a two-version replacement whose second version
fails during activation, proving the first survives intact.

**⚠ D40 (2026-09-24) — most of the paragraph above is wrong, and the way it is wrong is the thing §13.4 warned
about.** Raised in review: *trying to run the clock backwards is a mistake; once the mesh dependencies are
non-trivial it becomes increasingly difficult to remove all effects.* That is not a difficulty. It is a
**terminal-condition problem**, and it is structural:

- **"Drain" has no terminal condition here.** Resolution is *by need* — a caller matches a `CapFilter` against
  advertisements whenever it wants one. There is no registry of who resolved what, no reference count, and no way
  to acquire one without adding the coordinator this design exists to avoid. "Wait for in-flight callers" asks a
  question the architecture is built not to be able to answer, and a partitioned caller holding a stale resolution
  can surface *after* the drain would have been declared complete. The set you would wait for is exactly the causal
  cone §13.4 scope 3 calls unbounded and unknowable **by design**.
- **"Reverse and uninstall the old one" is scope-1 language wearing a distributed promise.** At one dependent it
  reads as *undo my local registrations*, which is legitimate. Scale the dependents and the same sentence becomes a
  claim about unmaking effects other agents already assessed — which is scope 3, and refused. §13.4 says in as many
  words that *"carrying the word inverse upward is how a component-lifecycle paradigm smuggles in a system-wide
  rollback"*; this paragraph, written in the same note, did exactly that and nobody noticed for a fortnight.

**The substrate already has the correct answer, and it is not a transaction: supersede, do not reverse.**

- the old advertisement **evaporates** at 3× its refresh interval — needing *nobody alive* to run it, which is
  precisely the property a drain cannot have (scope 2, posture rule 5);
- a caller holding a stale resolution fails and **re-resolves**, which is the normal path rather than an error path;
- dropping the registration tombstones the `cap/` entry, which `withdraw` already does.

**What actually remains** is therefore much smaller than this section described: an **atomic generation switch** —
instantiate privately, check requirements, commit which generation is current through a consensus slot — and then
*nothing*. No drain. No reverse. No promise about in-flight work. The failure mode is already right by
construction: a failure before the switch leaves the old version live. Most of that exists (provisioner,
`withdraw`, evaporation, and a slot to commit a value in), which is why this is now recorded as a **decision, not a
backlog item**: the residue is too small to call a feature, and building the rest would mean shipping a promise the
substrate cannot keep.

**And it sharpens §13.5 rather than replacing it.** The discriminator between a result that transfers and one that
does not is **not** crash-versus-clean-unload. It is whether **the dependent set is knowable**. In a lexically
scoped runtime it is, which is why the paper's proofs work. Here it is not, by design — so any result whose proof
needs to enumerate dependents does not transfer, and that may be most of the temporal metatheory.

**Not adopted:** making the gossip KV the Cordis context; a general-purpose inverse accumulator presented as a
missing primitive; the word *inverse* for any effect another participant has acted on; any claim that the paper's
composability proofs transfer to an eventually consistent mesh without new theory (§13.5 is that theory's first
question).

### 13.5 The research question — answerable before any code *(rev 1.8)*

> **Where does component teardown end and compensation begin, and which of the paper's spatiotemporal
> composability results live entirely below that line?**

This is the part worth doing first, because it needs **no implementation**: state §13.4's three scopes precisely,
then classify each of the paper's results by the widest scope its proof requires. **The discriminator is
observation, not failure** — an effect no other participant has acted on can be torn down; one that has been
assessed by another agent can only be compensated, because a promise given and observed cannot be negated, and
compensation is not the inverse the proofs assume. Crash-versus-clean-unload is a
secondary discriminator, separating scopes 1 and 2. A result whose proof needs only scope 1 transfers unchanged to a
coordinator-free mesh; a result that needs scope 3 does not transfer at all, and saying **precisely which is which**
is the contribution — it also draws the boundary the two-nested-contexts shape needs (paper semantics locally, mesh
semantics distributively).

Mycelium is the natural place to ask it because all three scopes are present and already separated in shipped code:
guard-based teardown, evaporation for absence, and item 1's receipts plus compensation for effects others have acted
on. The output is a paper, not a crate — a stronger contribution than a reimplementation, and it establishes the
theory an implementation would need anyway. Recorded on the research track
(`docs/wiki/domain/publications.md`) beside §13.3's four-arm experiment; the two are independent and neither blocks
the other.

---

## Appendix A — verified anchors (2026-09-05)
| Claim in a plan | Where verified | Holds? |
|---|---|---|
| `set_with_min_acks` acks on `timestamp >= write_ts` from any peer | `src/agent/kv_quorum.rs::observe` | yes — overclaim |
| snapshot: write → fsync file → rename, no directory fsync | `persistence.rs::do_snapshot` | was true; fixed #183 |
| forced per-record fsync exists | `WalMsg::Append { force_sync }` | yes (v2.4.2) |
| HLC reads the system clock at one site | `hlc.rs:130` | yes |
| `membership_governor::decide` is pure | signature takes probabilities + roll | yes |
| SWIM datagrams unauthenticated | `swim.rs` — no sign/verify | yes |
| curator write entitlement is a local boolean | `mycelium-wiki/src/agent.rs::is_curator` | yes |
| store CAS is version-only | `store.rs` `WikiError::Conflict` | yes |
| proposals are evaporating KV | `wiki/{group}/proposal/{id}` | yes |
| `TraceEvent` has no parent link | `mycelium-reason/src/trace.rs` | yes |
| `max_staleness_ms` = 0 with no peers heard | `emergent.rs:370` | yes |
| membership cooldown = 3 × health-check interval, **fixed at start**; not re-derived from live timing intents | `membership_governor.rs:215–216`, `converge` | yes — rev 1.0's "live shortening" was wrong |
| A2A, OIDC verifier, `EgressPolicy` exist | `a2a.rs`, `oidc.rs`, `config.rs` | yes |

## Appendix B — the reviewer's documents (vendored, unmodified)
`docs/plans/external/2026-09-05-1-contracts.md` · `…-6-replay.md` · `…-2-domains.md` · `…-3-knowledge.md` ·
`…-4-stability.md` · `…-5-mandates.md` · **`2026-09-06-ra-resource-accounting.md`** (rev 1.6; its link to the consumer's
companion plan is not vendored and dangles by design). Each carries an attribution header; the body is verbatim.
