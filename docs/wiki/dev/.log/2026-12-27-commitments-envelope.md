## [2026-12-27] ingest | the contract net's records signed in the signing envelope

- The records are `commitment/{announcement,offer,close,award,report,assessment}` in the node's fleet (`mycelium-commitment`).
  Behaviour and upgrade: `deprecations.md` §284. Pages: [commitment](../companions/commitment.md), [security](../security.md),
  [owner-signed-records](../owner-signed-records.md), the three `cn/` rows.
- **The crate now needs `tls`** to compile and a `[tls]` node to sign: a fleet scope has no meaning without one. `offer_signed`
  answered `None` for an unknown requirement; with a second reason to refuse it returns a `Result`, so a key on a node of no
  fleet cannot end as an unsigned offer.
- **Writing down what remained found one thing the pages did not say:** the head was unsigned and the declarer's close bound it, so a
  member could have the declarer sign rewritten terms. That is what led to the second commit.
- A test that forged a close as raw JSON with `"signature": []` would have stopped testing anything: that no longer decodes. The
  member was removed from each.
- **Second commit, the same day:** the announcement and the report signed too, and every record bound to one announcement. The first commit
  had pinned the opposite as a limit; the test turned over. A reader that takes a record back from a key anybody writes can be blinded by
  one write, so the checked readers take the record the caller holds. `WIRE_DIGEST` moved: two more domains have vectors.
