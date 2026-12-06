## [2026-12-06] ingest | #920: the shadow-door tests failed when a CI runner's disk stalled

**`in_shadow_every_door_admits_and_counts_what_it_would_hold`** and **`in_shadow_a_door_admits_what_a_default_deny_evaluator_refuses`**
(`tests/exposure_doors.rs`) failed together on PR #918, whose change could not reach them, with `evidence_not_recorded`.
The harness opened its evidence journal `Strict`; an append not acknowledged in 5 s is refused under `Strict`, on the
shadow rung too (documented). The job's journal-writing binaries ran 3–15× slower than in passing runs. Not a harness
race (distinct directories, per-path OS locks, ports from one in-process counter) and not a production defect.

Fail-first: a 6 s stall planted in the journal writer before the fifth record failed both shadow tests and the enforcing
`every_door_holds…`; with the harness on `Lenient` and `Node::records` behind a barrier append, all eleven pass with
the plant in. The `Strict`-in-shadow refusal is pinned by a new unit test on a stalled journal. Page:
[testing](../testing.md) § "A `Strict` evidence journal makes a test's verdict depend on the disk".
