# 18 · Contracts & Receipts

Chapters 01–04 showed you how to write to the mesh. This one is about what the answer *means*.

It is grounded in [`mycelium-core/src/receipt.rs`](../../mycelium-core/src/receipt.rs), which is the
vocabulary in code, and the design record
[`docs/design/contracts-receipts.md`](../design/contracts-receipts.md). The runnable demonstration is
[`examples/receipt_ladder.rs`](../../examples/receipt_ladder.rs).

Two questions this chapter answers:

- **"My write returned `true`. What did I just learn?"** That it was queued for gossip. Not that it
  reached disk, not that any peer has it, not that it will survive a restart. Worse, `false` does not
  mean the write did not happen: the local store may have been updated with a full gossip channel and
  anti-entropy still to come. The bool names no rung, which is exactly why the receipt verbs exist.
- **"The call timed out. Did it happen?"** Nobody knows, and the API says so rather than guessing.
  A timeout comes back as `DeliveryUnknown`, never as a failure, because a failure is a claim about
  the world that a timeout does not support.

---

## The honest core: a receipt names its rung and nothing above it

There are four rungs. They are not degrees of confidence on one scale. They are different facts, and
**nothing infers a higher rung from a lower one**.

| Rung | Receipt | Establishes |
|---|---|---|
| 1 | `LocalApplication` | the operation was applied to *this node's* store, or superseded under last-writer-wins |
| 2 | `LocalDurability` | *this exact operation* crossed this node's persistence barrier |
| 3 | `ReplicaSync` | named, distinct peers persisted *this exact operation* |
| 4 | `DestinationCommit` | a destination committed the business change and its deduplication result in one transaction |

Applied is not on-disk. On-disk on one node is not replica sync. Three replicas are not a
destination commit. A caller that needs a higher rung asks for it, and is **refused** when the node
cannot establish it, rather than handed a receipt that quietly claims less than it appears to.

---

## Rung 2 has five states, and two of them are lessons

```rust
pub enum LocalDurability {
    OnDisk,          // written and synced. The one state that establishes durability
    Buffered,        // the log took it; the bytes are in the OS page cache
    Failed(String),  // durability was not established. NOT "the record is absent"
    Unknown(String), // the log has not answered yet. Neither durable nor failed
    NotConfigured,   // no persistence here, so nothing was promised and nothing is claimed
}
```

Read `Buffered` precisely. It means the record **survives a process crash and is lost to a power
failure**, until the next sync or snapshot. It is not a softer way of saying `OnDisk`.

That variant was missing from the contract's first draft, which assumed every write either reached
disk or failed. That is true only under a synchronous sync mode. A receipt reporting `OnDisk` in the
buffered case would have claimed a durability the node never established. The gap was found while
implementing the contract, and the fix was a new state rather than a rounded-off one.

Read `Failed` precisely too. The log writes the record before it syncs, so after a failure the bytes
may or may not be on disk and a later replay may restore them. Nothing is promised. Nothing is
denied either.

And read `Unknown` as exactly what it says. A write waits for its own node's log for at most
[`wal_ack_timeout_ms`](../reference/configuration.md#wal_ack_timeout_ms), five seconds by default; past it
nobody has answered, so the receipt says neither *durable* nor *failed*. A record the log
has taken it keeps: a slow disk that comes back writes it in its place, and a later write to the same key still
lands after it. If the log's queue never had room for the record, it is not in the log, the receipt's detail
says so, and the next snapshot carries the value. Do not
alert on it as a failed write, and do not act on it as a durable one. To find out, write again with
`retry_with_receipt`, which cannot overwrite anything newer.

**So a caller's own timeout must be longer than the node's.** A receipt write answers within the log's bound
plus [`gossip_room_timeout_ms`](../reference/configuration.md#gossip_room_timeout_ms) (two seconds), seven in
all; the kits' clients wait thirty. A client that gives up at five reads a slow disk as a lost request.

---

## Identity comes before any of it

Every operation carries a caller-minted `OperationId`, stable across retries, worker replacement and
gateway hops. Each delivery attempt carries an `AttemptId`.

```rust
use mycelium::{OperationId, AttemptId};

// Supply your own when retries must be recognisable as retries.
let op = OperationId::new("depot-plan-2026-09-19");
let attempt = AttemptId::fresh(&op);

// Or mint one when you have none. Unique, but NOT stable across processes.
let op = OperationId::generate(&node_id);
```

**An operation identity is correlation, never authority.** A client supplies one precisely so its
retries can be recognised. Who the caller *is* comes only from the verified caller context, which is
chapter 09's material. Nothing in the system mints a second identity scheme.

The rule that makes identity load-bearing: **the same operation identity carrying different content
is a `Conflict`**, refused rather than applied. An identity that meant two things would make every
receipt about it ambiguous.

---

## Writing, four ways

```rust
// 1. No receipt. The bool says the update was QUEUED FOR GOSSIP — and `false` is
//    ambiguous: the local store may still have been updated (a full channel, with
//    anti-entropy to follow) or the write may have been rejected outright as oversized.
agent.kv().set("depot/plan", bytes.clone());

// 2. A receipt, reporting whatever rung was actually reached.
let receipt = agent.kv().set_with_receipt(&op, "depot/plan", bytes.clone()).await?;
match receipt.local_durability {
    LocalDurability::OnDisk => { /* it is on disk */ }
    LocalDurability::Buffered => { /* survives a crash, not a power cut */ }
    LocalDurability::NotConfigured => { /* this node promised nothing */ }
    LocalDurability::Failed(ref why) => { /* not established, not absent */ }
    LocalDurability::Unknown(ref why) => { /* no answer yet: it may be, or become, durable */ }
    _ => {}
}

// 3. Demand rung 2. Refused if the node cannot establish it.
match agent.kv().set_requiring_sync(&op, "depot/plan", bytes.clone()).await {
    Ok(receipt) => assert!(receipt.local_durability.is_durable()),
    Err(ReceiptError::DurabilityNotEstablished { persistence_configured, reason }) => {
        // The flag distinguishes "this node was never able to" from "the attempt failed".
    }
    Err(other) => return Err(other),
}

// 4. Ask rung 3: which peers hold it. The timeout is the caller's, and peers that
//    do not answer inside it are reported unknown rather than missing.
let receipt = agent.set_with_replica_sync("depot/plan", bytes, Duration::from_secs(2)).await?;
```

Note the shapes. The receipt verbs are **async** and take the operation identity **first**. The
replica-sync form lives on the agent rather than the key-value handle, and it mints its own operation
identity, so its third argument is a timeout and not a replica count.

The fourth form is the one to think carefully about. `ReplicaSync` carries **`persisted_by` and
`missing` as two separate lists**, because a peer that did not answer is not a peer that refused.
A silent peer is unknown, and that is why the call returns a receipt rather than a count.

### The required-sync write is the one place the substrate prevents

Everywhere else Mycelium detects rather than prevents. `set_requiring_sync` is the exception, and it
is admissible only because the caller asked for it as a contract: when durability is not established,
**nothing was applied and nothing was gossiped**, so no reader, subscriber or peer saw the value as a
result of that call.

Read the limit of that carefully, because the first cut of the design claimed more. It does **not**
promise the operation can never become visible here. The write-ahead log writes a record before it
syncs, so a failed sync may leave bytes on disk that a later replay restores. The value can appear
after a restart even though the call reported failure. The recovery outcome is unknown. A sync the disk
has not answered within the bound is refused the same way, and its record may land the same way.

### Retrying

```rust
// Right: reuses the operation's HLC stamp.
let receipt = agent.kv().retry_with_receipt(&prior, "depot/plan", bytes).await?;
```

**Never retry by calling `set_with_receipt` again.** That ticks a fresh hybrid logical clock stamp,
so the same logical operation ranks differently under last-writer-wins on each attempt. The retry
verb reuses the original stamp, which is what makes a retry the same operation rather than a
competing one.

---

**A retry token that survives *your* restart.** `retry_with_receipt` needs the prior receipt in
memory. When the caller itself may crash between attempts, split the write:
`let prepared = kv.prepare_write(key, value)` mints the operation identity *before* anything is sent —
persist `prepared` wherever your own state lives — then `kv.commit_prepared(prepared)` performs it.
A caller that comes back from its own restart re-commits the same prepared write and gets the same
`operation_id`, so the substrate's *same identity, same content* rule turns the duplicate into an
idempotent retry rather than a second write (`mycelium-core/src/kv_handle.rs`).

## When the answer is unknown

```rust
Err(ReceiptError::DeliveryUnknown { established, awaiting }) => {
    // `established` is the receipt as far as it got before the answer stopped coming.
    // `awaiting` names what the caller was still waiting for.
}
```

**No verb in this vocabulary returns "nothing happened",** because no verb can know that. The error
type has no such variant, deliberately. This is the single most load-bearing convention in the
contract, and it is why a blackholed peer is reported `DeliveryUnknown` within a bound rather than
hanging. A call that waits forever has quietly turned an unknown into a hang, which is the same lie
told more slowly.

The consensus surface carries the same rule as `CommitError::DeliveryUnknown`, alongside `Superseded`
and `TopologyUnsatisfied`.

The one error that *is* a clean negative is `ReceiptError::Rejected`, for a write refused before
anything was applied, such as an oversized key and value. It is a statement about the request, not
about the world.

---

## Run the ladder

```bash
cargo run --example receipt_ladder
```

The same write is made four ways against real nodes, and comes back with four different claims. The
example then shuts a peer down and writes again, so you watch a peer that cannot answer reported as
**unknown** rather than failed, and it reopens a persisted node's data directory to read back what
replayed.

**What the example does not demonstrate,** and says so in its own header: neither failure mode that
`Buffered` declines to survive. Its step 8 is a clean shutdown and a reopen, so a buffered record
surviving it shows the write-ahead log replaying and nothing about durability under failure. A kill
and a power cut are both outside one cooperating process. It does not show a peer crashing mid-write,
nor anything about a network partition.

That paragraph is the chapter's real lesson repeated one level up: **say which rung your evidence
reaches.**

---

## The same vocabulary at the gateway and in the SDKs

The receipt states have one set of stable names, shared by the gateway JSON field
`local_durability` and both software development kits:

```
on_disk · buffered · not_configured · failed · unknown
```

`failed` comes with `local_durability_error`, and `unknown` with `local_durability_detail`: two fields, so a client that
treats an error field as a failure never takes an unknown for one.

These strings are pinned by a test, because renaming one is a wire change for every kit. If you are
building a client, match on these rather than on prose.

---

## What a receipt never proves

- **That a lower rung implies a higher one.** This is the whole point, and it is worth re-reading the
  rung table if only one thing from this chapter survives.
- **That an operation did not happen.** Only that a rung was not *established*.
- **That a peer refused.** Silence is unknown. `ReplicaSync` keeps `missing` separate from
  `persisted_by` for exactly this reason.
- **That the business effect landed.** That is rung 4, `DestinationCommit`, which also carries a
  `DedupOutcome` of `Fresh` or `Replayed` so a destination can tell a first delivery from a retry.

---

## Rung 4 in practice: `mycelium-effects`

Rung 4 — *the destination committed* — is never the substrate's to claim, so it lives in a companion
crate whose whole job is one effect happening **once** at a destination you own.

```rust
use mycelium_effects::{apply_within, Effect, EffectDestination, EffectRefusal, SqliteDestination};
use mycelium::{AttemptId, OperationId};

// The destination: one SQLite file (yours to back up), a dedup table keyed by operation id,
// and the handler that performs the effect inside the same transaction as the dedup insert.
// Once, by hand, when the destination is new: `SqliteDestination::declare_new(path)`. An open never
// makes a database: an empty one in the place of a lost one would do all of its work again.
let dest = Arc::new(SqliteDestination::open(path, "billing-writer", handler)?);

// `agent` is your running GossipAgent; `node_id()` returns `&NodeId`.
let op = OperationId::generate(agent.node_id());
let effect = Effect::new(op.clone(), AttemptId::fresh(&op), payload);
match apply_within(dest.clone(), effect, Duration::from_secs(5)).await {
    Ok(commit)                                    => { /* rung 4: the receipt names the destination */ }
    Err(EffectRefusal::Conflict { .. })            => { /* same op id, different content — a bug upstream */ }
    Err(EffectRefusal::DeliveryUnknown)            => { /* the deadline passed; NOT a failure — retry with the same effect */ }
    Err(EffectRefusal::Failed(e))                  => { /* the destination refused; no dedup row was written */ }
    Err(EffectRefusal::Unauthorised { leg, reason }) => { /* the composition did not hold — a denial, never a retry */ }
    Err(_)                                        => { /* #[non_exhaustive]: an unrecognised refusal is NOT committed */ }
}
```

**The composed path.** A destination can be asked to commit an effect *with* its composition —
who it is attributed to, under which mandate, for which operation, from which domain — and refuse
before the transaction unless the effect is **attributed** (the principal is the mandate's holder)
and **authorised** (`ResourceAuthority::check` accepts the mandate for that operation at this
resource, now). `apply_composed(&ComposedEffect, &ResourceAuthority, now_ms)` is the call; a
refusal is `Unauthorised { leg, reason }` and leaves no row and no dedup entry, so a later authorised
attempt is `Fresh`. The domain leg is carried, not re-verified here — a destination holds no trust
bundle. A provider behind the gateway builds the composition from what the gateway established —
`Composition::from_envelope(&envelope, &presented_mandate, origin_domain)` (feature `envelope`), or,
in a tool handler, `Composition::from_caller(&caller, "tools/call", &format!("tool:{name}@{node}"), None)`
from the `&GatewayCaller` it receives — the value inside `RequestPrincipal::Client(caller)` (`from_carried` takes the same pieces apart), or `Composition::from_call(&call, …)` from the
`McpCall` a `register_mcp_tool_with_call` handler receives, which keeps the carried mandate on a
member's own mandated direct call as well as on the gateway path — and records a refusal with `AeEvidence::for_destination_refusal`, so the journal shows which point
said no. `cargo run --example composed_commit --features tls,compliance` is the whole thing end to end:
permitted at the gateway, refused at the resource once it installs a newer epoch, both decisions in the
journal. Design: [`composed-effect.md`](../design/composed-effect.md) §9.

**Counting what the destination refused.** A refusal is an `Err` to the caller and, until v2.22.0,
nothing else. `Counting<D>` wraps any destination and counts every outcome — commits, and refusals by
kind and by composition leg — delegating `apply_composed` to the inner destination so a composed
refusal counts once:

```rust
use mycelium_effects::Counting;

let dest = Counting::new(SqliteDestination::open(path, "billing-writer", handler)?);
// … apply as before; then, or from another task holding `dest.shared()`:
let c = dest.counts();   // RefusalSnapshot { commits, conflict, failed, delivery_unknown,
                         //                   unauthorised_attribution, unauthorised_authority }
if c.unauthorised_attribution > 0 { /* someone presented effects under another's mandate */ }
```

With the crate's `metrics` feature the same wrapper increments `mycelium_effects_refusals_total{kind,
leg}`. `cargo run -p mycelium-effects --example counting_destination` walks it. The counter is a
*value* the destination's owner reads; the durable trace of a refusal is still the provider's
evidence record (above).

`EffectDestination` is the one trait to implement for your own destination (`apply(&Effect) ->
Result<DestinationCommit, EffectRefusal>`). With the `tuple-space` feature, `TupleConsumer::new(space,
destination, namespace)` consumes work items in the order *effect first, ack second* — an ack before
the effect is the double-delivery the crate exists to prevent. `cargo run -p mycelium-effects
--example destination_commit` shows the ladder end to end. Operator's side: [companions.md
§ mycelium-effects](../operations/companions.md). Design: [`exactly-once-effect.md`](../design/exactly-once-effect.md).

## Beyond the fleet: the side-effect contract

Rung 4 assumes a destination that commits its dedup row *with* the effect. A payment provider, a cloud API or a
ticket system does not — a lost answer there cannot be resolved by a retry that reads the row, because there is
no row to read. The `Reconciler` (adopter-surface X5, `mycelium::effects` — `mycelium-effects` re-exports it; [feature page](../features/side-effects.md))
is the contract for that case, and its first rule is that the destination's **class is declared before the
effect is sent** and recorded on the prepared record, so what may be done about a lost answer was decided before
there was one:

| Class | On `DeliveryUnknown` | On a wrong outcome |
|---|---|---|
| idempotent under the key | probe, then at most one retry | a compensation, if one is also declared |
| compensatable | probe; never retry | the named compensating effect — a new record whose parent is the compensated one's hash |
| irreversible, unobservable | the uncertainty is kept | preserve the evidence; escalate |

The three [effect classes](00-concepts.md#effect-class) and the [reconciliation probe](00-concepts.md#reconciliation-probe)
are the contract's vocabulary. The reconciler keeps a ledger (a node-local journal of its own since adopter-surface X9 —
the record is on disk before the destination is reached; a torn tail is truncated at open, and a complete frame that
does not decode refuses the open rather than being skipped) and refuses by
name, counted (`RefusalSnapshot::external`), every move the class forbids: a retry
without a probe, a second retry, a retry against a destination that did not declare itself idempotent, a probe
or a retry on an irreversible effect, a compensation without the evaluator's permit (`CompensationPermit`, under
the `envelope` feature — a compensation is an action, decided like any other). A **probe budget** — a count and
an age — bounds how long *unknown* may go on; past it the record is **unresolved and escalated**
(`Execution::Unresolved` in the evidence journal) and nothing further is attempted without a new authorisation.
A probe is egress: the destination's host passes the same allow-list as the effect, and a denied host is refused
by the gate, not by the destination. And both the apply and the probe go through the replay kernel's `Input`
seam, so a recording of a run that reached the destination replays **without reaching it again** — the
destination's own counter shows zero (`mycelium-effects/tests/external_replay.rs`).

The shortest end-to-end use is a test: `a_probe_answering_not_done_permits_one_retry_and_the_destination_sees_one_effect`
in [`mycelium-effects/tests/external.rs`](../../mycelium-effects/tests/external.rs) opens a `Reconciler` over a ledger
path, a destination and an egress policy, applies an idempotent effect whose answer is lost, probes, and retries once.

Two reference destinations: the SQLite one (local; its probe is the dedup row) and `HttpDestination`, an HTTP
shape whose test harness loses responses on demand — not a real provider, which
[what-is-proven.md](../operations/what-is-proven.md) says plainly.

**When the lost answer has dependents.** [Selective recovery](../features/selective-recovery.md) (adopter-surface
X9) is the contract applied across a fleet: the node that lost the answer finds its record unknown in its own ledger
and probes before any retry; the [closure](00-concepts.md#closure) of that record — every record that names it as its
parent, or names one that does — is read from the journals the reader can reach, and each member is recovered by its
declared class as a new record that names what it recovers, while independent work is untouched. It is the `recovery`
class of [`mycelium test --faults`](../features/test-faults.md), run against your own declaration; chapter 19 § reading
a run across journals renders the closure it recovered.

## Where to go next

| You want | Read |
|---|---|
| the design rationale and the regression floor that pins today's behaviour | [`docs/design/contracts-receipts.md`](../design/contracts-receipts.md) |
| the vocabulary in code, with every variant's doc comment | [`mycelium-core/src/receipt.rs`](../../mycelium-core/src/receipt.rs) |
| what the error types mean across the whole library | [error-handling.md](error-handling.md) |
| who the caller is, as distinct from which operation this is | [09-security.md](09-security.md) |
| replaying a recorded run to see the same receipts again | [19 · Replay & simulation](19-replay-and-simulation.md) |
