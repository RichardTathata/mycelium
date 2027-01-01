# 21 · Mandates

Chapter 20 asked whether an action is allowed. This one asks a question that sounds the same and is
not: **is the person asking still the one who was appointed?**

It is grounded in [`src/mandate.rs`](../../src/mandate.rs) and, for the enforcement half,
[`mycelium-wiki/src/mandate_fence.rs`](../../mycelium-wiki/src/mandate_fence.rs). The design record
is [`docs/design/scoped-mandates.md`](../design/scoped-mandates.md). The runnable demonstration is
[`mycelium-wiki/examples/curator_handover.rs`](../../mycelium-wiki/examples/curator_handover.rs).

Two questions this chapter answers:

- **"Someone's role ended. How do I stop their in-flight work?"** You install a later epoch at the
  resource. Everything authorised only under the old one becomes terminal there, and no amount of
  retrying, reconnecting or restarting changes that.
- **"Isn't that just a compare-and-swap?"** No, and the difference is the chapter. Compare-and-swap
  asks *did anything change under me*. A mandate asks *am I still allowed*. Answer the second with
  the first and a revoked holder gets handed straight back to the retry loop.

---

## The honest core: the decisive invariant

> Once the protected resource acknowledges installation of epoch E2, no operation authorised only
> under E1 can commit there — even if its holder refreshes the content revision, retries, reconnects
> or restarts.

Note where the enforcement lives: **at the resource**, inside its own atomic boundary. Not in a
daemon that watches, and not in the caller's own good manners. The design record is explicit that
this is the axis's one architectural disagreement with the obvious alternative, and this is why.

---

## Three words people collapse into one

| Word | What it does |
|---|---|
| **mandate** | one appointment: who may do what, under whose authority, for how long |
| **term** | *which* appointment this is (`TermId`) |
| **epoch** | what **orders** authority (`u64`, monotonic per scope) |

Collapsing term and epoch would make *"same holder, reappointed after a gap"* indistinguishable from
*"never lapsed"*. Those are different facts about a person's authority, and a system that cannot tell
them apart cannot answer questions about the gap.

```rust
pub struct Mandate {
    holder: PrincipalId,
    established_by: PrincipalId,  // a mandate with no establishing authority is an assertion
    purpose: String,              // why it exists, in the operator's words
    scope: String,
    operations: Vec<String>,      // ENUMERATED. Absence is denial
    epoch: u64,
    term: TermId,
    valid_from_ms: u64,
    valid_until_ms: u64,
}
```

**There is no wildcard in `operations`, deliberately.** A wildcard is how an operation nobody
reviewed becomes permitted.

---

## Four refusals, and why one of them is not a conflict

```rust
pub enum MandateRefusal {
    Superseded { installed, presented },
    NotEnumerated { operation },
    OutOfWindow { now_ms, valid_until_ms },
    WrongScope { resource, mandate },
}
```

`Superseded` is **terminal for that attempt**. The others are refusals about *this* request;
superseded is a statement about the holder.

This is the sharpest example in the codebase of chapter 00's rule that refusals are typed by what the
caller should do next. A `Conflict` is a retry loop's *input*: read fresh state, re-apply, resubmit.
Classify a stale mandate as a conflict and **the retry loop launders the revocation** — a replaced
curator re-reads, re-applies and resubmits, forever, and the advice the system gave them was to do
exactly that.

The wiki surface makes the same distinction concrete. A refused fenced write returns
`WikiError::Io(MandateRevoked { refname, expected, found })` rather than `WikiError::Conflict`:

- a conflict says *"another writer got there first — re-read and re-apply"*,
- a revoked mandate says *"you are no longer the curator — re-applying will refuse forever."*

That was a real defect, found by running the demonstration rather than by reading the code, and it
shipped as an upgrade note in v2.9.0.

---

## The fence is one transaction, not two operations

The resource-side check and the write happen together:

```text
start
verify <mandate-ref> <expected>
update <content-ref> <new> <old>
prepare
commit
```

Checking the mandate and *then* writing would leave a window in which a concurrent appointment lands
between the two. So the verify is inside the transaction, which means the mandate is checked
**through commit**.

The same reasoning extends to the push: `--atomic` **and** `--force-with-lease` on the mandate
reference go on **every** push, including content-only ones, because otherwise there is a window
between reading the mandate and pushing the content.

**It fails closed.** A remote that does not honour atomic updates is not a supported strict-profile
remote, and the write is refused rather than downgraded.

---

## Three ways an appointment ends, and where each is seen

| It ends because | Where that is seen |
|---|---|
| its window is over | in the mandate: `valid_until_ms`. Nobody does anything, so nothing is written |
| its authority revoked it | in the authority's signed checkpoint, which names the term; of a grant, in the evidence journal of the node that issued it too |
| a later epoch replaced it | at the resource, which refuses the old epoch's write (`MandateRefusal::Superseded`) |

**A term that ran out is not a term that was taken away.** A refusal says which it was, to the caller and in its
[evidence record](../features/evidence-journal.md).

---

## Handover: history inherited as history

A successor needs what their predecessor knew. What they must not silently acquire is what their
predecessor *concluded*.

```rust
pub enum Inherited {
    Observed { at_ms, text },
    ConcludedBy { author, term, at_ms, text },   // always attributed, never bare
}
```

**There is no constructor that yields a bare conclusion.** A successor cannot end up holding a
predecessor's judgement as their own, because the type does not let them. `render()` prints the
attribution where attribution is owed, and `is_conclusion()` lets a reviewer filter.

### Eligibility: unknown history is never eligible (2.24.0)

`handover::eligible` checks the incumbency rules against whatever history it is handed, and says so:
an incomplete history passes. For a deployment whose limits must mean something there is a strict
form beside it, `mandate::eligibility::eligible_strict`, which answers **per configured rule** —
`Eligible`, `Ineligible`, or `Unknown` naming what is missing — and never `Eligible` on history that
does not suffice.

**The source establishes coverage; the evaluator decides sufficiency.** A `TermHistory` is built from
*chained* terms (each names the term it followed), the source's `Origin` (the role's first term, or a
trusted baseline at a checkpoint) and the head the source says is current. `from_chain` verifies the
chain: a break narrows what is vouched for to the suffix after it; a last term that is not the head
reaches nothing up to now. There is no `complete: true` for a caller to pass — that would only move
the assumption. Each rule then needs its own kind of coverage:

| Rule | Decided when |
|---|---|
| consecutive terms | the history reaches the source's current head, **and** the run is broken inside the verified suffix or the suffix starts at the role's first term — and when it reaches the head, a visible run already at the limit is `Ineligible` however much *earlier* history is missing. Behind a stale head it is `Unknown`, at the limit or not: a later term by someone else breaks the run |
| cumulative tenure | the history reaches the head **and** the suffix starts at the first term or a trusted baseline — or the visible total already meets the limit (then `Ineligible` regardless) |
| cooling-off | a term of the candidate visibly inside the window — then `Ineligible` however much is missing (2.26.0; it read `Unknown` behind a stale head). Behind a stale head its `eligible_at_ms` is a lower bound: a later term of the candidate's may push it later — or the history reaches the head **and** a term of the candidate is in the suffix, or the suffix starts at the role's first term or reaches back across the whole cooling window |

**Who the source is.** Whoever builds the `ChainedTerm`s and chooses the `Origin`. The substrate now has one
that establishes coverage itself (2.26.0): `mandate::history_source::history_from_appointment_stream` (`tls`)
reads an **appointment stream** in the knowledge layer — one `(issuer, stream)` the appointing authority publishes, pinned by the caller. It walks **back from this node's reader's checkpoint** for that stream (`HeadCheckpoints::checkpoint`, or the durable reader's) along each head's `prev` digest, authenticating every head against the pinned issuer's keys; heads a presenter offers that are not on that chain — another member's stream, a newer head, a duplicate, any order — change nothing, and the read moves no checkpoint. A linked head whose record cannot be fetched is a gap (only the terms after it count); the walk reaching `prev: None` is genesis, and reaching the head a `StreamOrigin::Baseline` names by digest binds that baseline — anything else leaves the origin unknown. "Through the head" means through **this reader's** checkpoint: a reader not yet offered the authority's newest head decides as of the one it holds. The checkpoint head must verify under a key this node holds as current; each older head reached through `prev` need only be attributable to the issuer (a key since revoked still says who signed — the current-key head's signature already fixes it by hash), so a publisher must chain each head from its *own* previous head. A reader whose checkpoint is under a revoked key vouches for nothing until it holds a current-key checkpoint, and a stream the reader has seen fork since it was opened vouches for nothing (forks are held in memory, so a restart forgets them). Build the stream with `AppointmentStream::from_reader` (or `from_parts`, with its `replaced`, for the durable reader) — the struct is `#[non_exhaustive]`; `records` must answer `None` for a record that is not an appointment. `from_chain` remains for
a source of your own.

**A stream that began again vouches for nothing at first.** An authority can call its own key stolen and offer a new first head, and a reader has to take
it, since after a real theft that is how a stream goes on ([guide 23](23-knowledge.md#after-a-key-is-stolen)). The reader keeps the
checkpoint it held before, over restarts. Until the walk back passes that one, or reaches your `StreamOrigin::Baseline`, every rule reads `Unknown`, so terms
served before do not drop out of one. After a real theft, give the readers a baseline.

`cargo run --example strict_eligibility --features tls` calls the source end to end (CI runs it): a food co-op's
members' assembly publishes signed appointment records and heads for its rotating coordinator role (two terms in a
row, three in all, at most); a member's node verifies them, its reader advances, and `history_from_appointment_stream` builds the
history each verdict is asserted on — a rested candidate **eligible**, one at the limit **not eligible**, `Unknown` for
a node missing one appointment record (where the lenient check says yes; cumulative tenure is `Unknown` there even for
a candidate whose consecutive-terms rule stays decided) and for a node whose reader holds no
checkpoint, and the history surviving the revocation of the assembly's old key for a reader on a current-key head
(not for one still on a revoked-key head) — the revocation in a hand-built key view, not one learned through
the identity path. Cooling-off is not in it (a rest after every term would contradict the co-op's two-in-a-row); the
eligibility module's tests show it. The source's test module in
[`src/mandate/history_source.rs`](../../src/mandate/history_source.rs) covers the rest case by case —
`a_baseline_binds_only_at_the_head_it_was_taken_at` is the `StreamOrigin::Baseline` path the example does not take.

**What the journal covers.** A `HandoverJournal` says which stretch of the role it speaks for —
`HandoverJournal::for_scope(scope)`, then `start()` (the first term it recorded) and `endpoint()` (the latest) —
so a successor can see that a journal starting at term 20 says nothing about terms 1–19.

`eligibility::ready(successor, journal, &strict)` is the readiness gate: the handover journal read
**and** every configured rule decided in favour. Two conditions — reading says nothing about
eligibility, and eligibility says nothing about having read. `cargo run --example strict_eligibility --features tls`
ends there: the incoming coordinator is not ready until she has read the journal, and an `Unknown` verdict
never makes anyone ready.

---

## Run the demonstration

```bash
cargo run -p mycelium-wiki --example curator_handover --features git-store
```

A curator is replaced mid-edit. Watch the fence refuse the old holder's write **by name** rather than
as a retryable conflict, and watch the successor inherit observations directly and conclusions with
their author attached.

Two things the demonstration taught that the tests had not. The store is manifest-last, so a section
with no manifest entry is invisible to a read — bootstrapping needs a page write. And section writes
are compare-and-swap, so the current version must be read first, or a compare-and-swap conflict
masquerades as the fence refusal you were trying to observe.

---

## Presenting and enforcing a mandate at the gateway and the provider (2.15.0)

Everything above is the *contract* and the one fence the wiki store keeps. Since 2.15.0 the
substrate also lets a caller **present** a mandate and lets the gateway — and the provider where
the work runs — **enforce** it. This section is the Dev-facing map of that API; the operator's
version, with the same snippet, is [confined-fleet.md §3](../operations/confined-fleet.md).

**The three pieces, on the node that decides.**

```rust
use mycelium::mandate::authority::{ClockModel, ExecutionGate, FreshnessPolicy, ResourceTier};
use mycelium::mandate::grant::{EntitlementTable, GrantVerifier};
use mycelium::mandate::{PrincipalId, ResourceAuthority};
use mycelium::ExecutionAuthority;

// 1. Who may appoint for a scope — the entitlement table the grant verifier consults.
let mut entitled = EntitlementTable::new();
entitled.entitle("depot", PrincipalId::new("operator:acme").unwrap());
// 2. The gate: the resource's epoch, its tier, your clock-skew bound, and the freshness policy
//    (F, I, D) — `strict` refuses a policy that cannot hold (F ≤ 4 s, or I + D > F − 4 s).
let gate = ExecutionGate::strict(
    ResourceAuthority::new("depot", 1),
    ResourceTier::Serialised,
    ClockModel { skew_ms: 500 },
    FreshnessPolicy { freshness_ms: 120_000, interval_ms: 30_000, delivery_ms: 10_000 },
)?;
// 3. Attach. `external` is the `TrustedExternalIssuers` holding the appointing authority's key.
agent.with_execution_authority(Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(entitled), external)));
// Keep it fresh: the authority's signed revocation checkpoint, at least every I, even when empty.
agent.offer_revocation_checkpoint(&checkpoint);
```

**The appointing authority signs for one fleet.** A grant or a checkpoint counts in the fleet whose id it was signed with, and
nowhere else, so the authority needs that id: 64 hex digits, from `mycelium tls show` over the fleet's CA certificate, or
`GossipAgent::fleet_id()` in a node. A node without `[tls]` is in no fleet and establishes no mandate.

```rust
use mycelium::mandate::authority::SignedRevocationCheckpoint;
use mycelium::mandate::grant::SignedMandateGrant;
use mycelium::sig::SecretKey;

let key = SecretKey::ed25519(&authority_key);                      // an ed25519_dalek::SigningKey
let grant = SignedMandateGrant::sign(mandate, &key, fleet)?;       // `fleet`: `"<64 hex digits>".parse::<mycelium::sig::FleetId>()?`
let checkpoint = SignedRevocationCheckpoint::sign(checkpoint, &key, fleet)?;
```

`with_execution_authority` needs `--features gateway,tls` (`compliance` implies both). It also marks
the revocation view as *started now*, so a checkpoint replayed from before the start cannot refresh
it (C8), and `with_durable_epochs` keeps installed epochs across a restart so a **restart does not
restore revoked authority**.

**Presenting one.** A caller puts a `SignedMandateGrant` plus a possession proof in
`params._meta.mandate` (`/mcp`) or the A2A message metadata. The proof is for this call and **for one fleet**. In Rust
`GossipAgent::prove_possession(&mandate, &possession_request(operation, resource, &arguments_digest(&arguments)))` makes a node's
and `PresentedMandate::new(grant, &proof)` what it sends. The SDKs build it: a `ClientSigner` signs the proof
(`prove_possession` / `provePossession`, over `mandate_request_bytes(...)`), passed as `mandate=` to
`A2aClient.send`, and `McpClient.call_tool(…, grant=…)` / `callTool(…, { grant })` proves and presents a grant the
client holds. The gateway verifies the grant, checks
freshness, and binds `MandateState::Established` into the envelope; a rule written
`Rule::requiring_mandate("depot")` then permits. `ReferenceEvaluator::allowances_without_mandate(..)`
lists any allowance that would let a protected operation through *without* one — it must be empty.

**Enforcing where the work runs.** Attach the same evaluator and authority on every provider node and
call `agent.with_provider_enforcement()`: the gateway's own preflight then runs again at enforcement
point `provider`, so a member that reaches the provider without the gateway is refused as the gateway
would refuse it. The presented mandate **travels** with the call (carried, not verified) for exactly
this. Provider enforcement **fails closed without an evaluator**: attaching none enforces nothing.

**Work already running.** When a mandate expires, is revoked or is superseded, admitted work is
cancelled by a sweeper within its class's bound; a cooperative skill races
`req.authority_lapsed()` against its own work in a `select!` (`src/agent/rpc.rs`) and stops on its own; its caller is
answered `cancelled`, whatever the skill replies then. `cargo run --example authority_drain --features
compliance` measures the stop against the bound; it runs in CI.

**Doors.** The raw routes (`rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`, `shard/emit`,
`overlay/emit_reliable`) refuse `mcp.invoke`, `skill.invoke`, `llm.invoke` and anything in
`protected_rpc_kinds` with `403 protected_kind`; serving an RPC kind needs `mesh:serve`
([deprecations §11](deprecations.md)). The bypass matrix — every door running nothing after a
revocation, by the handlers' own counters — is `test_c7_the_bypass_matrix_no_door_runs_revoked_work`.

**Not claimed:** the check-then-act window is narrowed and stated per site, not eliminated (the wiki
store counts `late_writes()`); `clock_sync` in the confinement report is always *unverified*.

## Authority at execution in the wiki store

The fence above stops a **superseded** curator. It cannot see a curator whose mandate has
**expired**, one **revoked** by a checkpoint, or one that has **heard nothing** from its authority
for longer than the freshness bound. `ExecutionGateAuthority` covers those three
([`mycelium-wiki/src/execution.rs`](../../mycelium-wiki/src/execution.rs)). It is Mycelium's
`ExecutionGate` wrapped as the store's `WriteAuthority` trait, whose one method is
`authorize_write(&self) -> Result<(), String>`.

- **Feature:** `execution-authority` on `mycelium-wiki` (it pulls in `control-plane`, `git-store` and
  `mycelium/tls`).
- **Constructor:** `ExecutionGateAuthority::new(gate: ExecutionGate, mandate: Mandate, external:
  TrustedExternalIssuers, now_ms: impl Fn() -> u64 + Send + Sync + 'static)`. One per curator term;
  a re-appointment is a new term and a new authority. The mandate must enumerate `WIKI_WRITE`
  (`"wiki.write"`).
- **The clock must be a wall clock.** The constructor's own words: a value that advances only on
  events, such as `Hlc::current`, "stands still on a quiet node, and then a mandate never expires
  and a checkpoint never goes stale: that fails open." Pass the host's wall clock, as
  `Hlc::decision_now_ms` reads it.
- **Attach:** `GitStoreConfig`'s `authority` field for `GitStore`, or
  `FsStore::open(root, group)?.with_authority(..)` for the filesystem store. `GitStore` asks before
  every commit attempt and every push attempt; `FsStore` asks before each mutation. `None` (the
  default) behaves exactly as before.
- **Feed:** `offer_checkpoint(&signed, fleet, &members)` with each `SignedRevocationCheckpoint` the
  authority issues; `install_epoch(epoch)` (or `install_epoch_durably`, with `with_durable_epochs`
  attached) when a later epoch is installed.
- **Fails closed.** Until a checkpoint is accepted, and again once it goes stale, every write is
  refused as `RevocationUnknown`. Silence is a denial. The authority also starts its revocation view
  at construction, so a checkpoint replayed from before a restart is refused.

A refusal returns `WikiError::authority_refused(..)`, read back with `as_authority_refused()`. It is
**not** a `Conflict` (a retry will not help), **not** a gate refusal (the content is not at fault,
so the curator keeps its proposals queued), and **not** `MandateRevoked` (the appointment ref never
moved).

```rust
use std::sync::Arc;
use mycelium::mandate::authority::{ClockModel, ExecutionGate, FreshnessPolicy, ResourceTier};
use mycelium::mandate::ResourceAuthority;
use mycelium_wiki::{ExecutionGateAuthority, FsStore, GitStore, GitStoreConfig};

// The resource: the co-op's wiki scope at epoch 1.
let gate = ExecutionGate::strict(
    ResourceAuthority::new("riverside-coop", 1),
    ResourceTier::Transactional,
    ClockModel { skew_ms: 100 },
    FreshnessPolicy { freshness_ms: 60_000, interval_ms: 20_000, delivery_ms: 5_000 },
)?;
// `mandate`: this curator term's `Mandate`, enumerating `WIKI_WRITE`.
// `external`: a `TrustedExternalIssuers` holding the appointing authority's key.
let authority = Arc::new(ExecutionGateAuthority::new(
    gate, mandate, external,
    mycelium::sim_seam::wall_now_ms, // a wall clock, never an event clock
));

// Attach it to the git store …
let mut store_cfg = GitStoreConfig::default();
store_cfg.dir = "coop-wiki".into();
store_cfg.authority = Some(Arc::clone(&authority) as _);
let store = GitStore::open(store_cfg)?;
// … or to the filesystem store.
let fs = FsStore::open("coop-wiki-fs", "riverside-coop")?.with_authority(Arc::clone(&authority) as _);

// Nothing is written until a fresh checkpoint is accepted. `members` is your live
// member-key view (any `MemberKeySource`), and `fleet` your node's own (`agent.fleet_id()`).
let offer = authority.offer_checkpoint(&signed_checkpoint, fleet, &members);
```

The runnable reference is
[`mycelium-wiki/tests/git_store_authority.rs`](../../mycelium-wiki/tests/git_store_authority.rs)
(`cargo test -p mycelium-wiki --features execution-authority --test git_store_authority`): no
checkpoint, an expired mandate, a revocation, silence past the bound, a superseded epoch, a
restart, and the `FsStore` path each write nothing, beside a plant where the same write lands.

**Not claimed:** the check runs before the write, not inside it. A pause between the check and the
commit is not caught locally; `GitStore::late_writes()` counts it, and prevention for published
writes belongs to the remote's pre-receive hook.

## A grant is a mandate for one call

The veto mode of the agent's policy (`require_approval_for`) asks a supervisor and proceeds on silence: an absent
supervisor approves. A **grant** is the other mode, default-deny (adopter-surface X3, [the feature
page](../features/grants.md)). For a tool in `AgentPolicy::require_grant_for`, the agent asks through
`transition_invoking(tool, arguments)`: a request record goes under `grant/{agent}/{request}` — the tool, the
arguments' digest and a rendering a human reads, the policy revision, the expiry — and the agent waits
`grant_window` (30 s by default, on the wall clock) for `…/issued`. Silence refuses `GrantNotPresented`; a supervisor's
refusal `GrantRefused`.

What is issued is a mandate, so it inherits every door this chapter describes: its holder is the agent's node (`node:<id>`, the agent's principal),
its scope is its own — `grant:{request}`, so grants never conflict with each other or with a resource authority's
appointments — and its binding rides **inside its signed operations** as `bound:args:{digest}` and
`bound:policy:{revision}` beside the one operation it permits. The issuing node signs it; the supervisor is the actor
of the decision to issue (`grant.issue`, decided by the same evaluator as every other action, so `grant:issue` is a
scope and not an approval). The agent verifies it with its own execution authority and a possession proof signed by
its identity before `Invoking` commits, then presents it on the call (`_meta.mandate`), where the gateway's preflight
verifies it again and refuses other arguments (`BoundToOtherArguments`) or a decision under another policy revision
(`BoundToOtherPolicy`), and a provider under enforcement verifies it a third time. Revocation is a mandate's: a
checkpoint from the issuer naming the term. The decision record carries the grant's hash (`mandate_digest`).

```text
GET  /gateway/grants/pending                      grant:read   — the open requests, oldest first
POST /gateway/grants/{agent}/{request}            grant:issue or grant:relay — {"decision": "issue"|"refuse", "ttl_secs", "reason", "signed" (naming "shown")}
POST /gateway/grants/{agent}/{request}/revoke     grant:issue or grant:relay — {"reason", "signed"}, at the node that issued
GET  /gateway/grants/issued/{request}             grant:read   — what became of a request here: live · barred · ended · revoked · issued_elsewhere · …, with the signed grant
GET  /gateway/grants/stream                       grant:read   — SSE: grant_request once each, grant_answered on issue · refuse · revoke, grant_expired on a lapse
```

The node a decision is addressed to answers from **its own journal of the answers it gave** (identity-and-lifecycle
I7-S), not only from the KV: an issue or refusal of a request it answered is `409 already_answered` whatever the KV
holds; a signed **issue** at a node that cannot vouch for an earlier process's answers (no `[persistence]`, a journal
created at this start, or one it could not read) is `409 decision_predates_start` until `max_clock_drift_ms` after its
start — unless the request is one that node created after its start and the decision's signed `shown` names exactly
what it created (the fence's [upgrade note](deprecations.md#249-the-start-fence-is-lifted-for-a-grant-request-this-process-created-its-id-ends-with-the-starts-tag-2450-1068));
an answer the WAL or the journal will not take is `503 not_durable`. A revocation is never fenced, and one
that a member removed or wrote over is written again ([grants](../features/grants.md)).

`shown` is what the decider read of the request — its record's `tool`, `resource`, `arguments_digest` and
`expires_at_ms` as `request_expires_at_ms`, inside `signed`. The
node refuses a decision whose block its record contradicts (`409 decision_names_another_request`) and, by default, one
naming none (`403 decision_names_nothing`; `gateway_accept_unnamed_decisions` admits it for one release). The SDKs'
`grant_decide(record, …)` / `grantDecide(record, …)` sign it from the pending row, given a `signer`.

`signed` is a supervisor's own signature over its answer (identity-and-lifecycle I3): the node records the signer as
the actor, and a client carrying it needs only `grant:relay`. An unsigned body is refused `403 decision_unsigned`,
whichever scope carries it, so every supervisor holds a client or consent certificate ([upgrade note](deprecations.md#259-a-grant-decision-without-its-deciders-signature-is-refused-whichever-scope-the-bearer-holds-2460-1068)). See
[grants](../features/grants.md) for what is checked and what is kept.

The raw KV routes refuse the `grant/` namespace: an answer is written through the door that decides it.

Three things the second PR of the row added (2026-10-25). **One call at each door:** the gateway's preflight and
the provider's each admit a grant once — the authority's claim is atomic, the use is in the door's own journal and its signed marker `…/used/{door}` on the WAL, fsynced before the work runs, or the call is refused by name and the claim released (`deprecations.md` §77); a member's tombstone or overwrite of the marker reads *used*, and a use given back is honoured only by the door that gave it (`deprecations.md` §106) —
and a second presentation is denied `GrantUsed`. **Revocation:** the issuing node publishes the next checkpoint for the
grant's scope naming the term; its sweep judges work running under a grant by that standing and the grant's window
and stops it within the drain bound; the checkpoint travels in the KV beside the grant, and every node's authority is
fed it before it assesses. **Across nodes:** a supervisor at any gateway issues for an agent on a member node the
gateway holds the key of; the agent's node's entitlement table decides whether a member may issue
(`EntitlementTable::entitle_grants_from_fleet`). A restarted agent re-waits on its pending request, on the WAL. The
third PR (2026-10-25) added the stream, the A2A `input-required` status for a streamed task whose agent is waiting (the
request's id and nothing else), and the rendering under the data-class policy: `AgentPolicy::grant_arguments_class`
names the arguments' class and `grant_renderable_classes` the classes a request may render — a class not listed is
withheld, with the class and the size, while the grant still binds the digest.

## What this does not establish

- **Not a second fence.** One resource-side fence exists, in the wiki's git store. Another resource
  wanting this guarantee implements it in its own atomic boundary; nothing here does it for you.
- **Not protection for a resource with no fence.** A store with no mandate fence configured behaves
  exactly as before, byte for byte. The invariant is about resources that installed an epoch.
- **Not authorisation.** A mandate says the holder is still appointed. Whether *this* action is
  permitted is chapter 20's question, and the two compose rather than substitute.

---

## Where to go next

| You want | Read |
|---|---|
| the decision record, including the architectural disagreement | [`design/scoped-mandates.md`](../design/scoped-mandates.md) |
| the contract in code | [`src/mandate.rs`](../../src/mandate.rs) |
| whether *this action* is permitted, once the holder is established | [20 · Authorising actions](20-authorising-actions.md) |
| why a refusal's type is the message | [00 · Concepts](00-concepts.md) |
