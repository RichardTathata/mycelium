## [2026-11-29] ingest | The collector's minute pass yields; the CI soak's bound-1 flake root-caused

**The flake.** `agent::call_soak_tests::a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` failed
bound 1 (revocation → confirmed stop, against *F* = 2 s) in 4 CI runs of about 9 on 2026-11-29, on PRs that do not touch
the path: the revocation signed within 12 ms of the cancel, the provider confirming within 15 ms of being asked, the
asking itself 2.1–3.2 s late. Transport drops 0; no checkpoint refused, stale or missing. Every failing batch fell 66–70 s
into the soak — the gateway's collector's first minute pass on a runner slow enough (≈118 s for 10³ calls) for it to
land mid-soak, with the calls of the first 30 s past their floor.

**The mechanism.** `call_issuer::collect` verifies each own `call/` record (twice for those it deletes) and signs a
tombstone for each delete (`kv_delete` → `make_kv_wire_msg`): about 0.8 ms a record in a debug build on an M2 Max
(4 236 records in 3.4 s, probed). The collector task ran it with no await, so its worker was held for the whole pass,
and a task queued behind it on that worker waited — not stolen by the idle workers. Probed on the soak at 6 000 calls (so
a pass falls in it): ten forwards sent 2.7 s into a 3.4 s pass reached the provider's `rpc_rx` **2 ms after the pass
ended**, their 500 ms re-sends stuck with them; with the yield, every forward sent during the pass was received within
~30 ms. This is not O13's queue order (those are delayed behind gossip, not behind a pass), and not the WAL (no
`[persistence]` in the CI soak).

**The fix.** `collect` is async and yields every `COLLECT_PER_YIELD` (64) terms, and grants. Structural test on a
current-thread runtime: `a_collection_pass_yields_to_the_runtime_while_it_deletes_a_backlog` (a task spawned as the
pass begins must run with records still in the KV; unfixed it ran with 0 of 400 left). Siblings not changed: the
re-assertion's lagged path (`start_reassertion`: every held term re-signed with no yield, reached when more than
`REASSERT_QUEUE` (4 096) writes under its own `call/…/checkpoint` keys queue between its wakes) and its drain of up to
4 096 queued keys, each re-signing a held term; `ExecutionAuthority::sweep`'s reclaim (measured at 89 ms, lock-order row 43).
