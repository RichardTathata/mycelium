# 24 · Commitments — the Contract Net

Chapter 14 covers two ways work finds a worker: the **tuple space** routes by position, the
**blackboard** routes by content. This is the third. The contract net routes by **negotiation** — a
requirement is announced, participants offer, one is awarded.

It is grounded in [`mycelium-commitment`](../../mycelium-commitment/). The runnable demonstration is
[`redistribution_cn`](../examples/redistribution-cn.md).

Two questions this chapter answers:

- **"When would I negotiate rather than just queue work?"** When the participants know something the
  announcer does not — their own capacity, cost or suitability — and you want that expressed as an
  offer rather than guessed at by a dispatcher.
- **"What stops two nodes both believing they won?"** The award is a **receipt-bearing operation**
  under a stable operation identity, and one requirement takes exactly one award.

---

## The honest core: an award is a receipt, not a write

```rust
pub struct Awarded { award: Award, receipt: WriteReceipt }
pub struct AwardedLinearizable { award: Award, commit: CommitReceipt }
```

**The award is never a key-value write alone.** It carries chapter 18's `WriteReceipt` under
`operation_id = cn/{requirement}/award`, so a retry of the award is recognisable as a retry, and its
durability is exactly what the receipt says — no more.

The linearizable form makes **two** statements rather than one: the cluster agreed, *and* this node's
own durability is whatever `commit.local_durability` reports. Those are different facts and the type
keeps them apart.

An award also names the offer it accepted, by that offer's position in the log. That is the
mechanical form of a rule worth stating plainly: **no component assigns another participant's
obligation.** An award points at something the participant volunteered.

---

## Five records, one mechanism each

| Record | Where it lives |
|---|---|
| `Announcement` | a key-value head, declarer-owned |
| `Offer` | appended to the requirement's offer log |
| `Award` | a key, written **with a receipt** |
| `Report` | appended to the report log |
| `Assessment` | appended to the assessment log, signed |

Time enters through the caller, so every decision is **pure in time** — which is what makes these
runs replayable under chapter 19.

---

## The award rule is pure, so the award can be checked

```rust
pub enum AwardRule { LowestParticipant }   // lowest participant id, ties on the earlier offer
```

`choose` is a pure function of the offers. **Every reader of the streams reaches the same
conclusion**, which is what lets an award be *checked* rather than trusted. A rule that consulted
anything outside the offer log would make the award an assertion.

### And a pure rule over forgeable inputs checks nothing

An offer names its participant in a **field**. Until 2026-09-23 nothing bound that field to anyone,
so a member able to append to the stream could post an offer naming somebody else — and because
`LowestParticipant` is deterministic, every reader checking the award against the offers would agree
the award was **correct**. The purity of the rule is what made the forgery invisible: the check
confirms the rule was applied, not that the inputs were real.

So an offer is signed when its participant holds a key, and a declarer that cares awards on the
**checked path** — a close it signed, and only offers their participants signed:

```rust
use std::collections::HashMap;

use ed25519_dalek::SigningKey;
use mycelium_commitment::{AwardRule, Awarded, CommitmentRefusal, ContractNet};

/// `hub` announces a pickup, `driver` offers on it, and `hub` awards it on the checked path. `directory` maps a
/// participant to the key it signs with; where that comes from is the identity layer's question.
async fn award_pickup(
    hub: &ContractNet, hub_key: &SigningKey,
    driver: &ContractNet, driver_key: &SigningKey,
    directory: &HashMap<String, [u8; 32]>, now: u64, deadline: u64,
) -> Result<Awarded, CommitmentRefusal> {
    // Keep what this returns: the close and the award are about this text, and so is the declarer after a restart.
    let pickup = hub.announce_signed("pickup-9", "2 crates", "delivered before 15:00", deadline, Some(hub_key), now)?;

    // The participant reads the announcement the hub signed, judges its terms, and signs an offer on that text.
    let seen = driver.announcement_of_verified("pickup-9", "hub", |p| directory.get(p).copied())
        .ok_or(CommitmentRefusal::AnnouncementUnproven)?;
    driver.offer_signed(&seen, "2 km", Some(driver_key), now)?;

    // At or after the deadline the declarer closes, signed: the close names the offers that arrived in time.
    hub.close(&pickup, Some(hub_key), deadline)?;
    // The checked path: the announcement you hold and the close must verify under the key of the declarer *you* name
    // ("hub"), only offers on it that their participants signed are candidates, and only an award "hub" signed counts.
    let plan = hub.plan_award_verified(&pickup, AwardRule::LowestParticipant, deadline, "hub",
        |p| directory.get(p).copied())?;
    let fleet = hub.fleet_id()?;                        // every signature is for one fleet: this node's
    hub.commit_award(plan.signed(fleet, hub_key)).await   // signed too, so `verify_award` can check the declarer
}
```

This is compiled and run as `mycelium-commitment/tests/guide_award.rs`, which holds this block to its source byte
for byte. `offers_verified` (which `plan_award_verified` uses) takes the offers on the announcement **you hold** and checks each against the key of the participant
**the offer names**, so an offer signed by its forger fails — which is the attack worth stopping, not the careless
one. The close must verify under the key of the declarer **you** pin, not the one a writable head names, and only an
award that declarer signed counts as already made, so a member's unsigned close or award does not block this path
and a forged offer is not a candidate on it. It is not unsteerable: a member who deletes or rewrites a named offer
removes it from the candidates (the crate doc's follow-up). `plan_award` (or `plan_award_from` over `offers()`) is the unchecked path: any member able to
write the award key or append a close can block or steer it there. Provenance is the declarer's decision, not the
crate's policy. Awards sign symmetrically (`Award::signed`, `verify_award`), because an award names a declarer too.

**A signature needs a fleet.** Each is made and checked as one kind of record in one fleet, whose id the node reads from its CA
certificate: `fleet_id()`. On a node without a `[tls]` identity the signing and checking verbs answer `NoFleet` and write
nothing; the unsigned path works there. An offer, an award or a close from another fleet does not verify, even under the same key.

**An offer answers one announcement.** Every record after the announcement carries its digest. An offer is a promise about one
text, so when the hub announces other terms, or the same terms with another deadline, the offers made on the earlier text do not count
and the drivers are asked again. That holds on the unchecked path too.

**What the hub keeps over a restart** is the `Announcement` that `announce_signed` returned, the `Close`, and the `Award` that
`commit_award` returned. `announce_again`, `reassert_close` and `award_again` put them back, and decide nothing new. A hub that announces the very same words gets
the standing announcement back, with its offers. A deadline worked out anew from the clock is not the same words; after an award, that is a
second job. Before it announces something else under the name, a hub that restarted puts its last announcement back, so that the new one is
dated after it.

**A caller holds its announcement.** The head `cn/{requirement}` is one key that any member can overwrite. So the checked readers
take the announcement you hold, and nothing written there hides an award. Where the present matters, in
`offer_signed` and `close`, the answer is `HeadDiffers`: the head differs from the one you hold. `announcement_since` then
gives you the declarer's later announcement if there is one, and refuses an older one put back.

**One handle for a declarer.** What a hub decided is held by its `ContractNet` and the clones of it. A second `ContractNet::new` for the same
name knows nothing of it, as after a restart.

**An award can be hidden, too.** On the plain path it lies at one key, `cn/{requirement}/award`, that any member can write over. A
member that also deletes the winner's offer leaves offers that name another driver. The hub does not choose again: it answers `AlreadyAwarded`
with the award it holds, and `award_again` puts that back. But a hub that restarted and did not keep its award would send a second
driver. **So where the work must not be done twice, commit with `commit_award_linearizable_verified`.** Its slot is decided once
for the fleet. It checks the award before it goes in: one that is unsigned, or about another announcement, is refused and does not
spend the name.

**When the hub's key changes.** The directory you pass may give several keys for one name. Give a key that was merely replaced beside the
new one, and what it signed still counts. Leave out one that was stolen: nothing it signed counts, and the hub signs the same announcement,
close and award again under the new key and puts them back. Every offer still answers, because a record is named without its signature.
Announcing the same words under the new key is not that: it makes another announcement. A replaced key keeps its full power while your
directory gives it, for new records too, so leave out one that may have leaked.

**What a verifying signature buys, precisely.** It proves the holder of that key made the record, as that kind of record, here.
Whether the key belongs to the participant it names is the identity layer's question: for a member, the
fleet CA's certificate says so ([09 · Security](09-security.md)); for any other key, whoever configured it. And nothing stops the forged offer being *written*; it stops
it being *awarded*. That is refusal at the decision point, not prevention at the medium, which is
the substrate's standing posture.

---

## Refusals are visible states, not retries

```rust
pub enum CommitmentRefusal {
    NotAnnounced,
    NoOffers,
    AlreadyAwarded(Box<Award>),   // the enum is #[non_exhaustive] (2.13.0): match with a `_` arm that fails closed
    Receipt(ReceiptError),
    AwardUnknown { ballots_tried },
    NotCommitted(String),
    Mandate(MandateRefusal),
    MandateNotTheAcceptors { holder, acceptor },
    Encoding(String),
    HeadDiffers { head, older },  // the head is not the announcement you hold
    AnnouncementUnproven,         // not signed by the declarer you name
    AwardAnswersAnotherAnnouncement(Box<Award>),
    AwardUnproven,                // not signed by the declarer you name: not put into the slot
    AwardNotWritten { standing }, // a reader would not find it
    NoFleet,                      // a key, or a check, on a node with no [tls] identity
    // … and the close's own refusals
}
```

Three worth reading closely:

- **`NoOffers`** — *nobody offered before the deadline.* That is a **visible state, not a retry**. An
  empty market is information about the market. *Before the deadline* means **named by the declarer's
  close**: at or after `deadline_ms` the declarer calls `close(requirement, key, now_ms)`, recording every offer
  it holds, and an award counts only those — no stamp an offerer writes decides it, and there is no award before
  a close (`NotClosed`).
- **`AlreadyAwarded`** returns the existing award. One requirement, one award; a second is refused
  and the first is **never overwritten**.
- **`AwardUnknown`** — the round reached no commit, so the award **may or may not** have committed
  elsewhere. Not *no award*. A retry resolves it as `AlreadyAwarded` or as a fresh commit. This is
  chapter 18's `DeliveryUnknown` rule, one layer up.

---

## Unknown is a first-class outcome here too

```rust
pub enum Outcome { Fulfilled, Failed(String), Unknown }
```

`Unknown` is *the participant cannot say* — a timeout, a lost acknowledgement. **The honest report.**
A contract net whose only outcomes were success and failure would force every participant to lie once
per ambiguous run.

---

## An unsigned record verifies as false

Anyone may assess, not only the declarer, and an assessment names its assessor. Verification returns
`false` for an unsigned assessment — **unproven, not forged**, and specifically not true-by-absence.
The same rule now holds for offers and awards; unsigned stays legal, because a single-tenant mesh
whose members are trusted equally has nothing to prove to itself, and what is never legal is reading
an unsigned record as proof.

That is the difference between "we have no proof this was assessed" and "this was assessed and the
proof failed", and a reader has to be able to tell them apart.

---

## The mandate join

The acceptor's own mandate is checked **before any write**. A stale holder's award is refused as
`Superseded { installed, presented }` — the resource has moved to a later epoch than the one the
mandate was minted under. See [21 · Mandates](21-mandates.md) for why that is not a conflict.

`MandateNotTheAcceptors` is separate: the mandate presented names somebody else as holder. Presenting
a valid mandate that is not yours is a different mistake from presenting your own expired one, and
the two refusals say so.

---

## Run it

```bash
cargo run -p mycelium-commitment --example redistribution_cn
```

[Share out six food pickups, and nobody hands out the work](../examples/redistribution-cn.md) shows this run step by
step, with its code and what it does not show. CI runs it on every change.

---

## Which coordination model?

| Model | Routes by | Reach for it when |
|---|---|---|
| **tuple space** (ch. 14) | position | work is uniform and a worker takes the next item |
| **blackboard** (ch. 14) | content | workers compete for facts matching a predicate |
| **contract net** (here) | negotiation | participants know their own cost or capacity and should say so |

The contract net costs a round trip and a deadline that the other two do not. Reach for it when the
offer carries information, and not merely to make a queue feel deliberate.

---

## What this does not establish

- **Not identity.** The companion does not mint participant identity, and `offers_verified` takes a
  **resolver** rather than reaching into the mesh precisely because a participant may be a person or
  a vehicle rather than a node. It checks a signature against a key you supply; where that key came
  from, and whether it really is that participant's, is the identity layer's question. Authority
  lives in the gateway's caller context and in mandates; the contract net records who said what, and
  now lets a declarer check that the saying was theirs.
- **Not which announcement is the latest, to a newcomer.** A member can put back an older one the declarer did sign, with the offers
  and the award made on it. Who holds the newer one refuses it; who never saw it cannot tell. A new name for each requirement
  leaves no older one to put back.
- **Not that an offer stays.** A member can delete an offer that a close names, and the award then goes to another.
- **Not, on the plain path, one award in all circumstances.** A member can write over an award and delete the winner's offer. A declarer
  that restarted without its award then gives the work to another. The linearizable path has no such case.
- **Not that a name can be awarded.** A member can take the consensus slot of a requirement first. Both paths then refuse, and say
  whose record stands there; announce under another name.
- **Not exactly-once effect.** The award is durable to the rung its receipt names. Making the *work*
  exactly-once is the destination's job — chapter 18's rung 4.
- **Not fairness.** `LowestParticipant` is deterministic, which is a different property from fair. It
  is the tuple space's primary-election rule, chosen so the award can be checked.

---

## Where to go next

| You want | Read |
|---|---|
| what the award's receipt actually proves | [18 · Contracts & receipts](18-contracts-and-receipts.md) |
| why the acceptor's mandate is checked first | [21 · Mandates](21-mandates.md) |
| the other two coordination models | [14 · Patterns & pitfalls](14-patterns-and-pitfalls.md) |
| the companion's own docs | [`mycelium-commitment`](../../mycelium-commitment/) |
