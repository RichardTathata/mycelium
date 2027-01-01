# mycelium-commitment

Somebody announces what is needed. Others offer to do it. One of them is chosen, does it, and says how it went. Nobody gives an order: an award only accepts what somebody has offered.

```bash
cargo run -p mycelium-commitment --example redistribution_cn
```

[Share out six food pickups, and nobody hands out the work](../docs/examples/redistribution-cn.md) shows this run as a
moving diagram, walks through its code, and says what it does not show.
[Share out work](../docs/develop/coordinating-work.md#offers) says when to use it, and when a queue or a board is better.

| Step | Call | Where it is kept |
|---|---|---|
| announce | `announce_signed` | `cn/{requirement}` |
| offer | `offer_signed` | `log/cn/{requirement}/offers` |
| close, at the deadline | `close` | `cn/{requirement}/closes` |
| choose | `plan_award_verified`, then `commit_award` | `cn/{requirement}/award` |
| say how it went | `report` | `log/cn/{requirement}/reports` |
| judge it | `assess` | `log/cn/{requirement}/assessments` |

- **One award for each requirement.** A second is refused. If two could choose at the same moment, use `commit_award_linearizable_verified`, which takes a vote.
- **Only an offer that the close names can be chosen.** What came later does not count, whatever date it carries.
- **Sign everything, and use the calls with `_verified`.** Any member can write into the shared state, also in another's name. Signing needs a node with `[tls]`.
- **Keep the announcement, the close and the award.** After a restart, `announce_again`, `reassert_close` and `award_again` put them back.
- **If the terms change, all have to offer again.** An offer answers one text.
- Nobody offers, or the chosen one is never heard of again: you see it, and decide. Nothing is given to somebody else by itself.

`commit_award_under_mandate` also checks that the chosen one has [the right](../docs/features/mandates.md) to accept.

## What this does not establish

- Who somebody is. You say which key belongs to which name.
- That the work is done only once. [The place where it takes effect](../docs/develop/what-an-answer-means.md#do-something-outside-once) has to see to that.
- That every offer stays. A member can delete one, and then another one is chosen.
- That it is fair. The lowest name is chosen, so that everybody can check it.
- What changes while the vote is running: if the right to accept is taken back in that moment, it is not noticed.

It is not an adapter for a runtime in the sense of [the adapter contract](../docs/reference/adapter-contract.md): it has no session, and nothing that could be cancelled.

[The contract net](../docs/features/contract-net.md) has every call, and [the signed bytes](../docs/reference/signatures.md#what-a-commitment-payload-holds) are described for other languages.
