## [2026-11-28] ingest | ER29: a predicate's constraints on one key, and an identical consensus re-proposal

**R11-02 (the blackboard predicate).** `Predicate` held `BTreeMap<String, AttrMatch>`, one constraint per key, so
`eq(k, v).present(k)` became `present(k)`. It now holds the constraints of a key normalised (`eq` subsumes `present`,
an `eq` once each); `matches` requires them all. Entry points (`grep -rn "\.attrs\b\|Predicate::new\|\.eq(\|\.present(" mycelium-blackboard/src`):
the builder, `matches`, `len`, the RPC encoder and decoder (`rpc.rs`, one entry per constraint, the decoder building
through the same builder) and the HTTP routes' `build_predicate` (through the builder). Test:
`store::tests::constraints_on_one_key_must_all_hold`, seen failing first.

**R11-06 (an identical re-proposal).** The live-decision checks in `ConsensusEngine::propose` (three, one per ballot
phase) and `cross_propose` (two) returned `Superseded` whenever a live decision stood and no lease renewal applied, the
proposal's own value included. They now go through `live_decision_refusal`, which answers `AlreadyDecided` when the
live decision's digest is the caller's value's. Rejected: answering `Committed` — `try_lock` on a held lock relies on
the refusal, and no ballot ran, so no commit or durability can be claimed. Every reader of `ConsensusResult::Superseded`
(`grep -rn "ConsensusResult::Superseded" src mycelium-*/src`): `consensus_handle.rs` (the receipt mapping,
`consistent_set`, `distributed_lock`/`try_lock`, `elect_leader`), `electorate.rs` (genesis declaration),
`fleet_history.rs` (seat claim), `migration.rs` (carry — cannot receive it), `http/overlay.rs` (two routes) — each
reads `AlreadyDecided` as it reads `Superseded`; `own_or_superseded` passes it through. The companions match through
`CommitError`/`ConsistencyError`, which did not change. The pin "even the same value is Superseded"
(`consensus_handle::tests`) moved in the open.
