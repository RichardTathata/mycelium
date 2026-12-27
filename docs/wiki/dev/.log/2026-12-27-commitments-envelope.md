## [2026-12-27] ingest | the contract net's records signed in the signing envelope

- Offer, close, award and assessment are `commitment/{offer,close,award,assessment}` in the node's fleet (`mycelium-commitment`).
  Behaviour and upgrade: `deprecations.md` §284. Pages: [commitment](../companions/commitment.md), [security](../security.md),
  [owner-signed-records](../owner-signed-records.md), the three `cn/` rows.
- **The crate now needs `tls`** to compile and a `[tls]` node to sign: a fleet scope has no meaning without one. `offer_signed`
  answered `None` for an unknown requirement; with a second reason to refuse it returns a `Result`, so a key on a node of no
  fleet cannot end as an unsigned offer.
- **Writing down what remains found one thing the pages did not say:** the announcement head is unsigned and the declarer's close
  binds it, so a member can have the declarer sign rewritten terms. The re-used name was known for offers; it holds for awards too.
- A test that forged a close as raw JSON with `"signature": []` would have stopped testing anything: that no longer decodes. The
  member was removed from each.
