# Contracts and receipts — what an acknowledgement proves (ADR, v3 contracts axis item 1)

**Status:** adopted 2026-09-13 · item 1 PR 1 of `docs/plans/v3-contracts-axis.md` (§3; decisions D8, D9,
D10, D11, D24; the §9 cross-cutting rules). This record states the *contract*; the code that returns
typed receipts lands in PR 2 (identities, receipts, failure vocabulary), PR 3 (required local sync),
PR 4a (exact-identity ack), PR 4b (persisted-by-peer). Nothing here changes a public type. What this
PR adds in code is the **regression floor** (§8) and the **golden on-disk fixtures** (§9).

> The philosophy's own statement of this axis: `docs/philosophy.md` — *Property 9, the contract: an
> ack names what it proves* and litmus tests 4–5. This record is the WHY cell; the HOW is the guide's
> contracts-and-receipts chapter, written with PR 3's release gate.

## 1. Context — what an acknowledgement means today, site by site

Every verb below returns something that reads as success. None of them says the same thing, and none
of them says what a caller reading `true` or `Ok` usually assumes. This inventory is the contract's
baseline; each row is pinned by a test in §8 so that PRs 2–4 change a meaning only by changing a test.

| Site | Returns | What it actually proves | What it does **not** prove |
|---|---|---|---|
| `KvHandle::set` / `delete` (`mycelium-core/src/kv_handle.rs`) | `bool` | the update was **applied locally** and **queued** for gossip (`false`: queue full or shard dead — still applied locally, anti-entropy repairs; or the write was rejected as oversized — nothing applied) | that it reached disk, a peer, or anyone's handler |
| `KvHandle::set_async` / `delete_async` | `bool` | as above, after awaiting queue capacity | as above |
| `set_with_min_acks` (`KvQuorumExt`; **removed at 3.0.0**) | `Result<usize, QuorumError>` | **since PR 4a:** that a distinct *origin* gossiped an update under this key carrying **exactly this payload**, at or after this write's HLC. In a cluster where no one else writes the key, that is nothing at all — see §1a | that any peer received **our** write, or persisted anything. Before PR 4a a **newer overwrite** also counted (D9's overclaim) — a payload the peer never received from us |
| `ConsensusResult::Committed { slot, value, ballot }` (`src/consensus.rs`) — *until 3.0.0 also `persisted: bool`, one `true` for "on disk" and for "never promised" (D24)* | the outcome | quorum committed and applied locally | anything about this node's disk: that is the receipt's |
| `cluster_propose_receipt` · `group_propose_receipt` · `cross_group_propose_receipt` (3.0.0) · `exclusive_propose_receipt` | `CommitReceipt { local_durability, .. }` | quorum committed and applied locally; `OnDisk` = every record of the commit was written and synced; `Failed` = committed cluster-wide, **local durability not established** (the record may still be on disk: the write precedes the sync; or no WAL was open and nothing was written); `Unknown` (3.0.0) = the log had not answered for one within `wal_ack_timeout_ms`; `NotConfigured` = nothing was promised | that a peer has it on disk; `Failed` never means the bytes are absent |
| gateway `POST /gateway/overlay/consistent/set`, `/consensus/cross_group_propose` | JSON `"local_durability"` (+ `"local_durability_error"` for `failed`, `"local_durability_detail"` for `unknown`) | the same receipt, by `LocalDurability::tag` | as above; the SDKs model absence (`None` / `null`: the gateway did not say) |
| `emit_reliable` (`ServiceHandle`) | `AckResult::{Acknowledged, Timeout}` | `Acknowledged`: the target's handler ran and answered | `Timeout` is **not** "not delivered" — the handler may have run and the ack been lost |
| `deliver_event` (mailbox) | `bool` | a KV write under `mailbox/{target}/{kind}/{hlc}/{sender}` was applied locally and queued | delivery: that is the target's drain, later |
| `TupleSpace::take` → `complete` (`mycelium-tuple-space`) | item / `Ok` | a claim under a lease; `complete` acknowledges the item and queues the next stage atomically (WAL-backed at the primary) — a receipt about the **pipeline**, not about the consumer's effect | that the consumer's business transaction happened, or that a worker which died after acting but before `complete` did not act — the expired lease **re-queues**, and the second worker acts again |
| `mycelium-wiki` `GitStore` CAS / claim-check ingest | `Ok` / `Conflict` | at-least-once, never-lose; the reconcile is an **idempotent append-merge** | store-level exactly-once — a `Conflict` caller may apply an edit more than once (wiki page, `concurrent_idempotent_appends_deliver_every_edit_exactly_once`) |

Two facts that shape everything below:

- **An apply-first operation is observable before its durability can fail.** Every write site applies
  to the store, then hands the record to the WAL (runtime invariant, `docs/wiki/dev/architecture/runtime-invariants.md`
  §Persistence). Readers, subscribers and effects can see the value before `append_sync` returns
  `Err`. A caller receiving a durability failure therefore **cannot infer that nothing happened**.
- **A timeout is not a negative.** In every row above, the absence of an ack within a deadline is
  compatible with the operation having fully happened. The substrate has no verb that returns
  "nothing happened".

## 1a. What `set_with_min_acks` could never establish *(PR 4a, measured 2026-09-15)*

The row above said *propagation evidence*, and PR 4a was scoped to narrow its `>=` to an
exact-identity match. Implementing it turned up something the record had not: **the verb cannot
observe its own write's propagation at all**, and never could.

Measured before changing anything, on two connected nodes — the peer demonstrably holding the value:

```
set_with_min_acks(1) -> Err(Timeout { acks_received: 0 }); B holds the value: true
```

Three facts compose into it, each correct on its own and none visible from the call site:

1. A `GossipUpdate`'s `sender` is its **originating** node, carried unchanged across every
   forwarding hop (`connection.rs` forwards `GossipUpdate { ttl: fwd_ttl - 1, ..update }`). A peer
   relaying our write is therefore attributed to **us**, and the tracker's loopback filter
   (`sender != self_hash`, there to reject our own local apply) discards it.
2. Fan-out **excludes the origin** (`try_send((data, update.sender, ForwardHint::All))`), so the
   relayed copy is never sent back to us in the first place — echo suppression by origin, not by
   previous hop.
3. Anti-entropy re-attributes the entries it delivers to the **receiving** node
   (`sender: node_id.id_hash()` in the `StateResponse` arm), so that path is loopback too.

No inbound frame on this substrate says *a peer holds your write*. The counter could only ever be
moved by **a different node independently originating a write to the same key** — which is why the
only two tests were a zero-ack case and a no-peers timeout: the success path had never been
exercised, in three years of the verb existing.

**What PR 4a therefore did.** It removed the false positive it was scoped to remove — an ack now
requires the payload's `content_hash` to match, so a newer overwrite counts for nothing — and it
made the gap executable rather than latent:
`a_peer_holding_the_write_still_produces_no_acknowledgement` asserted the timeout *as the contract*,
with the peer holding the value in the same test.

**How PR 4b closed it (2026-09-15).** Not by a better predicate — no predicate over inbound updates
can work, because the evidence is not in that stream. By **asking**. The origin sends each peer the
operation's identity (stamp, content hash, key); the peer answers about its own state, and the
answer is the evidence. Three properties follow, each of which is why a more obvious design was not
taken:

- **No wire change.** The exchange rides the existing RPC layer (individual-scope signals), so
  `WIRE_VERSION` is untouched. A peer on an older build never answers, which reads as *unknown*.
- **No retained operation status.** The peer answers from live state — does my store hold this exact
  stamp and content, and is my WAL synced past it? Nothing is remembered per operation, so there is
  no table to size or expire. The same conclusion §9a reached for the prepared write.
- **No per-entry durability tracking.** Records append in order to one file, so a single
  `fdatasync` (`WalHandle::sync`, added for this) establishes durability for **everything already
  appended**. *Already appended* is the condition, and the store holding a record does not imply it:
  the inbound path applies, then appends. Two holes followed and are closed by declining the claim,
  not by tracking entries — an append the writer dropped (the Phase-C audit, `dropped_appends`), and a
  record between its apply and its append when the question arrives (external review 2026-10-31, F3;
  `WalHandle::inbound_in_flight`, `src/agent/replica_sync.rs`). Both are one number for the node, so
  a busy or degraded peer answers *not established* for any record, never *persisted* for the wrong
  one. The drops are read before the sync and again after it (3.0.0), since a local write waiting for room ahead of the sync can
  give up meanwhile; and a snapshot that began after a drop was counted covers it (`uncovered_drops`).

The verb moved up a layer to get there. `set_with_min_acks` was an extension trait on `KvHandle`,
which holds only `CoreCtx` — and core knows nothing about RPC, deliberately. "Consistency as a
service, not a foundation" had put the verb one layer *below* the protocol it needed. The
replacement, `GossipAgent::set_with_replica_sync`, lives where both halves are reachable and returns
a receipt naming who answered; the old verb went at 3.0.0.

The PR 4a pin was replaced by `a_peer_holding_the_write_acknowledges_it`, in the open, which is what
that pin existed for.

**The lesson for this record.** §1's inventory was written by reading each call site's own code, and
every row was right about what its code did. This row was wrong about what the *composition* did,
because the three facts live in three different files and none of them is wrong. An inventory of
claims needs at least one measurement per row, not only a reading — the same discipline §8's floor
applies to semantics, applied to reachability.

---

## 2. Decision — four receipts, kept strictly separate

An acknowledgement is a **receipt**: a typed statement of exactly what was established, by which
component, at which point. Four kinds, never conflated, never inferred from one another:

| Receipt | Establishes | Established by | Strength |
|---|---|---|---|
| **Local application** | what became of the operation at this node's store — `Applied` · `AlreadyCurrent` (an idempotent retry: the store already holds exactly this operation) · `Superseded` (a *different, newer* value won) · `Refused` (the live-entry cap declined it; the key may be absent — since ER43 the receipt verbs answer it as `ReceiptError::StoreFull`, and nothing climbs past it: no WAL append, no gossip) | `apply_and_notify_reporting` | the store's own LWW rule; visible immediately |
| **Local sync** | **this exact operation** crossed this node's persistence barrier — `OnDisk` (fsynced WAL record), `Buffered` (the WAL accepted it but this node's `SyncMode` does not sync per append, so it survives a process crash and not a power loss), `Failed` (**durability not established**: the writer was gone or the write or sync returned an error — the bytes may or may not be on disk, since `wal_append` writes before it syncs), `Unknown` (**the log has not answered**: the wait ran out at `wal_ack_timeout_ms`; the record may be on disk, reach it later, or never — neither durable nor failed), `NotConfigured` (no persistence: nothing was promised) | the WAL writer's forced-`fdatasync` append (`WalHandle::append_sync`, since v2.4.2) | a durability claim in the module-doc sense: `Err` is never swallowed, and `Failed` is never read as *absent* |
| **Replica sync** | **named, distinct peers** — origin excluded — persisted **this exact operation** | *(PR 4b, done)* the origin asks; each peer checks its store for that exact stamp and content, forces an `fdatasync`, and answers. `persisted_by` names those that answered yes; everyone else is **unknown**, never "did not persist" | the peer's answer *is* its own local-sync receipt for that operation — it holds the record across its own restart, which `an_acknowledged_replica_still_holds_the_record_after_restart` gates |
| **Destination commit** | the destination committed the business change **and** its dedup result **in one transaction** | the effects companion's reference destination (PR 5; SQLite) | exactly-once *effect*, by the destination's transaction, never by the substrate |

Rules that hold for every kind:

1. **A receipt names its point on the ladder.** `Applied` is not `OnDisk`; `OnDisk` on one node is not
   `ReplicaSync`; three replicas are not a destination commit. A higher rung is never implied.
2. **Same identity, different content, is a conflict** — never a silent overwrite of a receipt.
3. **A timeout returns partial evidence or `DeliveryUnknown`** — the rungs that were established, then
   an explicit *unknown* for the rest. Never a negative.
4. **A receipt carries who established it** (node id for local/replica; destination id for commit), so a
   later reader can tell an attestation from a claim.

### 2.1 Per-receipt semantics (D8, rev 1.1) — defined independently

Each row answers four questions on its own; no row borrows another's answer.

| | Visible when | Durable when | May subscribers / effects run before durability? | After a sync failure, what remains true |
|---|---|---|---|---|
| Local application | at `apply_and_notify` | never promised | yes — that is the meaning of this receipt | the value is still in the store and may have gossiped; `Applied` stands |
| Local sync | at `apply_and_notify` (apply-first) | when `append_sync` returns `Ok` | **yes** — the value is visible and may have propagated before `Err`; the receipt says `Failed`, the *application* receipt still says `Applied`. A caller that must not act on an undurable value reads the local-sync receipt before acting, not the store | applied and possibly propagated; **durability unknown** — `wal_append` writes the record before `sync_data`, so a failed sync leaves the bytes possibly on disk and a later `replay` may restore them; the receipt never claims the record is absent. What is promised: nothing; what may happen on restart: local replay *or* anti-entropy from peers |
| Local sync (**required**, PR 3) | **only after** the forced sync returns — persist → apply → gossip | when `append_sync` returns `Ok`; the receipt is always `OnDisk` | **no** — nothing is applied, notified or gossiped until durability is established | on failure, **this attempt applied nothing**: no store entry, no subscriber, no frame *as a result of the call*. Whether the operation can still appear here **after a restart is unknown** — the WAL writes before it syncs, so a failed sync may leave a replayable record (`regression_an_unsynced_record_still_replays`). Permanent non-application would need machinery the WAL does not have; the contract says unknown rather than implying never (review, 2026-09-15) |
| Replica sync | at the origin's apply; at each replica's apply | when the named peer's persisted ack for this `operation_id` arrives | yes at the origin; the receipt lists which replicas answered | the origin's local receipts stand; the replica set is partial and named; `DeliveryUnknown` for the rest |
| Destination commit | at the destination's transaction commit — **not** before (the destination decides visibility) | at that commit | **no** — the destination's transaction is the boundary; a retry before commit is deduped by `operation_id` inside it | the destination either committed (and will answer the retry with the same receipt) or did not; the companion reports `DeliveryUnknown` until a retry resolves it |

### 2.2 Ordering (D8)

**Apply → persist stays the invariant.** Every write site applies to the store, then hands the record
to the WAL. The reviewer's *persist → sync → apply* is permitted on the strong path (PR 3's required
local sync) **only because the snapshot merges the WAL tail before truncating** — so a record the writer
fsynced before the caller applied it cannot be discarded. That dependency is pinned by
`regression_snapshot_retains_wal_record_acked_before_local_apply` and
`regression_writer_threshold_snapshot_right_after_ack_keeps_write` (`mycelium-core/src/persistence.rs`,
`durability_tests`): if either fails, persist-first is no longer admissible. Two orderings may each have a
contract (§2.1); they may not silently share one meaning.

The strong path's users, so the list is one place: `kv_set_requiring_sync` / `set_requiring_sync` (the receipt path), and
since the external review of 2026-10-31 (R3) the grant records a step must not proceed without — the agent's `consumed`
marker, a door's `used/{door}` marker, a revocation's checkpoint and `revoked` record — through
`state_machine::write_owned_kv_durable` and `grants::write_record_durable`. Each is persist → apply → gossip, admissible
only while the two regressions above hold.

## 3. Identities (PR 2 code; stated here so nothing else mints a second scheme)

- **`operation_id`** — caller-generated, assigned **before dispatch**, stable across retries, worker
  replacement and gateway hops. It is the key of every receipt and of destination-side dedup. A retry
  **re-submits the same stamped update**: retries must not tick a fresh HLC (D11) — PR 2 adds a core
  API to submit a pre-stamped update. Same `operation_id` + different content ⇒ `Conflict`.
- **`attempt_id`** — one per delivery attempt of an operation; distinguishes "the second try was
  acked" from "the first was". Receipts carry both.
- These are the identities the **AE0 action envelope** binds (plan §6.8; queue item 3) and the
  `GatewayCaller` context (item 7, shipped) attributes: one identity scheme for durability receipts,
  authorisation evidence and resource accounting (§6.7 RA1).
- Wire: identities travel in the payload the existing verbs already carry; **wire v12 unchanged**.

## 4. Failure vocabulary (names fixed here; types in PR 2)

`LocalApplication::{Applied, AlreadyCurrent, Superseded, Refused}` ·
`LocalDurability::{OnDisk, Buffered, Failed, Unknown, NotConfigured}` ·
`ReplicaSync { persisted_by: [NodeId], missing: [NodeId] }` · `DestinationCommit { destination,
dedup: Fresh | Replayed }` · `Conflict` · **`DeliveryUnknown`**. Every verb on the receipt path
returns one of these or a typed error; `bool` survives only on the existing verbs, deprecated where
a receipt replaces it.

**Four application outcomes, not two (review, 2026-09-15).** The store's "nothing changed" covers
three different truths: the operation *is* already the current value (an idempotent retry), a
*different, newer* value won, or the live-entry cap refused the write and the key may be absent.
Reporting all three as `Superseded` would claim a newer value had won when none had — the same class
of overclaim as the durability one below, in the rung above it.

**`Buffered` — a state this record was missing, found by implementing it (PR 2, 2026-09-15).** The
three original states assumed every write is either forced to disk or failed. That is true only under
`SyncMode::Flush` or an explicit `append_sync`: under `Async` or `Os` a successful append reaches the
OS page cache, which **survives a process crash and is lost to a power failure**. A receipt claiming
`OnDisk` there would have claimed a durability the node never established — precisely the overclaim
this axis exists to end — and one claiming `Failed` would have denied a write that is very likely
recoverable. `Buffered` says what is true, and PR 3's required-sync write is how a caller *demands*
`OnDisk` instead. The layering matches item 6's storage model (`replay-nondeterminism-inventory.md`
§5): process memory, OS page cache, durable storage, directory metadata are four different things.

**`Unknown` — rule 3 applied to the node's own log (3.0.0, #1152).** The three states above are all *answers* of the log.
A write also waited for that answer with no bound, and for room in a gossip shard's queue with none, so a stalled disk made
a receipt write hang: the one outcome the vocabulary says must not happen. Both waits are bounded now
(`wal_ack_timeout_ms`, `gossip_room_timeout_ms`), and the first gave the rung a fifth state. It is not `Failed`, which is
the log saying that it did not: a reader that repairs, alerts or refuses on a failure must not do so because nobody has
answered yet. It is not `Buffered`, which is the log saying that it has the bytes.

What the bound ends is the **wait**. *(a)* The store already holds the value, and peers may: apply comes first. *(b)* A
record that was handed over keeps its place in the log's queue; it is written, synced and counted as any other, so a later
write to the key lands behind it and wins at replay. *(c)* One that found no room in the queue was never the log's: it is
counted as a dropped append, and the next snapshot of the store carries it. *(d)* A **required-sync** write is refused
(`DurabilityNotEstablished`) having applied nothing; its record may still land, and then come back at a restart, exactly as
after a failed sync (§2.1). *(e)* A **commit** stops waiting at the first record that is not established, failed or unanswered, and hands the
rest to the log unawaited, so a log that does not answer costs one bound rather than one a record (one that answers each record late costs the sum), and the receipt says what that first record's fate is. *(f)* An **acceptor** answers an unknown as it answers a failure, by not answering: a promise it is not sure
to remember is one it must not give.

A wait for shard room has no rung: a frame that found none is in no queue, `queued_for_gossip` is `false`, and
anti-entropy carries the value.

## 5. Compatibility (§9's one rule; D24)

Compatible additions on 2.x, "compatible" by **Rust's** rules — and by those rules **adding a field to
`ConsensusResult::Committed { .. }` is breaking**: the variant's fields are not `#[non_exhaustive]`, so an
exhaustive destructure without `..` and every construction stop compiling (v2.4.2's own addition of
`persisted` forced exactly that `..`, CHANGELOG 2.4.2). D24's "a new representation beside the old"
therefore means a **new result-returning API**, not a new field: PR 2 adds `cluster_propose_receipt` /
`group_propose_receipt` (names indicative) returning a new `CommitReceipt { local_durability:
LocalDurability, .. }` type marked `#[non_exhaustive]` from birth, and the KV write receipts arrive
the same way on new verbs (`set_with_receipt`, …). `ConsensusResult::Committed { persisted }` is
**unchanged in shape**; `persisted` is documented as the collapsed bool and `#[deprecated]` in favour of
the receipt API; the gateway JSON gains `"local_durability"` beside `"persisted"` (JSON is additive-safe);
the SDKs expose the new state (they already model absence). Adding the field to the variant itself is
scheduled for the `3.0.0` ledger with the removal of `persisted` (§6.6). `set_with_min_acks` kept its
signature on 2.x and went at 3.0.0.

> **Landed 2026-09-18 (PR 7, gateway/SDK parity).** The two consensus-backed gateway verbs
> (`overlay/consistent/set`, `cross_group_propose`) answer `"local_durability"` beside `"persisted"`,
> named by `LocalDurability::tag` — `on_disk` · `buffered` · `not_configured` · `failed` (+
> `"local_durability_error"` for the last) — and the handlers go through the same `receipt_from` as
> `cluster_propose_receipt`, so HTTP cannot drift from Rust. `"persisted"` is read off the result
> *before* it becomes a receipt: the old field is unchanged and its floor pin does not move. The SDKs
> read the fields (`local_durability` / `localDurability`; absent → `None` / `null`). The live test
> shows the collapse undone — a node without persistence answers `persisted: true` **and**
> `not_configured`. Not shown live: `failed` (a stopped writer is not inducible from outside); its
> rendering is unit-pinned. `persisted` itself is still not `#[deprecated]` — that step waits for the
> 2.8.0 cut, with the rest of the receipt verbs' deprecation notes.

> **Removed in 3.0.0.** `persisted` is gone from the variant, the gateway's JSON and both SDKs; the variant gained
> nothing in its place. The engine builds a commit's `CommitReceipt` where it writes the records
> (`ConsensusEngine::commit_decision`), and a verb that answers `ConsensusResult` drops the durability, so no door has to
> work it back out of a bool. `cross_group_propose_receipt` is new: that verb had reported `persisted` and had no receipt.
> A failed commit is shown live at every door (the WAL poisoned between the proposer's own acceptance and its commit).

## 6. Reconciling with `exactly-once-effect.md` (D11)

That record **declined-with-evidence** a shared *in-flight tracker* code overlay across the tuple space
and the blackboard: their in-flight clocks diverge (wall-clock-ms + persisted + cross-node versus
monotonic `Instant` + in-process), and a shared kernel would couple crates with divergent evolution.
The contract there — *at-least-once + idempotent merge = exactly-once effect* — is exactly rule 1 of
§2: the substrate never provides the last rung.

The effects companion (PR 5) does not revisit that decision. It adds a **different artefact**: a
transactional *reference destination* whose dedup table is keyed by `operation_id` and committed in the
same transaction as the business change — the **destination-commit receipt**. The in-tree users prove
the pattern with consumer-specific idempotent merges (the tuple space's claim/ack/requeue in the
exactly-once work-distribution proof, `docs/wiki/dev/history.md`; the wiki's append-merge that skips an
already-contained body). None of them yields a *receipt* a third party can read, and each idempotency
is bespoke. What a SQLite destination adds is the generic, inspectable form of that last rung: the
transaction boundary, the dedup row, and the receipt that says which one this attempt was. It is
justified where the tracker overlay was not because it does not couple the two companions — it sits
*beyond* both, at the resource that the caller already trusts (posture rule 3(ii)).

> **Landed 2026-09-18 (PR 5, `mycelium-effects`).** `EffectDestination::apply` commits the dedup row and the
> business change in one `IMMEDIATE` transaction and returns `DestinationCommit`; `SqliteDestination` is the
> reference. The one addition to what this section anticipated: the effect's `content_hash` is §3's own
> `content_hash(operation_id, payload, false)`, so the axis has one specified hash and not two. A deadline
> overrun is `DeliveryUnknown` and the retry resolves it — the rule §4 states, tested end to end.

## 7. Mapping the existing at-least-once primitives into the vocabulary

| Primitive | Today's ack | In the vocabulary |
|---|---|---|
| `emit_reliable` | `Acknowledged` / `Timeout` | an application-level *receipt of handling*; `Timeout` ⇒ `DeliveryUnknown` |
| mailbox `deliver_event` → `open_mailbox` | `bool` queued; the drain delivers | local application at the sender; durability = the mailbox key's local sync on a persisted node; delivery = the target's drain (a later local application there); no receipt crosses back |
| tuple-space `take` / `complete` / requeue | claim under lease; atomic lane move | `take` = local application at the primary (+ local sync via its WAL); `complete` = the **pipeline's own** receipt — the item was acknowledged and the next stage queued, atomically, at the primary (local application + local sync there). It neither performs nor verifies the consumer's business transaction: idempotency makes a retry *safe*, it does not prove the effect *happened*. A destination-commit receipt, when the effects companion (PR 5/6) provides one, is a separate record linked to the same `operation_id`; `complete` never stands in for it. Lease expiry = `DeliveryUnknown` resolved by re-delivery. *Landed 2026-09-18 (PR 6): `mycelium-effects::tuple_consumer` commits the effect under `tuple/{ns}/{stage}/{id}` before `ack`/`complete`; a re-delivered item is `Replayed`, and a refused one is left in flight. The id is the operation's identity, so it must not be reissued: a WAL with history fences past every id it held, and since ER3 (2026-11-27) a space with no id history starts from the wall clock, so `Replayed` is not answered for new work after a restart — under the clock assumption stated at [what-is-proven](../operations/what-is-proven.md#fresh-id-space-not-reissued)* |
| `set_with_min_acks` (**removed at 3.0.0**) | propagation count `>=` | **nothing** (§1a). The origin cannot observe its own write's propagation, so it times out however widely the write spreads. Replaced by `GossipAgent::set_with_replica_sync`, which asks each peer and returns a **replica sync** receipt naming who answered and who is unknown |
| a consensus commit | `ConsensusResult::Committed`, or `CommitReceipt` from the receipt verbs | local application (cluster-committed); the local-sync rung is on the receipt alone since 3.0.0 |

## 8. The regression floor (this PR, code)

Executable pins of *today's* semantics. A later PR changes a meaning by changing a pin, in the open.

| Pin | Where | What it holds |
|---|---|---|
| `a_peer_holding_the_write_acknowledges_it` (PR 4b, **replaces** `a_peer_holding_the_write_still_produces_no_acknowledgement`) | `src/agent/kv_handle_tests.rs` | the flip. PR 4a asserted the timeout as the contract so that closing the gap would have to change this pin in the open; PR 4b changed it. A peer now names itself in the receipt, the origin is never counted, and no peer is left unknown |
| `an_acknowledged_replica_still_holds_the_record_after_restart` (PR 4b; the **Phase B exit gate**) | same | an acknowledgement survives the event it insures against: the peer answers `persisted`, is stopped and restarted from the same directory, and answers `persisted` again — from its replayed WAL, with nothing re-gossiped to it. A mechanism answering from memory would pass the first assertion and fail this |
| `a_malformed_query_is_refused_never_guessed`, `a_query_round_trips_and_binds_all_three_fields`, `every_answer_round_trips` (PR 4b) | `src/agent/replica_sync.rs` | the query binds stamp, content and key together; a short, empty or non-UTF-8 frame is refused rather than answered as though it were a different question; an unknown answer tag is not an answer |
| `floor_a_commit_with_no_persistence_reads_not_configured` (3.0.0, **replaces** `floor_committed_persisted_is_true_when_persistence_unconfigured`) | `src/lib_tests.rs` | with no persistence every proposing verb's receipt reads `NotConfigured`. The pin held `persisted: true`, the D24 collapse; the field is removed and the pin moved with it |
| `a_commit_whose_wal_refuses_the_decision_is_failed_at_every_door` (3.0.0) | same | a commit this node's WAL refuses is `Failed` from the four receipt verbs and the two gateway routes, and still a commit |
| `a_stalled_wal_writer_answers_unknown_and_never_hangs`, `a_full_wal_queue_answers_unknown_and_never_hangs`, `a_full_shard_answers_not_queued_and_never_hangs`, `a_required_sync_write_on_a_stalled_writer_is_refused_and_applies_nothing`, `a_commit_on_a_stalled_writer_is_unknown_within_one_bound` (3.0.0, #1152) | `src/agent/http/local_wait_tests.rs` | a local write's waits end, and what each answers then |
| `a_record_whose_caller_stopped_waiting_is_written_in_its_place`, `a_sync_that_fails_after_its_caller_left_is_counted_and_poisons`, `a_record_that_found_no_room_is_in_no_queue_and_a_snapshot_carries_the_store`, `an_answer_that_says_timed_out_is_a_failure_and_not_an_unknown` (3.0.0, #1152) | `mycelium-core/src/persistence.rs` | the bound ends the wait and not the write: (b)–(d) of §4 |
| `a_commit_with_persistence_configured_and_no_wal_open_is_not_on_disk` (3.0.0) | same | nothing was written, so it is `Failed`; it read `OnDisk` until 3.0.0 |
| `a_commit_receipt_on_disk_survives_a_restart` (was `consensus_commit_reports_persisted_and_survives_restart`) | `src/lib_tests.rs` | `OnDisk` means the fsynced WAL append |
| `regression_snapshot_retains_wal_record_acked_before_local_apply`, `regression_writer_threshold_snapshot_right_after_ack_keeps_write` (existing) | `mycelium-core/src/persistence.rs` | the WAL-tail merge that makes persist-first admissible (§2.2) |
| `regression_closed_writer_never_acks_success`, `regression_writer_dying_mid_request_is_an_error`, `append_sync_fdatasyncs_in_async_mode` (existing) | same | an ack is a durability claim |
| `golden_fixture_replays_every_released_on_disk_format` | same | §9 |
| `an_identical_tombstone_is_already_current_and_wakes_no_watcher` (engineering review ER17) | `mycelium-core/src/store.rs` | **moved in the open**: re-applying the identical tombstone is `AlreadyCurrent` and notifies no watcher (it was `Applied`, and every anti-entropy round's re-send woke the watchers over held tombstones); an equal-stamp tombstone over live data is still `Applied`, and an equal-stamp data write over it `Superseded`. The golden fixtures do not move — replay ends in the same state |
| `a_write_the_store_refuses_is_store_full_and_reaches_neither_the_wal_nor_a_peer` (engineering review ER43) | `src/lib_tests.rs` | **moved in the open**: a write this node's live-entry cap refuses is `ReceiptError::StoreFull` on the receipt and required-sync paths, and none of the own-write verbs appends it to the WAL or gossips it (it was `Ok` with `application: Refused` beside `on_disk`, appended, gossiped and replayed after a restart). The gateway's KV doors answer it `507 store_full` (`a_full_store_is_answered_507_store_full_by_every_kv_write_door`, `src/agent/http/http_tests.rs`) |
| `a_synced_write_keeps_its_slot_and_a_crash_restores_exactly_what_was_acknowledged`, `a_record_from_a_peer_the_store_refuses_is_not_appended_to_the_wal` (ER43's review, S1) | `src/lib_tests.rs` | the required-sync write holds a live-entry slot from before its sync to its apply, so the record synced is the record applied; after a crash the write acknowledged `on_disk` is held and the one answered `StoreFull` is not; a peer's record the store refuses is not appended. Replay applies no cap, so a write acknowledged after a tombstone freed its slot survives whatever the WAL's order (`replay_restores_an_acknowledged_write_whatever_the_wal_order_of_the_slot_it_took`, review round 2). With `a_grant_answered_store_full_does_not_stand_after_a_crash` (`src/agent/http/grants.rs`) |
| `receipt_tests::*` (PR 2) | `src/lib_tests.rs` | the receipt path: an unpersisted node promises nothing; `Buffered` ≠ `OnDisk`; a late retry is `Superseded` and does not clobber the newer value (D11's rationale, executable); an *identical* retry is `AlreadyCurrent`, not `Superseded`; two retries from one receipt get distinct attempt identities; a retry reuses its stamp; same identity + different content is a `Conflict` that writes nothing; an oversized write is `Rejected` before it applies; a commit receipt separates agreement from local durability and reads a timeout as `DeliveryUnknown` |
| `a_required_sync_write_establishes_disk_even_in_async_mode`, `a_refused_required_sync_write_leaves_nothing_visible`, `a_required_sync_retry_keeps_the_stamp_and_refuses_changed_content` (PR 3) | `src/lib_tests.rs` | the strong path forces `OnDisk` whatever the node's `SyncMode`; a refused required-sync write applies nothing in that call — no store entry and no subscriber, which is what persist-first buys and the ordinary path cannot promise; retries keep the stamp and refuse changed content |
| `a_prepared_write_survives_a_lost_acknowledgement_without_clobbering`, `a_prepared_write_binds_its_content_and_round_trips` (PR 3) | `src/lib_tests.rs` | a caller that lost its receipt retries from a token prepared before dispatch: the retry is `Superseded` and the newer value survives, while re-issuing by `OperationId` alone clobbers it — the contrast is asserted in the same test. The token binds its content and survives serialisation |
| `regression_an_unsynced_record_still_replays` (PR 3) | `mycelium-core/src/persistence.rs` | a written-but-unsynced record replays, so a durability failure may not claim the value can never appear here — the bound on §2.1's required-sync row |
| `regression_append_acked_never_acks_a_dead_writer` (PR 2) | `mycelium-core/src/persistence.rs` | the receipt path's append awaits an acknowledgement: a dead writer is `Failed` in every sync mode, never `Buffered`. `append`'s fire-and-forget `Ok` in `Async`/`Os` is asserted alongside — it is why the receipt path cannot use it |
| `content_hash_golden_vectors` (PR 2) | `mycelium-core/src/receipt.rs` | the receipt's content hash is FNV-1a/64 over a specified canonical encoding, pinned by literals verified against an independent implementation — a receipt travels between builds, so a drifting hash would raise false `Conflict`s |

## 9. Golden on-disk fixtures (V2, this PR)

`tests/fixtures/persistence/<format>/{wal.bin, snapshot.bin, expected.json}` — real files written by
the writer of a released format, replayed in CI by `golden_fixture_replays_every_released_on_disk_format`
through the production `replay` + LWW apply path, and checked against `expected.json`. Every released
format gets a directory; the test walks all of them. Today there is **one** family, `fixint-v1`: the
`serde_fixint` (bincode-fixed-int-identical) encoding of `KvSnapshot { snapshot_hlc, entries }` and the
`u32le`-length-prefixed `SyncEntry` WAL records, unchanged since persistence shipped in v1.0.0 (the
bincode → `serde_fixint` swap was byte-identical, pinned by `layout_is_pinned_by_goldens`). The fixture
exercises what the invariants protect: a key present in both snapshot and WAL with LWW deciding, a
WAL-only key whose HLC is *older* than the snapshot watermark (invariant 2), and a tombstone.

When item 1 changes the format (a record with identities, PR 2/3), the writer of the new format adds
`fixint-v2/…` and the old directory stays: every released file must still replay. The fixture is
regenerated only by the ignored test `regenerate_golden_fixture_fixint_v1`, run by hand, never in CI.

## 9a. Retrying without the receipt — the prepared write *(PR 3; rationale corrected 2026-09-15)*

The plan pairs "required local sync" with **retained operation status**: a node remembering an
operation's outcome so a retry can be answered from the record. The first draft of this section
deferred it, arguing that a per-node `operation_id` registry was destination-side dedup in disguise.
**That argument was wrong, and review said so.** Remembering *a local write's* stamp, content binding
and receipt claims nothing about any external business transaction; those are separate guarantees,
and §6's rule about the destination rung does not reach a KV write that has no destination in it.

The concrete cost of that mistake was not theoretical. Without something retained, a caller that
**loses the acknowledgement** cannot use the safe retry path at all: `retry_requiring_sync` needs the
prior receipt, and re-issuing by `OperationId` alone mints a fresh HLC — so a retry arriving after a
newer value took the key outranks and silently undoes it, the precise hazard D11 exists to prevent.
Review reproduced it.

**What is adopted: a caller-held prepared operation, not node-held status.** `prepare_write` stamps
the operation *before dispatch* — identity, key, content binding, HLC — and returns a small
serialisable [`PreparedWrite`]. Committing it is idempotent by construction: every attempt reuses the
original stamp, so a late retry is `Superseded` rather than a silent overwrite, and an unchanged one
is `AlreadyCurrent`. The caller persists the token if it must survive its own restart, which is
exactly the situation where a receipt was lost.

Why this over bounded node status: the state lives with the party that needs it across process
boundaries, so there is nothing to size, expire, or explain when a retry arrives after eviction —
the questions a bounded registry would have had to answer, and the place where "expired status"
could have silently authorised re-execution.

**What it does not do.** Two prepared writes minted for the same `OperationId` with different content
are two different stamps, and no node-local state detects that they claim one identity. Detecting it
belongs where the identity is consumed — destination-side dedup (PR 5) — or with the caller. Bounded
local status remains available as a *convenience* later; it is no longer needed for **safety**.

## 10. What this record does not decide

The receipt types' exact shapes (PR 2), the required-sync API (PR 3), the peer-persistence protocol
(PR 4b), the destination schema (PR 5) — each PR carries its five-part statement. And the substrate
still never decides truth: a receipt is evidence a reader interprets; acceptance is the reader's
(Property 7, extended to evidence by item 3).
