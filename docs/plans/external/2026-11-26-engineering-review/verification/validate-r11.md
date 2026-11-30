# Round 11 validation (13 tickets) — read against HEAD 542df4ae and tag v2.40.0

Method: code reading only. Nothing was built or run; the reviewer's scripts/tests were read, not executed.
"Holds at both" was checked by `git diff v2.40.0 HEAD` on the files concerned (blackboard/tuple-space `src/`
differ only by the CR12 config-literal rewrite in `lib.rs`; `lock_service.rs` only in its test helper;
`consensus.rs` changed heavily, so the two cited sites were re-read at the tag).
`gh issue list --search` for nine term sets returned no rows (empty output: either no match or no access —
not distinguished). Paths below are relative to `the repository`.

---

## 01 · Completed fact returns after failover — CONFIRMED (defect)

1. Verdict: CONFIRMED. Cause as stated is accurate.
2. Evidence: `mycelium-blackboard/src/lib.rs:673-695` (`sync_from`) iterates the primary's snapshot and only
   calls `store.post_with_id` for ids `mark_mirrored` admits; nothing removes a local fact absent from the
   snapshot. The returning mirror's store is rebuilt from its own WAL by `BoardStore::persistent`
   (`mycelium-blackboard/src/store.rs:98-110`), which restores fact 0 as available. The snapshot is live facts
   only (`rpc.rs:304-306`, `snapshot_live`). `become_primary` (`lib.rs:~479-511`) does no reconciliation. The
   ack that would have retired it was replicated only to secondaries resolvable at that moment
   (`replicate`, `lib.rs:~716-740`, fire-and-forget, two tries).
3. Holds at HEAD and v2.40.0 (no relevant diff).
4. Critique: priority High is defensible but softened by a stated limit: `docs/features/blackboard.md:52`
   "Not built: exactly-once processing — one claimer wins, but a re-queued claim can be processed again, so the
   effect should be idempotent". That sentence covers a re-queued *unacked* claim, not an *acked* fact coming
   back arbitrarily later, and the plan gates "acked claim does not resurrect on WAL replay"
   (`docs/plans/v2-wsg-g3-blackboard.md:91`), so the intent is clear. Reproduction is realistic (secondary
   restart with retained WAL, then primary loss); it uses only public API and an explicit `BoardRole::Secondary`.
   Acceptance criteria are reasonable; "reconcile deletions consistently with concurrent replication events" is
   the hard part (a snapshot racing a live Post must not delete the new fact) — the existing `MirrorIndex`
   (`lib.rs:267-298`) is the place.
5. Known? Not found in what-is-proven, the critique plan, or code comments. `MirrorIndex` handles the reverse
   race (snapshot resurrecting after a seen Ack) only for acks the mirror itself saw.
6. Sibling: the same hole without any restart — a lost `replicate` Ack (fire-and-forget, `lib.rs:~716-740`)
   leaves the fact on a live mirror forever, because re-sync is triggered only by `mirror_gap` (a WAL refusal,
   `lib.rs:436-443`), never by divergence; symmetric loss for a dropped Post. Tuple-space backfills from WAL
   records (`mycelium-tuple-space/src/lib.rs:899-962`, acks/completes included), so it is less exposed; whether
   a compacted primary WAL reproduces it there was not traced.

## 02 · Blackboard claims a fact with the wrong status — CONFIRMED (defect)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: `Predicate` stores one constraint per key in a `BTreeMap` (`mycelium-blackboard/src/lib.rs:89-91`);
   `eq` and `present` both `insert` (`lib.rs:100-109`), so the later call replaces the earlier.
   `build_predicate` applies `eq` then `present` (`mycelium-blackboard/src/http.rs:67-76`), so
   `eq={status:deferred}, present=[status]` degrades to "status present". The type's doc says "conjunctive …
   all constraints must hold" (`lib.rs:86-87`). The Python SDK passes both lists straight through
   (`mycelium-py/src/mycelium/blackboard.py:81-103`).
3. Holds at both.
4. Critique: real, and `claim` is destructive, so a wrong match consumes the wrong work. But the trigger is a
   redundant query shape (equality AND presence on the same key); the 94 disjoint-key probes all agreed. "High
   for predicate-based work" overstates it: Medium. Fix is two lines (presence must not downgrade an existing
   `Equals`); acceptance criteria are proportionate and conflict with nothing.
5. Known? No.
6. Sibling: in Rust, `Predicate::new().eq(k,a).eq(k,b)` silently keeps only `b` (a conjunction that should be
   unsatisfiable); the RPC decoder rebuilds through the same builders (`rpc.rs:97-100`). `CapFilter` uses the
   same one-constraint-per-key map (`src/capability.rs:75`), so the capability filter grammar the blackboard
   says it copies has the same last-wins shape — not traced to a reachable wrong match.

## 03 · Two accepted outputs share one retrievable slot — CONFIRMED (defect)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: `keyed_entries: HashMap<Arc<str>, (u64, Bytes, Instant)>`
   (`mycelium-tuple-space/src/store.rs:52`); `dispatch_keyed` does `g.keyed_entries.insert(key, …)` and
   `depth.fetch_add(1)` unconditionally (`store.rs:436-438`, and the timed-out-waiter branch `:430-432`). A
   second put under a live key overwrites the first entry while depth goes to 2; `take_by_key` decrements once
   (`:455-456`). Depth is therefore inflated by one per collision, permanently for the life of the process, and
   `put`/`put_keyed` refuse on that counter (`:233`, `:378`). The WAL logged both Puts (`:384-391`), so reopen
   resurrects the hidden item. `complete_keyed` goes through the same dispatch after it has already removed the
   input from in-flight and written the `Complete` record (`store.rs:562-579`).
3. Holds at both.
4. Critique: fair. No public doc states that a correlation key must be unique among outstanding items
   (`mycelium-tuple-space/src/lib.rs:1343-1347` says only "claimed only by a take_by_key with the same key");
   the only hint is an internal comment on the *waiter* map ("a correlation key is, by definition, unique",
   `store.rs:53-54`). The API returns `Ok(id)` for an item that cannot be claimed. Worse than the ticket says:
   the depth leak accumulates, so repeated collisions can wedge a stage at its watermark until restart. The
   documented use ("an invoice AND its matching purchase order") invites two producers using one key. High for
   keyed pipelines is fair; overall Medium-High. Their either/or acceptance (queue per key, or refuse before
   consuming the input) is sound.
5. Known? No.
6. Sibling: replication/replay path `put_with_id` (`store.rs:594-622`) routes keyed items through the same
   `dispatch_keyed`, so a mirror and a WAL replay with two live same-key records also keep one and leak depth;
   `keyed_waiters` has the mirrored documented behaviour for two waiters (`store.rs:470-471`).

## 04 · A promoted board reuses a completed fact ID — CONFIRMED (defect, narrow)

1. Verdict: CONFIRMED. Cause accurate.
2. Evidence: snapshot = live facts only (`mycelium-blackboard/src/rpc.rs:304-306`); `post_with_id` fences with
   `next_id.fetch_max(id + 1)` (`store.rs:170-171`), so a fresh mirror's allocator sits just past the highest
   *live* id. A single store fences past acked ids too (`store.rs:98-101`, `wal.rs:391`, `:488` "The highest
   fact id any record names, acked or live"), so the project's own intent is "an id is never reissued"; the
   promotion path alone falls short.
3. Holds at both.
4. Critique: the doc comment on `post_with_id` promises only "never re-issues a *live* id" (`store.rs:168-169`),
   so strictly the stated contract is kept — but it is inconsistent with the WAL's fence. Medium is fair, and
   there is an internal consequence the reviewer did not name (point 6). Reproduction is realistic (a mirror
   that joins after some facts completed). Fix is small: carry `next_id` in the snapshot response.
5. Known? No.
6. Sibling: `MirrorIndex::admit` refuses any id it remembers as acked (`lib.rs:278-280`, 100 000 remembered).
   With three nodes, a long-lived secondary that saw the old primary ack id 1 will refuse the mirrored Post of
   the *new* fact 1 issued by a freshly promoted primary — a silent mirror gap that surfaces as a lost fact at
   the next failover. Inferred from the code, not run. Tuple-space's `put_with_id` claims the stronger fence
   ("never re-issues an id that the old primary already assigned", `mycelium-tuple-space/src/store.rs:590-593`)
   and backfills from WAL records; not traced after compaction.

## 05 · A recovered worker retains its old site — CONFIRMED (defect, narrow trigger)

1. Verdict: CONFIRMED. Cause accurate.
2. Evidence: `advertise_locality` returns at once when `config.locality_path` is empty
   (`src/agent/lifecycle.rs:1185-1186`), called once at start (`:762`); restored store entries feed the cache
   (`prewarm_peer_localities`, `:1198-1211`, and the apply hook `mycelium-core/src/store.rs:811-820`). Shutdown
   retracts the key only when the *current* config has a locality (`lifecycle.rs:1407-1409`), so once stale it
   is never withdrawn, even by a later graceful stop. The key has no refresh interval, unlike a capability
   advertisement, so it does not age out.
3. Holds at both (the lifecycle diff since the tag does not touch locality).
4. Critique: over-prioritised. The trigger needs both an ungraceful stop (a graceful one tombstones the key) and
   a restart of the same node id with locality *removed* from its config; a move to another path overwrites
   correctly. The reproduction copies the snapshot and WAL before shutdown to simulate the crash, which is the
   project's own technique and legitimate. The project already classes this key as soft state:
   `docs/wiki/dev/owner-signed-records.md:236` lists `cap/{node}/locality/self` as "Bounded, not detected —
   biases forwarding peer order and locality ranking … the hard topology gate reads localities from signed
   votes, not this key". So `Strict(n)` in `resolve_with_locality` is advisory placement, not an enforced
   boundary, and any member could write this key anyway. Medium-Low, not High. Acceptance criteria are fine
   (a node deleting its own stale key is not a Layer-I guard); "before reporting the node ready" is slightly
   more than needed.
5. Known? The unsigned/soft status is tracked (above, and the critique plan line 480); the stale-after-crash
   case is not.
6. Sibling: any self-published record written at start only when configured and retracted only at graceful
   shutdown has the same shape; capability ads are protected by their refresh interval ("stale advertisements
   skipped by every reader", v2.40.0). Other such keys were not enumerated.

## 06 · Identical consensus retries report a different winner — CONFIRMED (docs contradict behaviour)

1. Verdict: CONFIRMED. Cause accurate.
2. Evidence: `superseded_by_live` exempts a same-digest live record only when a lease is configured
   (`src/consensus.rs:1967-1969`; comment `:1960-1962`: "the *same* value under a lease may be re-proposed …
   Any other live commitment supersedes us"); the check returns `Superseded` at `:1999-2005`. Cross-group has
   the same rule (`:3493-3495`). So the behaviour is deliberate in code, but the public text says otherwise:
   `ConsensusResult::Superseded` "decided for **another** value" (`consensus.rs:256-258`),
   `CommitError::Superseded` "A different value already holds the slot" (`mycelium-core/src/receipt.rs:435`),
   `ConsistencyError::Superseded` "decided for another value" (`src/agent/overlay_consistent.rs:14-15`), and
   the guide: "a different value proposed against it returns `Superseded`" (`docs/guide/04-consensus.md:464`),
   "Err(Superseded) means another caller's was" (`:743`).
3. Holds at both (tag: `consensus.rs:1935-1937`).
4. Critique: Medium is fair for the receipt API specifically, whose design exists to make a retry after a lost
   acknowledgement safe and which already separates `AlreadyCurrent` from `Superseded` at the KV rung
   (`mycelium-core/src/receipt.rs:154-160`, `docs/design/contracts-receipts.md:121`). The reproduction is a
   single in-memory node, but the short-circuit is local and node-count-independent. Caution on the fix: it must
   not make an identical re-proposal *succeed* on the raw path — `try_lock` on a held lock relies on
   `Superseded`, and the reviewer's own lock test asserts it. Their criterion (a distinct "already decided"
   outcome that claims no fresh quorum or durability) respects the ack-rung invariant.
5. Known? Not found in the critique plan or what-is-proven.
6. Sibling: `cross_propose_inner` (`consensus.rs:3493-3495`) and the gateway's 409 `"superseded"` body
   (`docs/guide/04-consensus.md:405`) carry the same label for an identical retry; `elect_leader*` not traced.

## 07 · A queued lock starts work after its time budget — CONFIRMED-BUT-BY-DESIGN (not a defect as framed)

1. Verdict: behaviour real; the contract the ticket assumes is not the documented one.
2. Evidence: `LockService::lock` (`src/agent/lock_service.rs:102-117`): on `Superseded` with time left it sleeps
   `backoff.min(remaining)` and then attempts again without re-reading the clock. The nap is deliberately capped
   to land the last attempt at the deadline. Doc (`:89-95`): "waiting up to `wait` for a current holder to
   release … or `Superseded` if `wait` elapses while still contended"; `wait` is "how long you are willing to
   queue for it". Nothing promises the critical section starts before the deadline, and the code comment notes
   each acquire "already spends ~1 s converging" (`:103`), so entry after `now + wait` is normal even uncontended.
3. Holds at both (only the test helper changed).
4. Critique: the reproduction is artificial — a paused Tokio clock advanced 100 ms past the deadline while the
   waiter is unpolled, then the holder released before the waiter runs. In real time that is a task starved for
   100 ms exactly at its deadline. More importantly the proposed fix is harmful: checking the deadline after
   the nap means a waiter whose nap was capped to the deadline never makes its final attempt, so any
   `wait` shorter than the 200 ms first backoff would try once, sleep, and give up — `lock(wait=100ms)` becomes
   `try_lock` plus a delay. A "too late to start" budget belongs in the caller (check inside the closure) or in
   the lease/fencing token, which the module doc already directs. Severity None/Low: at most a doc sentence
   saying the final attempt begins at the deadline.
5. Known? No.
6. Sibling: n/a.

## 08 · Cross-group timeouts misstate the vote requirement — CONFIRMED (diagnostic only)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: `cross_propose_inner` ends with `quorum_required: groups.len()` (`src/consensus.rs:3736`), and the
   early paths use `groups.len()` (`:3476`) or `0` (`:3462`, `:3718`). The field's doc: "Quorum size that was
   required … Compare to `votes_last_ballot`" (`consensus.rs:251-254`), and `votes_last_ballot` for cross is
   "the sum of the last attempt's accepts across the groups" (`:248-249`) — so a vote sum is being compared with
   a group count. `docs/operations/diagnostics.md:237` and `docs/guide/04-consensus.md:658` present the triple
   as comparable.
3. Holds at both (tag: `consensus.rs:3638`).
4. Critique: accurate, but it affects only a diagnostic on a result that is already a timeout; enforcement is
   untouched (the reviewer says so). The doc already steers the cause to the `reason` metric label. Low, not
   Medium. The roster was built by copying membership keys into one node's KV — artificial but irrelevant to
   the finding. Per-group requirements would be an additive API change to a public enum; documenting the
   aggregate is the cheap fix.
5. Known? No.
6. Sibling: `withheld_timeout(slot, 0, groups.len())` (`consensus.rs:3476`) and `ballots_exhausted(slot, …, 0)`
   (`:3718`) report yet other meanings for the same field on the cross path.

## 09 · A failed connection is shown as established — CONFIRMED (naming/doc overstatement)

1. Verdict: CONFIRMED as described; cause accurate.
2. Evidence: `connected_peers` returns every key of `peer_writers` (`src/agent/topology.rs:26-28`);
   `get_or_spawn_writer` installs the entry before any dial (`mycelium-core/src/writer.rs:346-370`), and writers
   connect lazily and retry in backoff; `cached_connections` counts entries whose task is live
   (`src/agent/introspect.rs:189-192`). The doc says "currently holds a **connection** to … a foreign node here
   is one bytes actually flowed to" (`topology.rs:21-25`), which is false for a peer that never accepted.
3. Holds at both.
4. Critique: Low, not Medium. The accessor exists for the federation non-merger gate, where over-inclusion is
   the conservative direction; the doc calls `peers()` advisory and nothing in the library treats
   `connected_peers()` as readiness. The reproduction calls `connect_peer` in a loop on a non-member address,
   which is an operator pinning a dead endpoint. A writer-state enum (connected / dialing / backoff) is a
   reasonable request; "define the count and list consistently" is already true (both are the writer table).
5. Known? No.
6. Sibling: the `mycelium_…` gauge that "mirrors `/stats` `cached_connections`" (`mycelium-core/src/writer.rs:462`)
   and the gateway `/stats` field inherit the same meaning.

## 10 · A direct handoff counts an item twice — CONFIRMED (defect)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: producer side increments `take_total` on a hot hand-off — `put` `store.rs:252-255`, `put_keyed`
   `:395-398`, `complete` `:546-549`, `complete_keyed` `:580-583`, `put_with_id` `:615-618`; the woken consumer
   increments again — `take` `:346` (and `:358`), `take_by_key` `:477` (and `:485`). `admission` exposes it as
   `taken` (`:730`; doc "Items handed to a worker by `take`", `mycelium-tuple-space/src/lib.rs:278-279`).
   The in-crate probe `metrics_accounting_identity` (`store.rs:2727-2775`) never parks a successful taker, so
   it pins 8/8 only for buffered delivery and missed this.
3. Holds at both.
4. Critique: fair at Medium-Low. Counters only, but `taken` is the service-objective figure (admitted vs
   rejected vs taken) and is exported to KV (`lib.rs:590`), and parked workers are the normal steady state of a
   pull pipeline, so the figure is wrong most of the time under light load. One-line fix (drop one side).
5. Known? No.
6. Sibling: all five producer paths listed above; the reviewer covered put/put_keyed and named the completes;
   `put_with_id` (mirror/replay) is the one not named.

## 11 · Stage depth omits waiting keyed workers — CONFIRMED-BUT-BY-DESIGN (as documented; arguably a gap)

1. Verdict: behaviour real; matches the literal doc.
2. Evidence: `take_by_key` registers in `keyed_waiters` without touching `waiters_count` (`store.rs:468-472`);
   `depth` reads only `waiters_count` (`:696`). Internal doc: "Strict mirror of `waiters.len()`" — the FIFO
   deque (`store.rs:67-74`). Public doc: "Workers parked on `take`" (`mycelium-tuple-space/src/lib.rs:260-262`),
   i.e. not `take_by_key`.
3. Holds at both.
4. Critique: Low. The field does what it says; a reader who assumes it covers keyed waiters is misled, and the
   keyed *entries* do count toward `depth` (`store.rs:51`), so the asymmetry is worth a doc line or a second
   field. Nothing in the library schedules on `waiters`. The test polls futures by hand to park them, which is
   fine. The acceptance criterion's second option ("expose and document them explicitly") is the right size.
5. Known? No.
6. Sibling: the KV-exported `…/waiters` (`lib.rs:587`) and the gateway depth route (`http.rs:267`) carry the
   same FIFO-only number.

## 12 · Example worker loses completion after a write failure — CONFIRMED (example defect)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: `examples/fluid_pipeline/worker/worker.py:133-136` — `await ts.ack(item_id)` then
   `agent.set("pipeline/done/…")`; the handler at `:139-142` logs "item re-queues" and its comment claims "No
   ack: the in-flight deadline re-queues the item automatically", which is untrue once the ack has succeeded.
3. Holds at both (no diff under `examples/fluid_pipeline`).
4. Critique: valid and cheap to fix (swap the two lines; the marker is idempotent). It also contradicts the
   project's own stated discipline — commit the effect before `ack`/`complete`
   (`docs/design/contracts-receipts.md:263`). The fault was injected by making the first `set` raise, which is
   a fair model of a gateway blip. It is a demo, so Low; "Medium · example" is acceptable if examples are held
   to teach the right pattern.
5. Known? No.
6. Sibling: the push-mode path in the same file writes its stage marker at `worker.py:182`; its ordering
   relative to its acknowledgement was not traced.

## 13 · Example seeder declares a second run complete too early — CONFIRMED (example limitation)

1. Verdict: CONFIRMED. Cause exact.
2. Evidence: `examples/fluid_pipeline/coordinator/coordinator.py:163` and `:181` count every key under
   `pipeline/done/`; article ids are positional (`article-{n:04d}`, `:102`), so a second run reuses them.
3. Holds at both.
4. Critique: Low. The example is a one-shot demo and its CI smoke runs "each mode with fresh nodes per phase"
   (`examples/fluid_pipeline/README.md:174`), so a second run against a retained gateway is outside its stated
   use — though nothing warns against it. A run id in the key prefix is a small fix; the acceptance criteria
   ask for more test matrix than a demo warrants.
5. Known? No.
6. Sibling: push mode uses the same global count (`coordinator.py:267`, `:285`).

---

## Not verified

- No test was run, so the specific numbers in the evidence logs (IDs returned, 81/98 wrong lists, three
  takes for two claims) are consistent with the code but not independently reproduced.
- Ticket 04's three-node consequence (a long-lived mirror refusing a reused id) and ticket 01's lost-replicate
  sibling are inferences from the code.
- Whether tuple-space has the 01/04 analogues after WAL compaction was not traced.
- GitHub issue search returned empty output for every query; "not tracked" rests on that plus greps of
  `docs/plans/external-critique-2026-11-12.md`, `docs/operations/what-is-proven.md` and the feature pages.
