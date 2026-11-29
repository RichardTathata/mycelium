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
pass begins must run with records still in the KV; unfixed it ran with 0 of 400 left).

**The sibling, fixed in its own commit:** the re-assertion (`start_reassertion`) signs a checkpoint for each term it
re-reads, with no yield. Its normal drain handles up to `REASSERT_QUEUE` (4 096) keys a wake, and the fallback, taken
when that queue overflowed, walks every held call. Both now yield every `COLLECT_PER_YIELD` terms. Two structural
tests on a current-thread runtime cover them: `the_reassertion_yields_to_the_runtime_while_it_drains_its_queue` and
`…_when_it_falls_back_to_every_held_call`. Without the yields both failed, the other task running only after all
200 re-assertions. With only the drain's yield, the fallback test still failed, so it reaches the fallback. **A known
limit, not changed:** `ExecutionAuthority::sweep` reclaims expired `call:` windows synchronously, in holds of
lock-order row 43 with no yield between them. It was measured at 89 ms at the caps.

**Beside #838 (open: the cancel-forward on the control lane).** On main the forward still rides the data path. The
lane gives it its own connection, writer and reader, which removes waits on the connection (O13's queue order). It
does not stop a long synchronous pass holding a runtime worker, which delays any task queued on that worker,
whichever connection it writes to. The probe did not establish which task was held behind the pass, so whether the
lane alone would have avoided these four failures is open. The yield removes the cause either way, and the two
changes are independent. #838 does not touch `call_issuer::collect`.

**The carrier flake (`lib_tests::a_carrier_with_the_switch_off_carries_as_before_whatever_the_members_record`,
CI 2026-11-29, ballot 2 `Timeout { ballots_tried: 1, votes_last_ballot: 0 }`): not this family.** Each test has its
own runtime and no collector runs in it. It was reproduced twice locally, in about 250 runs of the six carrier
tests, three processes at once beside other builds, and both times at a one-ballot step. One failure was ballot 1:
no promise quorum, N1 holding nothing. The other was ballot 2, after 30.1 s: N2 **held the acceptance (2, v0)**, but
its vote was not counted at N0, and the ballot key was 2 at both. Frames dropped and signals dropped were 0 on every
node, and no slot was withheld. One candidate fits the second failure: the receiver's load-shed of Group-scope
signals (`connection.rs`: admitted with probability 1 − max(handler fill, outbound shard fill), and not counted
anywhere). A consensus vote and a prepare are Group-scope, they are sent once per ballot, and their relayed copy is
then eaten by the seen-set. A probe on that shed saw 0 sheds in 168 later runs, none of which failed, so it is **not
confirmed**. The helper's failure messages now print the elapsed time, both nodes' acceptor state, withheld slots,
the ballot key and every node's drop counters, so the next CI failure can tell the candidates apart.
