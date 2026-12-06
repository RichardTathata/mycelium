## [2026-12-06] ingest | #920: the shadow-door tests failed when a CI runner's disk stalled

**`in_shadow_every_door_admits_and_counts_what_it_would_hold`** and **`in_shadow_a_door_admits_what_a_default_deny_evaluator_refuses`**
(`tests/exposure_doors.rs`, multi-thread) failed together with `evidence_not_recorded` on PR #918, whose change could
not reach them. The harness opened its evidence journal `Strict`. Under `Strict`, an append not acknowledged within
5 s is refused, on the shadow rung too (this is documented). The job hit a general I/O stall: `declaration_schema`
took 1.50 s against 0.02 s, and `causal_closure` 6.11 s against 2.03 s. This was not a harness race (distinct
directories, per-path OS locks, ports from one in-process counter) and not a production defect.

Fail-first: a 6 s stall planted in the journal writer before the fifth record failed both shadow tests and the
enforcing `every_door_holds…`. With the harness on `Lenient`, all eleven pass with the plant in. `Node::records`'
barrier rests on the journal writer's ordering; the plant does not exercise it. A new unit test on a stalled journal
pins the `Strict` refusal on the shadow rung. The other multi-thread tests with a real-disk `Strict` journal are #926.
Page: [testing](../testing.md) § "A `Strict` evidence journal makes a test's verdict depend on the disk".
