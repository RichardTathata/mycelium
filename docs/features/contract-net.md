# The contract net

## What it is

`mycelium-commitment` coordinates work by commitment, as five records on the public API. A declarer announces a
requirement with its terms and deadline; participants offer against it — a willingness, not yet an obligation; the
declarer closes the requirement at or after the deadline, naming every offer it holds, and awards it once, by a
deterministic lowest-participant rule over the offers the close names; the awardee reports what happened, or that it
does not know; and anyone may assess whether the requirement was met. An [award](../guide/00-concepts.md#award) is a
receipt-bearing write; a second award a node sees is refused rather than written over the first — between racing
declarers that holds only on the linearizable commit; and every record is signed when its author holds a key — an unsigned one verifies as `false`, never true by absence. Each is
signed as its own kind of record in the [signing envelope](signing-envelope.md) and for one fleet, so an offer's signature
verifies on no award, and a record made in one fleet is refused in another. Every other record answers **one announcement**, by its
digest: an offer is a promise about one text, and does not count when the terms change. No
component assigns another participant's obligation: an award only records an offer the participant made.

## When to use it, and when not

- **Use it when** work should go to whoever offers for it, under terms a declarer sets, and the record should show who
  committed to what and whether it was done — pickups offered by drivers and awarded by a hub.
- **Not when** the work should be pulled by whoever is ready ([tuple space](tuple-space.md)) or claimed by content
  ([blackboard](blackboard.md)); and not when you need a fair award — the rule is deterministic, which is a different
  property.

## Turn it on

This feature is turned on in code, from the `mycelium-commitment` crate.

- [`ContractNet::new`](../../mycelium-commitment/src/lib.rs) with the agent and this participant's name; then
  [`announce_signed`](../../mycelium-commitment/src/lib.rs), [`offer_signed`](../../mycelium-commitment/src/lib.rs),
  [`close`](../../mycelium-commitment/src/lib.rs) and [`award`](../../mycelium-commitment/src/lib.rs); the awardee
  [`report`](../../mycelium-commitment/src/lib.rs)s and anyone [`assess`](../../mycelium-commitment/src/lib.rs)es.
- **To sign or check, give the node a `[tls]` identity:** its CA certificate says which fleet the signature is for
  ([`fleet_id`](../../mycelium-commitment/src/lib.rs)). A key given on a node without one is refused, `NoFleet`, and nothing is
  written (`on_a_node_without_tls_a_key_is_refused_by_name_and_nothing_is_written`); unsigned records need none. Off the
  node, a record is checked with [`verify_award`](../../mycelium-commitment/src/lib.rs) and its three siblings, the fleet's id
  and the author's key; [the signed bytes](../reference/signatures.md#what-a-commitment-payload-holds) are the same in any language.
- **Hold the announcement you act on.** A participant reads it with
  [`announcement_of_verified`](../../mycelium-commitment/src/lib.rs), under the key of the declarer it names; the checked readers take
  the one you hold and do not read `cn/{requirement}` again, which any member can overwrite. When the head differs from the one
  you hold, `offer_signed` and `close` refuse by that name, and
  [`announcement_since`](../../mycelium-commitment/src/lib.rs) gives the declarer's later one, never an earlier one.
- **What a declarer keeps over a restart:** the `Announcement` it made, the `Close` and the `Award`. Put them back with
  [`announce_again`](../../mycelium-commitment/src/lib.rs), which writes nothing when it still stands,
  [`reassert_close`](../../mycelium-commitment/src/lib.rs) and [`award_again`](../../mycelium-commitment/src/lib.rs). A declarer that holds its
  award never chooses anew, though a member hid it (`a_hidden_award_is_put_back_and_never_chosen_anew`). Announcing the very same terms, criteria and deadline gives back the one that stands,
  so no offer is lost (`a_restarted_declarer_keeps_its_offers`); a deadline computed anew makes another announcement, whose offers
  must be made again (`a_changed_announcement_drops_the_offers_and_the_award_made_on_the_earlier_one`).
- Award on the checked path — [`plan_award_verified`](../../mycelium-commitment/src/lib.rs) over offers verified by a key
  resolver you supply — where a forged offer must not be a candidate.
- [`commit_award_linearizable_verified`](../../mycelium-commitment/src/lib.rs) **wherever work must not be done twice**, or two
  declarers may race: a consensus round on the award's slot, so exactly one commits, and only an award the declarer signed goes in
  (`an_unproven_award_does_not_reach_the_slot`). `commit_award_linearizable` is the same without the check; [`commit_award_under_mandate`](../../mycelium-commitment/src/lib.rs) checks the
  acceptor's [mandate](mandates.md) — the awarded participant's own, authorising `accept` at the requirement's
  installed epoch — before any write, then commits linearizably.
- `one_award_per_requirement_with_a_receipt_and_a_second_is_refused_not_overwritten`, in
  [`mycelium-commitment/src/lib.rs`](../../mycelium-commitment/src/lib.rs).

## See it work

The [example index](../../examples/README.md#the-capability-matrix) lists
[`redistribution_cn`](../../examples/README.md#the-capability-matrix): surplus-food pickups announced by a hub, offered
for by drivers, each awarded exactly once, reported, and assessed by a food-bank auditor who signs. CI runs it.

## What it guarantees, and what it does not

- No guarantee or rule id of its own: the award's durability is the rung its
  [durability receipt](durability-receipts.md) names, and no more.
- A linearizable award's slot (`cn/{requirement}/award`) is not an HTTP client's: a node's
  `GET /consensus/{slot}` does not read it and `POST /gateway/consensus/cross_group_propose` does not propose on
  it — both answer 403 `protected_slot`, whatever the token's scopes ([the gateway](http-gateway.md);
  `a_committed_award_is_not_read_or_proposed_through_the_slot_routes`). A member of the fleet still can, through
  the library: that is what the `_verified` path is for.
- **A signature verifies as one kind of record, of one fleet**
  (`a_signature_of_another_kind_fleet_or_form_does_not_verify`), by a key you supply.
- **A declarer whose key was replaced** keeps its records if the directory you supply gives both keys; one whose key was stolen signs them
  again (`a_declarer_whose_key_changed_signs_the_same_records_again`).
- **What a member can still do when every signature is checked**
  (`what_a_member_can_still_do_when_every_signature_is_checked`, in
  [`mycelium-commitment/src/lib.rs`](../../mycelium-commitment/src/lib.rs)): overwrite or delete the head, which stops new offers
  and closes until the declarer puts it back, and hides no award from a caller that holds the announcement; put back an older
  announcement the declarer signed, which deceives only a caller that never saw the newer one — a name used once has no
  older one; delete an offer a close names, which removes it from the candidates; overwrite or delete the award at its plain key, which
  a declarer that kept it puts back, and which leads one that restarted without it to give the work twice; and take the consensus slot
  first, which spends the name on both paths, by name.
- **Not built:** a single award between racing declarers on the plain path — two declarers racing `award` both commit
  and last-writer-wins keeps one; only the linearizable commit refuses the second; protection on the plain path from
  forgery — any member can append a close or write an award, and the unverified readers (`close_of`, `award_of`) can be
  steered by one; use the `_verified` path with the declarer's key pinned; when an offer was really made — the declarer's close decides
  which offers were in time, and `closed_at_ms` is its own claim; protection of the checked path from deletion — a
  member who deletes a named, signed offer removes it from the candidates; participant identity — a signature proves the
  key, not whose it is; exactly-once work, which is the destination's ([destination commit](destination-commit.md)).
- **Evidence:** the ledger row
  [a commitment's signature names its kind and its fleet](../operations/what-is-proven.md#commitment-signature-names-kind-fleet);
  `cargo run -p mycelium-commitment --example redistribution_cn` is its CI gate.

## Go deeper

- **Reference:** [what a commitment's signature covers](../reference/signatures.md#what-a-commitment-payload-holds).
- **Guide:** [24, commitments](../guide/24-commitments.md), including
  [§ What this does not establish](../guide/24-commitments.md#what-this-does-not-establish) and
  [§ Which coordination model?](../guide/24-commitments.md#which-coordination-model).
- **Runbook:** no runbook of its own.
- **Design:** [`plans/v3-contracts-axis.md`](../plans/v3-contracts-axis.md) §6.9 and §13.2.
- **Code:** [`mycelium-commitment/src/lib.rs`](../../mycelium-commitment/src/lib.rs).
