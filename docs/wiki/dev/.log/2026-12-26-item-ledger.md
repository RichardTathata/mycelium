## [2026-12-26] ingest | the item ledger: ids, one value for each item, bounded pages

- `src/item_ledger/`, a public module that neither companion uses yet. Page: [item-ledger](../companions/item-ledger.md), new,
  linked from [companions](../companions/companions.md).
- **An id in two fields took 32 bytes in every map** (`u128` aligns to 16): packed into one number, a tuple item went from
  256 to 197 bytes. An estimate made on a stand-in entry had said 93. Measure the real type.
- **Copying a file back after a planted fault keeps its old time**, so cargo runs the planted build again: touch it.
- **`BTreeMap::range` panics on a backward range**, and a page's ends come from another node: one malformed question would have
  stopped a primary's handler. Reading the code as an attacker found it, not the plants; a test now sends 20,000 malformed
  questions and answers.
- **A test of two stores at rest passed 20,000 pairs while the pass was wrong.** The review moved one side between two steps
  of a pass and found that a wanted item which had moved on was not sent. The protocol's model had the same blind spot: its
  copy was one step. Both now work between the steps.
- **A bound on entries is no bound on work** where entries may overlap.
- Two of the first 43 planted faults were first caught by nothing: one check looked at a single direction of a pass, and one bound was
  asserted on answers and not on what is sent back.
- **A store that restarts empty during a pass was missed by the code though the model had the rule** (5 of 10 items, pass
  over). The model's rule had been put down for a later PR; a promise of a type belongs with the type.
- **`#[non_exhaustive]` without a constructor** made pages that no companion could decode. Only a test outside the crate sees that.
- `Pass::is_over` is enough to say that a store has compared; `ended` (nothing moved) may never come under steady writes.
