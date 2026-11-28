## [2026-11-28] ingest | ER14: provider ranking is a total order; `ne` fails across types

R10-11 and R7-07 (`docs/plans/external-engineering-review-2026-11-26.md` §4, tier 2). `cmp_optional_capvalues`
(`src/agent/wiring.rs`) mapped `partial_cmp_cap`'s `None` to `Equal`. `None` covers a `NaN` and every cross-variant
pair, `Integer` against `Float` included, so the comparator was not transitive. The type's doc promised that an
incomparable value sorts to the end. `better_value`, the per-group best in `wiring_snapshot`, used the same rule.
`CapConstraint::Ne` was `value != expected`, so it matched any value of another type.

The durable rule: **a comparator handed to `sort_by` is a total order, built as (class, value) lexicographically.**
Never map a partial order's `None` to `Equal`. The classes are numbers (an `i64` against an `f64` compared exactly,
not through a cast), versions, text, booleans, then NaN. The direction reverses within a class only. A missing
attribute comes last. A ranking and a constraint are different questions. Constraints keep variant-strict typing,
and `wire-check`'s `type-cross constraint` already reads it that way. Only the ranking compares an integer with a
float.

§7's open question answered: the old comparator did not panic `sort_by` on 400 mixed values in either direction. It
returned them misordered.

Pages: none in the wiki. Outside it: `docs/features/capability-discovery.md`, `docs/reference/unit-file.md`, the rule
catalogue (`cap.match` rev 4, `.md` and `.json`, edited by hand to the generator's form), `docs/guide/deprecations.md`
§TBD-ER14, `CHANGELOG.md`.
