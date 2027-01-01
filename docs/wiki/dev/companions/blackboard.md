# mycelium-blackboard — content-routed shared working memory

↑ [companions](companions.md) · sibling: [tuple-space](tuple-space.md)

The content-routed sibling of the tuple space: routes by a **predicate over fact
attributes** where the tuple space routes by lane position. WS-G G3, PRs #95–#100. Design:
`docs/plans/v2-wsg-g3-blackboard.md`.

- **The one new primitive is `claim(predicate)`** — competitive destructive
  claim-by-predicate (Linda's `in`): exactly one agent wins; **non-blocking** (loser gets
  `None`, no parked waiters — unlike the tuple space's blocking `take`). `read` (`rd`) is
  shared; `ack` is the terminal, and a second one is `NotFound`; `release`/deadline re-queue gives
  at-least-once.
- **Predicate language** = the capability attribute-filter grammar (equality + presence),
  not unification.
- **On the [item ledger](item-ledger.md)** (2027-01-01), as the [tuple space](tuple-space.md): the store, its log, the [roles](item-ledger-roles.md), the
  [driver](item-ledger-driver.md) and the way of a call to the primary (`caller.rs`) are the ledger's. The board's own is `facts.rs`, `rpc.rs`, `http.rs`.
- **A fact stays at hop 0 for life**, so its id alone names it, and two primaries can never have two results of one. What the ledger calls a conflict takes a copied machine here.
- **No lanes.** A claim is `Store::lease_first`: one hold of the store's lock finds the first match that nobody has and leases it. `read` is
  `Store::waiting_where`. The predicate runs under that lock, and is pure.
- **An ack shows a claim** (`ClaimId`). The store cannot tell a claimer whose claim lapsed from a reader who never claimed, and refusing both would do the work twice after every
  late ack, and after every death of a primary. So the claim's answer carries what the ack must show. 2.x refused an ack only while nobody had the fact: a reader
  could ack what another had claimed.
- **No lock but one for the claims** (`Facts::claims`): their numbers, so that a late release does not free the fact from who has it now, and the facts posted here that nobody has
  claimed, whose ack can only be made up. The numbers begin at random: two lives that both began at 1 took each other's claims for their own.
- **Gates:** `cargo test -p mycelium-blackboard --features gateway` (+ clippy); `microgrid`
  example + CI smoke; cross-node `tests/board_failover.rs`; gateway `POST /gateway/bb/*` +
  `GET /gateway/bb/depth`; py/ts SDKs.
