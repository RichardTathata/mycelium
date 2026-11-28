## [2026-11-28] ingest | ER29: a predicate's constraints on one key, and an identical consensus re-proposal

**R11-02 (the blackboard predicate).** `Predicate` held `BTreeMap<String, AttrMatch>`, one constraint per key, so
`eq(k, v).present(k)` became `present(k)`. It now holds the constraints of a key normalised (`eq` subsumes `present`,
an `eq` once each); `matches` requires them all. Entry points (`grep -rn "\.attrs\b\|Predicate::new\|\.eq(\|\.present(" mycelium-blackboard/src`):
the builder, `matches`, `len`, the RPC encoder and decoder (`rpc.rs`, one entry per constraint, the decoder building
through the same builder) and the HTTP routes' `build_predicate` (through the builder). Test:
`store::tests::constraints_on_one_key_must_all_hold`, seen failing first.
