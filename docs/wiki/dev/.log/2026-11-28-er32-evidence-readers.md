## [2026-11-28] ingest | ER32: the evidence readers

R7-02, R7-08, R22 omitted provenance, R22 field equality. Entry points (`grep -rn "chain_rows\|record_of(\|fn compare\|attributable(" src mycelium-core/src`):
`closure::Corpus::{chain_rows, add_trace, add_journal}` (behind `chain`, `chain_json`, `closure`, `mycelium explain`),
`decision::{compare, attributable, explain, explain_json}` and `faults.rs`'s replay check (the one production caller of
`compare`, which reads `reproduces()` and `attributable`).

- **The join** reads `(operation_id, attempt_id)`; a record of the operation under another attempt is counted
  (`other_attempt`), not marked *reconstructed*. Rejected: joining a record with no attempt id to any attempt —
  "same attempt" cannot be shown, and the module's word is *reconstructed*, a claim.
- **The index** is the position in the file — what an operator needs to find the line.
- **The comparison** is on the tuple's fields (`canonical_fields`); `canonical` stays the display.
- **A third outcome, additive.** A record whose decision point dropped inputs (nothing sets `inputs_dropped` today)
  is `indeterminate`: a new boolean beside `attributable` and a new count, in `Divergence`, `Comparison` and
  `explain`'s JSON, so no existing value changes meaning except `attributable` itself, which no longer claims what it
  cannot show. `reproduces()` fails closed on it — the promisee assesses, and a divergence it cannot classify is not
  passed. Tests seen failing first: the four named in the deprecations entry.
