# mycelium-commitment — the contract net, as five records

The third of Mycelium's three coordination models, beside the tuple space's competitive `take`
(`mycelium-tuple-space`) and the blackboard's shared facts (`mycelium-blackboard`): **commitment** —
declare, offer, accept, fulfil, assess. A composition, not a subsystem (`docs/plans/v3-contracts-axis.md`
§6.9, §13.2): each record has a mechanism the substrate already has, and there is no planner and no
component that assigns another participant's obligation.

| Record | Mechanism | Where |
|---|---|---|
| announce | KV head, declarer-owned, signed | `cn/{requirement}` |
| offer | `append` | `log/cn/{requirement}/offers` |
| award | lowest-participant rule; written with `set_with_receipt` | `cn/{requirement}/award` |
| report | `append`, signed; outcome or *unknown*, never silence | `log/cn/{requirement}/reports` |
| assess | `append`, signed; the declarer is not the only assessor | `log/cn/{requirement}/assessments` |

**Rules.** One award per requirement — a second is *refused*, never written over the first. A requirement
with no offers is a visible state, not a retry loop. An awardee that vanishes leaves an award with no
report, reported as such; re-announcement is the declarer's decision, never automatic reassignment. An
unsigned record is unproven: `verify_assessment` / `verify_offer` / `verify_award` say `false` for one,
never true-by-absence.

**No component assigns another participant's obligation — and since 2026-09-23 that rule has a
mechanism.** An offer names its participant in a field, so anyone able to append could post an offer
naming somebody else and the deterministic rule would award them work they never offered. Sign offers
(`offer_signed`) and award from `offers_verified(&announcement, resolve)`, where an offer signed by its
forger fails because the key checked is the *named participant's*. Unsigned stays legal
(`offers()` + `plan_award`) — provenance is the declarer's decision, not this crate's policy.

**A signature is for one kind of record, one fleet and one announcement.** All six records are signed in Mycelium's
[signing envelope](../docs/reference/signatures.md#what-a-commitment-payload-holds). Signing and checking therefore need a node
with a `[tls]` identity (`fleet_id()`); on one without, a key is refused as `NoFleet` and nothing is written.
Every record after the announcement carries its digest: change the terms or the deadline, and the offers must be made again.

**Keep over a restart** the `Announcement` that `announce_signed` returned, the `Close` and the `Award`; `announce_again(&kept)`,
`reassert_close(&kept, &close)` and `award_again(&award)` put them back. A declarer that restarts without its award can be led to give the
work twice; where that must not happen, use `commit_award_linearizable_verified`. The checked readers take the announcement you hold, not the head, which any member can
overwrite; a participant gets one with `announcement_of_verified`.

**The declarer closes; an award counts only what the close names (post-360 row H, 2026-10-12).** No stamp an offerer
writes decides lateness — not `offered_at_ms`, and not the HLC in its log key, which any member can write. At or after
the deadline on its own clock the declarer calls `close(&announcement, key, now_ms)`, appending a record of every offer
its node holds to `cn/{requirement}/closes`; an award is refused `NotClosed` before that. Sign the close: the checked
path takes the earliest close (by its signed `closed_at_ms`) your key signed, so a forged one cannot pre-empt it. Keep
the `Close` that `close` returns: an overwritten close is recovered by re-asserting it — `close` again on the same
handle, or `reassert_close(&announcement, &close)` after a restart — which re-appends the same decision and never admits a later
offer. Offers, reports and assessments are read only for their own requirement.
`award_of_verified(&announcement, declarer, resolve)` checks the declarer *you* name, and `plan_award_verified` is the
checked path; on the unverified path any member that can write the award slot can block an award. The checked path is
not unsteerable either: a close names offers by log position and hash, and the award re-reads them from the stream — so a member who deletes or rewrites another participant's named offer removes it from the candidates, and the award does not show it (the close and `close_sha256` are untouched). **Follow-up, not built:** carry each named offer's signed bytes inside the close and award from that copy.

Built entirely on Mycelium's public API (`default-features = false`).

## Run the example

```bash
cargo run -p mycelium-commitment --example redistribution_cn
```

The surplus-food redistribution workload the tuple-space and blackboard examples also run: a hub
announces six pickups, three drivers offer on what they can reach (one pickup contested), each pickup
is awarded once with a receipt, a second award is refused, every awardee reports against its award's
operation, and a food-bank auditor — not the hub — signs the assessments. Exits 0 with
`All assertions passed`.

## Two declarers (CN2)

`award` is for one declarer per requirement: between its plan and its commit another declarer may commit,
and LWW keeps one silently — the crate's tests show it. Where two may race, use `award_linearizable`
(or `plan_award` + `commit_award_linearizable`): the award goes through a consensus round on
`cn/{requirement}/award`, exactly one commits, the other gets `AlreadyAwarded` **with the committed
award**, and a round with no commit is `AwardUnknown` — a retry resolves it. Every reader sees the one
award through `award_of`.

## Under a mandate (CN3)

`commit_award_under_mandate(award, &acceptor_mandate, &authority, now_ms)`: the mandate must be the
acceptor's own, and the requirement's `ResourceAuthority` (`docs/design/scoped-mandates.md`) must authorize
`accept` for it now. A stale holder — a mandate minted under an epoch the resource has moved past — is
refused as `Superseded { installed, presented }` **before any write**; a passing check commits
linearizably. A deployment without mandates uses `commit_award_linearizable` — a check not called, never one
faked.

## What this does not establish

Replaying an award under `mycelium-sim` **does** work since the scheduler seam (v2.9.0):
`a_whole_node_recording_of_a_linearizable_award_replays_under_the_scheduler_seam` asserts the replay
succeeds and that only the disarmed plant diverges (an earlier version of this line said the opposite).
A mandate revoked
*during* the award's round is not caught by the check, which runs before it. A newcomer cannot tell an older signed announcement put back from the newest: a name used once has no older one. Participants are named, not
authenticated, here: authority lives in the gateway's caller context and in mandates, not in this crate.

Also stated for the adapter contract ([the table](../docs/reference/adapter-contract.md)): this crate is not a
runtime adapter — an offer or an award is a signed record over the KV, and it carries no session, no cancellation
and no causal fields of its own.
