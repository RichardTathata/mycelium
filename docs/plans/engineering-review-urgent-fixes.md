# The engineering review of 2026-11-26 — the urgent rows, as built

**Status:** **rev 0.4, 2026-11-30 — built and merged, released in v2.41.0**, ER5 PR 2 included (#871, merged after 2026-12-01; its closure is in §7): ER8 #839, ER1 #840,
ER9 #841, ER3 #842, ER5 PR 1 #843, ER2 #844, ER7 #845, ER4 #846, ER6 PR A and B with ER6-T's fence #847 (2026-11-28);
the follow-ups found while building in #848 (SF-1), #855 (E1: ER4-F1, ER4-F2, ER5-F1–F3, ER10-F3) and #857 (E2:
ER8-F1, ER9-F2, ER9-F3, ER10-F1, SF-F1, ER3-F1). Each PR was reviewed independently until its finder confirmed the
fixes; the closures, promise by promise (rule 2), are in the PRs and not yet copied to the rows here, except ER5 PR 2's (§7); the rows' *not built* items are marked in place (ER2's clock step, ER4's D4a, ER9's PR 2). The release owner's decision for v2.41.0 (2026-12-05, §5b): the closures in the PRs are accepted for this tag, provided every *not built* item is marked in place; copying the closures into the rows is a follow-up after the release. §14's *Nothing was built or run* is the
state at rev 0.3. FL-3 and the soak's bound 1 (§14) are recorded below; the soak's was root-caused and fixed in
#859. Earlier: **rev 0.3, 2026-11-27 — decisions taken by delegation** (the maintainer delegated §13's decisions, to
be taken as recommended where consistent with the architectural objectives and a Promise approach; all are taken;
the re-check of ER3, ER6 and ER7 (rev 0.3) amended ER6's design and changed no decision — **the designs are still to be read by the maintainer**). The implementation plan for tier 1 of
[`external-engineering-review-2026-11-26.md`](external-engineering-review-2026-11-26.md): rows ER1 to ER9, the nine
urgent findings in this repository. The two urgent findings in the private companions have their own file in the
private repository and appear here only in the order (§2). Each row's **State** line names the decisions it rests on.

**How the designs were made.** Each row was designed by a read-only agent that read the code at `01bb75b2`, the
verification notes, and the reviewer's reproduction for the ticket (read, not run). **Nothing was built or run.**
Every line number is at `01bb75b2`. The designs found things the parent plan does not have (§1); where one
contradicts the parent plan, this file says so; the parent plan took those corrections in its rev 0.2.
The author of this plan read the designs, not every cited line: the independent reviewer of each PR re-reads its
row against the code (rule 2).

**What every row carries.** One PR in its own worktree unless it says two; every fix written fail-first, with the
test seen failing on the unfixed code and the commit saying so; the entry points enumerated before the fix
(rule 1) — each row gives the grep; an independent adversarial review before merge; the feature page changed with
the feature (rule 5); a `CHANGELOG.md` line, a wiki `.log` entry, and a `what-is-proven.md` row where a claim
becomes gated. Sizes: **S** up to a day, **M** a few days, **L** a week or more.

## 1 · What the designs found beyond the parent plan

- **ER2: a phase change is not safe.** The parent plan says shortening and phase-only changes are safe. After a
  phase increase the writer can record `slot + 1` under the new phase, and that slot is never run
  (`src/schedule.rs:713-714`, `:265-272`). The same fix covers it.
- **ER2: a second trigger needs no period change.** A wall clock stepped back by more than 64 slots puts the
  node's own entry beyond the reader's bound; the reader ignores it and the writer re-writes it, so every due slot
  re-runs each check interval until the clock catches up.
  *Corrected when built (2026-11-27):* a clock stepped back in place by more than 64 slots never reaches the loop —
  `CapEntry::is_fresh` reads the node's own candidacy as future-stamped, so it holds and runs nothing until the
  clock catches up (silence, not re-runs). The re-run path is an entry that outlives a clock correction: run ahead,
  restart corrected, entry seeded back from a peer or the store. The test is written for that path.
- **ER1: a kind that contains `/` is delivered to the wrong mailbox.** Mailbox `a` scans `mailbox/T/a/`, which
  matches kind `a/b`'s keys; the suffix fails the hex parse, and the event is delivered with `hlc_ts = 0` and
  tombstoned (`src/agent/mailbox.rs:232-240`).
- **ER8: the group consumer still loses a late row.** Post-360 row E's position is `After { hlc, suffix }`, which
  skips any row that sorts before it (`mycelium-core/src/log_cursor.rs:55`). Out of this row's scope; recorded in
  `what-is-proven.md` (D10c).
- **ER8: a log subscription outlives node shutdown**, and the TypeScript SDK's documented resume idiom,
  `entry.hlc + 1n` (`mycelium-ts/src/agent.ts:1361`), re-creates the skip across a reconnect.
- **ER4: no upgrade path exists.** Nothing withdraws a live install whose catalogue line was removed or
  superseded; an "upgrade" today happens only through a probe failure, a shed or a restart. ER4 makes that
  explicit: one build per name, and the second line waits.
- **ER4 needs no new lock.** The parent plan's standing note says ER4 adds a `Mutex`; the design holds the name in
  the existing map under the existing lock (lock-order row 21's text changes, no new row).
- **ER9: the exclusion was about membership only.** Commit `30719ff0` (#56) took governed groups out of the
  watcher's join and leave so that `max` and `drain` could hold; the projection was lost because it is fused to
  those two branches, not by a stated design. No plan, wiki page or comment says a governed member should not
  project, and `docs/guide/02-capabilities.md:366-378` promises projections with no carve-out.
- **ER3: the destination does compare content.** A reused id with a changed payload is a `Conflict` that stays in
  flight for good; only a reused id with the *same* bytes is acked `Replayed`. Both are wrong, in different ways.
- **ER6: the obvious fix is unsafe.** *Retire what the snapshot lacks* destroys unacked facts in three cases; the
  row uses the primary's tombstones instead.
- **ER6: the tuple space has the same failover flaw**, in three forms, by reading only — a new row, ER6-T.
- **ER7: two more paths overwrite a keyed slot** — a lease-expiry requeue and WAL replay — and the keyed waiters
  have the same one-slot fault: a second waiter evicts the first.
- **ER9: two definitions of "governed".** `is_governed_group` (`src/agent/http/govern.rs:459-469`) reads by key and
  ignores `target`; `governor_owned_groups` (`src/agent/emergent_groups.rs:130-151`) reads the body and honours it.

## 2 · Order

| Step | Row | Why here |
|---|---|---|
| 1 | Private PR A (migration confirmation) | Small, independent; private repository |
| 1 | ER2 schedule | Independent; the smallest of the public rows with the widest harm |
| 1 | ER1 mailbox (with R7-03) | Independent |
| 1 | ER7 keyed tuple outputs | Independent |
| 2 | ER5 PR 1 (provisioner teardown) | Before ER4: both rewrite `provisioner.rs:736-880` and ER4's release rides on ER5's teardown |
| 2 | ER8 log subscription | Independent |
| 2 | ER9 governed `gcap/` | Independent |
| 2 | Private PR B (exporter re-delivery) | Independent |
| 3 | ER4 one build per name | After ER5 PR 1; before ER20 of the parent plan |
| 3 | ER3 tuple effect ids | Independent |
| 3 | ER6 blackboard failover | Independent; the largest |
| 4 | ER5 PR 2 (stem tasks, re-probe set) | Low severity; alongside ER4 |

Steps are waves that can run in parallel worktrees; within a step the rows do not touch the same files. The
parent plan's ER10 (two registrations of one name) follows ER4 and ER5, and ER20 follows ER4.

**Release shape** is decision D2 of the parent plan. Seven of the nine rows change behaviour an adopter can see
and need a `deprecations.md` entry (ER1, ER2, ER4, ER5, ER8, ER9, and ER3 by its shape), which argues for the
wave 1b MINOR and against a 2.40.x PATCH.

## 3 · ER1 — a mailbox key names its sender *(R7-01, with R7-03)*

**What the code does.** `deliver_event_ctx` builds `mailbox/{target}/{kind}/{ts:016x}` with `ts = ctx.hlc.tick()`
(`src/agent/mailbox.rs:309-312`); the sender is only in the value (`:313`). Two idle senders that tick in one wall
millisecond write one key, LWW keeps one, and both calls return `true` (`:319-322`). `drain_prefix` parses the
whole suffix as hex with `unwrap_or(0)` (`:232-233`); the comment at `:223` says "keys are unique HLC timestamps".

**Entry points** (`grep -rnE "mailbox/|deliver_event|open_mailbox|MeshEvent|hlc_ts"` over `.rs`, `.py`, `.ts`,
`.sh`). One writer, `deliver_event_ctx` (`mailbox.rs:302`), reached from `ServiceHandle::deliver_event`
(`src/agent/service_handle.rs:298-311`), `deliver_event_in` (`src/agent/door.rs:342-351`) and the gateway's
`gw_mailbox_deliver` (`src/agent/http/mesh.rs:951`). One reader, `drain_prefix` (`:209`), opened by
`open_mailbox_ctx` (`:330`) and `open_mailbox_acked` (`:355`). Three deleters, all `tombstone` (`:131`, `:229`,
`:240`). Neither SDK reads mailbox keys — both use the routes, and the raw KV routes hide `mailbox/`.

**The change.**

- **Key:** `mailbox/{target}/{kind}/{hlc:016x}/{sender}`, the log route's shape
  (`src/agent/http/overlay.rs:583`). One node's HLC does not repeat within a process, so the salt is enough.
- **Helpers in `mailbox.rs`:** `mailbox_prefix(node, kind)` and `mailbox_key(target, kind, hlc, sender)` replace
  the three literals (`:311`, `:338`, `:363`); `deliver_event_at(ctx, self_node_id, target, kind, payload, ts)` is
  the body, and `deliver_event_ctx` calls it with `ctx.hlc.tick()`. That is the test seam.
- **A strict suffix parse that accepts both shapes:** `{hlc:016x}` (2.40 and earlier) or `{hlc:016x}/{sender}`,
  sixteen hex digits exactly, no further `/`.
- **The drain:** an entry whose suffix is neither shape is dropped from the scan *in the same `retain` as the
  in-flight filter, before the emptiness check at `:222`* — otherwise the loop never ends on a foreign key — and is
  left alone: not delivered, not tombstoned. Sort by `(hlc, key)`; an old-shape key sorts before a salted one at
  the same stamp.
- **`MeshEvent` is unchanged**; `hlc_ts` is the first segment.

**R7-03 rides as its own commit**, mailbox only: in `tombstone`, after `apply_and_notify`, hand the delete to the
WAL with `append_try`, as the insert does (`:316-318`) and `kv_delete` does (`mycelium-core/src/ops.rs:623-625`).
The rung is *queued to the WAL writer*, not synced — `append_try` drops on a full queue
(`mycelium-core/src/persistence.rs:432-435`) — so the page says *at-least-once: a consumed event can return after a
crash before the delete reaches disk*. The state machine's writers and the forty-site enumeration stay with ER11.

**Rejected.** Sender before the HLC (breaks cross-sender order by key, and old readers' sort); a random suffix
(not deterministic under replay); a flag keeping the old shape for a release (leaves the loss on by default);
writing both shapes (double delivery).

**Compatibility.** Wire v12, WAL and snapshot unchanged. Old writer, new reader: drained through the old-shape
branch. **New writer, old reader: delivered, in order, with the right sender, but `hlc_ts == 0`**, because the old
parse fails; the same on a downgrade. No public signature changes; the key shape is in the crate doc, so it is a
behaviour change with a `deprecations.md` entry and the upgrade note *upgrade receivers before or with senders*.

**Invariants.** Layer I untouched — the fix is in the key Layer II builds. Apply-then-WAL restored for the
delete. No new lock, no clock read.

**Tests, each seen failing first** (in `src/agent/mailbox.rs` unless noted).

| Test | Asserts | On the unfixed code |
|---|---|---|
| `two_senders_at_one_stamp_are_both_delivered` | two `deliver_event_at` calls with one stamp and two senders yield two events | one event |
| `two_nodes_delivering_in_one_millisecond_lose_nothing` | two agents sampled until their stamps agree; both events arrive | one event |
| the same through `open_mailbox_acked` | two events | one |
| `a_new_shape_entry_carries_its_stamp` | `hlc_ts != 0` | 0 |
| `a_suffix_that_is_neither_shape_is_left_alone_and_the_drain_ends` | kind `a/b` is not delivered to mailbox `a`, not tombstoned, and the drain terminates | misdelivered |
| `an_old_shape_entry_is_drained_with_its_stamp`; `old_and_new_shapes_at_one_stamp_are_delivered_in_key_order` | controls for the new parse | pass |
| gateway (`src/agent/http/remainder_tests.rs`): two gateways deliver to one target | both arrive | one, when stamps collide |
| door: `deliver_event_in` writes the salted key | the key has the sender segment | bare key |
| `a_consumed_event_does_not_return_after_an_abrupt_exit` (R7-03) | persistence on, consume, drop without `shutdown`, reopen: the mailbox is empty | redelivered |

**Documents.** `src/lib.rs:128`; the module doc (`mailbox.rs:4`, `:19-21`, `:32`); `service_handle.rs:296`;
`docs/features/mailbox.md` (the key, the mixed-fleet note, the delete's rung); the Python docstring
(`mycelium-py/src/mycelium/agent.py:1651`); `deprecations.md`. Run `scripts/check-kv-namespaces.sh`; it keys on
the prefix head and should not change.

**Size S–M, one PR, two commits. Depends on nothing. State: buildable (D9).**
**Risks:** the non-terminating drain if the filter is placed after the emptiness check; `hlc_ts == 0` on old
readers. **Determined in review (2026-11-27):** a `NodeId`'s display form cannot hold `/` and is never empty — it
is a canonical `SocketAddr` display (`mycelium-core/src/node_id.rs:37`, `:105`, `:111`).

## 4 · ER2 — a schedule's declaration can change *(R6-02, with R6-05)*

**What the code does.** On success the loop reads only the slot from its own entry (`src/schedule.rs:711-712`),
takes `max(old, new)` (`:713`) and writes it under the new period and phase (`:714`). `fleet_last` counts only
entries of the current period and phase (`:366`) and drops any more than `MAX_AHEAD_SLOTS` (64) ahead
(`:368-372`). From 1 s to 2 s: the own entry is `"S_old 1000 0"`; the first tick skips it (another period) and
runs the due slot `S_new ≈ S_old / 2`; success writes `"S_old 2000 0"`; from then on the entry matches the
declaration, is about 9e8 slots ahead, and is ignored — so the slot runs again every `check_interval_ms`
(`:330-332`), for as long as the node holds. **The root cause: the writer keeps a value the reader refuses to
count.** Any lengthening triggers it, since slot numbers scale with `now / period`.

**Entry points** (`grep -rnE "last_prefix|fleet_last|sched/|/last/"`). One writer (`schedule.rs:714`), reached
from `run_schedule` (`:413`) and the gateway's run stream through `spawn_schedule` (`:476`). Readers: `fleet_last`
(`:356`), the own-entry read (`:711`), and `GET /gateway/schedules/last` (`src/agent/http/schedules.rs:302-311`).
The raw KV routes refuse `sched/`.

**The change.** One rule shared by reader and writer — the writer never keeps an entry the reader would leave out:

```rust
pub(crate) fn parse_last(v: &[u8]) -> Option<(u64, u64, u64)>          // slot, period_ms, phase_ms
fn counted(s: &Schedule, e: (u64, u64, u64), now_slot: Option<u64>) -> Option<u64>
    // Some(slot) iff same period and phase, and slot <= now_slot + MAX_AHEAD_SLOTS
fn recorded(s: &Schedule, mine: Option<(u64, u64, u64)>, slot: u64, now_slot: Option<u64>) -> u64 {
    mine.and_then(|e| counted(s, e, now_slot)).map_or(slot, |m| m.max(slot))
}
```

- `fleet_last` uses `parse_last` and `counted`; the success arm writes `recorded(&s, mine, slot, tick.slot)`.
- **`tick.slot`, not a new `wall_now_ms()`.** The success path must make no new seam draw, or
  `tests/replay-corpus/y2-schedule-run/` stops replaying draw for draw (module doc `:58-62`).
- **Poisoned entries heal themselves** (the parent plan's D14, as recommended — no operator route). A poisoned
  entry is `"{huge} {new_period} {phase}"`: same declaration, far ahead, so `counted` is `None` and the next
  success overwrites it. The poisoned node is the one that keeps running, so it heals within one tick; another
  node's poisoned entry stays ignored by `fleet_last`, as now.
- The same rule fixes the phase-change slot skip. *Not built:* the clock-step-back re-run of §1 (D14b amended, §14; ER2-F1 a stated limit). Shortening is unchanged in
  result. A same-declaration entry within the bound is still never lowered.
- **The trace:** when an entry is replaced, a clause on the effect text at `:716` — no new reason.
- **R6-05 is a sentence, not the loop:** `:720` becomes *the runs after it go on; the slot is run again only if no
  later run of this tick completes*, and the same in the module doc (`:53-54`) and the feature page.

**Rejected.** Converting the old slot to a time and re-anchoring (changes what every entry means, and can suppress
the first slot of a new declaration); the period and phase in the key (a key-shape change, more permanent
entries); an operator clear route; the reader believing the node's own entry (silences the schedule until the
clock reaches it).

**Compatibility.** No wire, key or value change; no public API. In a mixed fleet an old node still poisons its
own entry and new nodes ignore it as today. One `deprecations.md` note: "never lowered" becomes *never lowered
within one declaration; an entry no reader counts is replaced*.

**Invariants.** No new clock or timer read; no lock; Layer I untouched. `sched.run` and `sched.missed` say "never
lowered" (`src/rules.rs:174`, `:188`), so the rule text changes (D14b).

**Tests, each seen failing first** (`src/schedule_tests.rs` unless noted).

| Test | Asserts | On the unfixed code |
|---|---|---|
| `recorded_*`, five pure cases | lengthened gives `slot`; poisoned gives `slot`; same declaration lower gives `max`; same declaration ahead within 64 keeps `mine`; a phase change gives `slot` | three of five fail |
| `lengthening_a_period_runs_each_slot_once` | own entry seeded at 1 s, run at 2 s for about 5 s: slots unique, the entry `"{last slot} 2000 0"` | about ten runs per slot |
| `a_poisoned_entry_is_replaced_by_the_next_run` | seeded `"{huge} 2000 0"`: healed, slots unique | re-runs for good |
| `stopping_and_restarting_with_a_longer_period_…` | the documented rollout, end to end | duplicates |
| `a_phase_change_does_not_skip_a_slot` | no slot skipped | skips one |
| `a_clock_corrected_within_the_drift_bound_leaves_the_node_silent_until_it_catches_up` (replaces the planned test; D14b amended) | the node is silent until its clock catches up | — |
| `shortening_a_period_records_fresh_slots` | control | passes |
| gateway (`src/agent/http/schedule_run_tests.rs`): a client stream over a poisoned scoped entry | one key per slot | duplicates |
| `a_failed_late_run_is_run_again_when_nothing_after_it_completes_and_the_trace_says_so` | the new sentence | says "not retried" |
| `tests/schedule_replay.rs` | green with no re-record | — |

**Documents.** The module doc (`:28-39`, `:53-54`); `docs/features/recurring-work.md` (never lowered, the
period-change bullet, the failed-late sentence); `src/lib.rs:144`; `src/rules.rs:174`, `:188` and the generated
rule catalogue; `deprecations.md`.

**Size S–M in code, M with tests. One PR. Depends on nothing. State: buildable (D14 and D14b).**
**Risk:** a hidden reliance on monotonic own entries — `a_run_recorded_ahead_of_this_clock…`
(`schedule_tests.rs:345-363`) must stay green. **Determined when built:** the replay corpus pins `rule_revision`;
the bump to 2 needs a re-record, which changes only the six `rule_revision` fields (choices and witness
byte-identical).

## 5 · ER3 — a transient tuple space does not recycle effect ids *(R4-01)*

**What the code does.** `TupleConsumer` builds `tuple/{ns}/{stage}/{id}`
(`mycelium-effects/src/tuple_consumer.rs:86-88`); its doc (`:83-85`) says the id is stable "across lease expiry and
a WAL restart". A fresh id space starts at 0 — `mycelium-tuple-space/src/store.rs:171` for a transient space,
`:189` for a WAL with no history — and `persist: false` is the default (`lib.rs:174`). A WAL with history is
safe: the fence is `max_id + 1` (`store.rs:185-189`), the mark survives compaction as a lone `Ack`
(`:1418-1426`), and failover keeps ids (`put_with_id`, `:598`).

**Why the destination said `Replayed`.** It does detect differing content: `mycelium-effects/src/sqlite.rs:103-117`
compares the content hash, and a mismatch is `Conflict`. Two distinct jobs with the same bytes under one reused
id hash the same, so `:105-108` answers `Replayed`. **Content equality is not identity.** After a restart with the
same namespace and destination, a new item with the same payload is `Replayed` and acked with no write; a new
item with a changed payload is `Conflict` and stays in flight for good (`tuple_consumer.rs:27-30`). The same with
`persist: true` and a deleted or changed `wal_path`.

**Entry points** (`grep -rn "operation_id(\|OperationId::new\|tuple/inflight\|next_id"` over the three crates,
`src` and `examples`). The tuple id is used as an identity by `TupleConsumer::operation_id`, called only from
`commit` (`tuple_consumer.rs:134`; exercised by `mycelium-effects/tests/recovery.rs`); by the advisory KV key
`tuple/inflight/{ns}/{id}` (`lib.rs:1110-1139`); by the tuple space's `MirrorIndex::admit` (`lib.rs:1554-1556`),
where a surviving mirror remembers ids as acked and silently refuses a restarted transient primary's reused ones;
by the gateway's JSON `id` (`http.rs:97`, `:154-159`), and so by any SDK worker that derives its own idempotency
key; and by the blackboard, whose `next_id` starts at 0 (`mycelium-blackboard/src/store.rs:101`, `:115`) and whose
`MirrorIndex::admit` refuses the same way (`lib.rs:278-280`).

**The change — a fresh id space never starts at zero.** The operation id's format stays; the id itself is made
unique across incarnations:

```rust
// mycelium-tuple-space/src/store.rs; the same helper in mycelium-blackboard/src/store.rs
static LAST_FRESH_BASE: AtomicU64 = AtomicU64::new(0);
/// First id of an id space with no history: wall-clock ms << 10, strictly increasing in-process.
fn fresh_id_base() -> u64 {
    let now = now_ms() << 10;                       // sim_seam::wall_now_ms
    let mut prev = LAST_FRESH_BASE.load(Relaxed);
    loop {
        let next = now.max(prev + (1 << 10));
        match LAST_FRESH_BASE.compare_exchange(prev, next, Relaxed, Relaxed) {
            Ok(_) => return next, Err(p) => prev = p }
    }
}
```

Used at `store.rs:171`, and at `:189` only when the WAL holds no id; the same on the board. A WAL with history
is untouched, so a legitimate redelivery after a restart or a failover still dedupes as `Replayed`. Ids stay below
2^53 — about 1.84e15 today against 9.0e15, reached around the year 2248 — so the gateway's JSON numbers stay
exact in TypeScript. The doc at `tuple_consumer.rs:83-85` states the rule and its assumption.

**The limit, said on the feature page and in `what-is-proven.md`:** two fresh starts of one namespace whose wall
clocks read within N/1024 ms of each other, N being the ids the earlier one issued, can overlap. That needs a
clock stepped back onto an earlier start, or a device with no real-time clock booting at a repeatable time. A
WAL-backed space does not depend on the clock.

**Why this and not a lineage in the operation id.** The id is the public identity everywhere, so this one change
also covers the in-flight key, both `MirrorIndex` refusals, the blackboard, and SDK workers that build their own
keys; a lineage inside `TupleConsumer` covers none of them. A lineage is exact and needs no clock, but it must be
minted, persisted in the WAL, inherited by a mirror before it holds an item, and delivered with the take — whose
response cannot carry a trailer, because the payload is *the rest of the bytes* (`rpc.rs:119-131`); a new record
kind makes an old mirror's decode stop silently (`store.rs:1691-1703`); and a mirror promoting before it adopts
the lineage turns a redelivery into `Fresh`, a duplicate effect. It is a week or more, with a WAL format bump and
a new take API (D3a).

**Also rejected.** Refusing a transient space with a durable destination (a `Client`-role consumer cannot see the
remote primary's `persist`, and the deleted-WAL case stays); content-derived ids (two legitimate identical jobs
collapse into one); random high bits (the 53-bit budget leaves too few).

**Compatibility.** Wire, RPC and WAL unchanged; mixed versions are fine — ids are opaque and `put_with_id` fences
with `max`. No public API change. **A behaviour change:** the ids of a fresh space are large and do not start at
0 — a `deprecations.md` entry. A rough grep found no test in the three crates asserting a literal id of 0, and
none in the SDKs or examples; the PR confirms it.

**Invariants.** No new lock — one static atomic. Apply-then-WAL untouched. The ack rung is *restored*: `Replayed`
again means this operation committed; no `floor_*` pin moves (none names the tuple space). The clock is read
through `sim_seam`, as the crate already does.

**Tests, each seen failing first.**

| Test | Where | Asserts | On the unfixed code |
|---|---|---|---|
| `new_work_after_a_transient_restart_is_fresh_not_replayed` | new `mycelium-effects/tests/tuple_restart.rs` | the same payload after a restart is `Fresh`; two business rows | `Replayed`, one row |
| `changed_work_after_a_transient_restart_is_not_a_conflict` | same | committed | `Conflict`, the item left in flight |
| `a_deleted_wal_does_not_recycle_effect_ids` | same | `persist: true`, the WAL removed between runs | recycled |
| `a_retained_wal_redelivery_is_still_replayed` | same | commit, no ack, reopen the WAL: `Replayed` | control; passes |
| `fresh_id_spaces_do_not_overlap`; `a_wal_with_history_keeps_its_fence`; `ids_stay_below_two_to_the_53` | tuple `store.rs` tests | two transient stores back to back; the base is not applied to a WAL with history | the first fails |
| `a_restarted_transient_primary_is_not_refused_by_a_mirror_that_saw_its_old_ids_acked` | tuple and board | through `apply_records` | refused silently |
| a stale in-flight key of a previous life is not cleared by a new item's ack | tuple `lib.rs` tests | the key stays | cleared |

**Documents.** `docs/features/tuple-space.md` and `destination-commit.md` (the rule and the limit);
`blackboard.md`; `docs/design/contracts-receipts.md:263`; a `what-is-proven.md` row carrying the clock
assumption; `deprecations.md`.

**Corrections from the re-check (rev 0.3).**

- **The blackboard reads no wall clock today** — its only clock is a direct `Instant::now()` (`store.rs:209`) —
  so its helper is a new `mycelium::sim_seam::wall_now_ms` call. Neither companion is scanned by the sim-seam gate
  (`scripts/check-sim-seams.sh:124`); route it through the seam anyway.
- **Four existing tests change:** `a_restart_never_reuses_an_acked_id` asserts `== 3` on a fresh WAL in both crates
  (tuple `store.rs:2378`, board `store.rs:721`) and fails; tuple `store.rs:2234-2238` (`fresh > 41`) and board
  `store.rs:571` (`fresh >= 2`) go vacuous. All four are rewritten to assert relative to the first id.
  *Built (2026-11-27):* six changed, not four — `the_high_water_mark_survives_two_compactions_and_a_restart`
  asserts `== 3`/`== 4` on a fresh WAL in both crates and failed after the fix; it too asserts relative now.
- **The surviving mirror's refusal is worse than stated:** `lib.rs:1555` also refuses an id still *live* on the
  mirror, which keeps the old payload under the reused id and serves it after a promotion.
- **The in-process bump is 1024 per store, not per id issued,** so a store that issues more than 1024 ids and is
  recreated within a few milliseconds can overlap, and N stores created in one process push the last base about N
  ms ahead of the clock. Both widen the named limit, and the page says so; the new tests keep their item counts
  small.
- The sim feature's wall clock is deterministic, the static is not across runs in one process — latent, since no
  simulated run includes either companion.
- Gateway citations: the plain take response is `http.rs:196-197`, `next_id` `:225`; the board's are
  `mycelium-blackboard/src/http.rs:63`, `:94`, `:165`. The board's replicated apply is `apply_replicated`
  (`rpc.rs:355`), not `apply_records`.
- No SDK or example derives an idempotency key from an id; the SDKs type ids as `number` and `int`. The one doc
  that says ids start at 0 is `docs/plans/mycelium-tuple-space.md:585-586`.

**Size S–M, one PR. Depends on nothing; ER6 requires it (rev 0.3). State: buildable (D3a).**
**Risk:** the in-process bump puts bases slightly ahead of the clock when many stores are created in one process.

## 6 · ER4 — one capability, one running build *(R12-01)*

**What the code does.** The lasting reservation is `hosted: Arc<Mutex<HashMap<ArtifactId, HostedState>>>`
(`mycelium-wasm-host/src/provisioner.rs:203`), asked by digest only (`is_hosted`, `:712-714`). The name guard,
`started_caps`, is a per-round local (`:1009`, checked `:1025`, inserted `:1090`), and `HostedState::Installing`
(`:44-50`) carries no capability name. The advertisement is made only after an install resolves (`:824-826`), so
demand stays unmet while one is in flight, and the stem ticks every 500 ms (`stem.rs:94`). Round 1 starts entry A;
round 2 finds B (same name, another digest) not hosted, `started_caps` empty and demand unmet, and starts it
(`:1087`). Both register a receiver on `cap.invoke/{ns}/{name}` (`runtime.rs:647-648`), and
`deliver_to_handlers` sends to every one (`mycelium-core/src/signal.rs:392-424`).

**Siblings.** The presence pass guards only by *a candidate's artifact is hosted* (`:1141`), so a presence-started
install does not stop a demand sibling next round, nor the reverse. The shadow lane dedups by artifact only
(`:1038`, `:750`), so two proposals for one name both serve `{name}.shadow`. Two `tool/*` builds also share one
tool key — that part is ER10's.

**Entry points** (`grep -n -E 'is_hosted|hosted\.lock|started_caps|try_start_install_as|\.withdraw\('` over the
non-test part of `provisioner.rs`; `grep -rn -E 'rpc_rx\(|register_mcp_tool|cap_invoke_kind'` over the crate).
Writers of `hosted`: the reservation (`:759-766`), the completion swap (`:831-841`), the failure removal
(`:868-873`), `withdraw` (`:679`). Start callers: the demand shadow (`:1057`), demand live (`:1087`) and presence
(`:1169`), all through `try_start_install_as` (`:736`) — **the only door**.

**The change.** The name is held in the existing map, under the existing lock.

1. `HostedState::Installing` gains `serves: (Arc<str>, Arc<str>)` — the name as advertised, so a shadow carries
   `{name}.shadow`. `LiveHosted.provides` already has it.
2. A helper called with the lock held: `name_holder(map, ns, name) -> Option<ArtifactId>`.
3. In `try_start_install_as`, inside the one critical section at `:759-766`, after the artifact check: a held name
   returns a new `StartOutcome::NameHeld`. Check and insert are atomic under one lock, so this is the lasting
   guard for all three callers.
4. Round-level pre-checks, so the trace says why and no self-election draw is spent: the demand pass replaces
   `started_caps` with `name_held(ns, name)`, recorded as a deferral `capability_already_held`; the presence pass
   treats *name held by any hosted state* as answering the floor.
5. **Release needs no new code:** the name frees where the artifact's entry leaves the map — `withdraw`, a shed or
   a probe failure (`:679`), an install failure (`:872`), and ER5's teardown.
6. The comment at `:1004-1008` and `docs/analysis/ratings.md:67-70` are corrected, with a dated note that the
   earlier fix held for one round only.

**Upgrades.** `cap.invoke/{ns}/{name}` is name-only (`runtime.rs:90-92`), so two builds can never both hold a
receiver without double dispatch. Replace-then-retire would need `ArtifactRuntime::install` split into prepare and
activate — a break in a public trait (`runtime.rs:249-273`). The design is **retire-then-replace, in a separate
PR** (D4a): a live install whose artifact has no loadable, provenance-ok catalogue line left for its name, *while
another such line exists*, is withdrawn, and the next round installs through the freed name. Requiring the
replacement to be present means a member's tombstone of the old line alone retires nothing.

**With ER20.** ER20 chooses the matching entry and calls the same door; `NameHeld` guarantees a mistaken second
start is refused. For R17-01, name the conflict now — a reason `artifact_hosted_as` with the other capability, and
drop such candidates before the `any` at `:1141` so another digest for the name is tried. Aliasing one placed file
under two names needs a reference count (`BlobInstalled::uninstall` deletes `{place_dir}/{hex}`,
`runtime.rs:915`, `:997`) and is a later decision. ER20 must not reintroduce a per-round set.

**Rejected.** A second map keyed by name (two locks to keep in step); keying `hosted` by name (breaks `withdraw`,
the shed, the health pass and the token logic); persisting `started_caps` across rounds (its own release logic on
every exit); a one-receiver-per-kind guard at the signal layer (teaches Layer II a provisioner's law).

**Compatibility.** No KV key, wire, unit-file or public API change. One new trace reason on `prov.demand_response`
and `prov.presence_floor`: the outcome lists in `rules.rs:45-51`, `:63-69`, their revisions, the rule catalogue and
the `tests/rule_catalogue.rs` pin. A `deprecations.md` entry: a node that ran two builds of one name now runs one,
and the second catalogue line is deferred.

**Invariants.** One lock per function — the scan is inside the existing acquisition. Lock-order row 21's text
changes (`docs/wiki/dev/concurrency/lock-order.md:36`); no new row. Trace records after the lock is released, as
now (`provisioner.rs:220-222`).

**Tests, each seen failing first** (`provisioner.rs` tests).

| Test | Asserts | On the unfixed code |
|---|---|---|
| `a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs` | two artifacts for one name, two rounds back to back: the second returns 0, one hosted, one completed invocation per call | `(1, 2, 2)` |
| `a_presence_started_install_blocks_a_demand_sibling_next_round`, and its reverse | one build | two |
| `two_proposals_for_one_name_load_one_shadow` | one shadow | two |
| `a_failed_install_releases_the_name_and_the_sibling_then_starts` | the release path | new guard |
| `a_withdrawn_build_releases_the_name` | after a shed or a probe failure the sibling installs | new guard |
| `the_trace_names_the_holder_when_a_name_is_held` | the reason is recorded | absent |
| `two_names_from_two_artifacts_both_install` | control | passes |

**Documents.** `docs/features/demand-provisioning.md` (one live build per name per node; a second line waits;
no upgrade is built, under *Not built*, unless the retire PR lands); a line each on `presence-bands.md` and
`shadow-acceptance.md`; the rule catalogue; lock-order row 21; `docs/analysis/ratings.md:67-70`.

**Size M, one PR; the retire PR S–M. After ER5 PR 1, before ER20. State: buildable (D4a and D4b).** *Not built:* the retire-then-replace PR (D4a) (`demand-provisioning.md` *Not built*).
**Risk:** a long blob install holds its name for the pull's duration, so a failing first line delays its sibling
until it fails.

## 7 · ER5 — a replaced or dropped stem stops what it started *(R14-01, with R14-02, R13-07)*

**What the code does.** The ticker exits with `drop(prov)` (`mycelium-wasm-host/src/stem.rs:538`); `Provisioner`
has no `Drop`. Dropping `hosted` drops each `LiveHosted` (`provisioner.rs:108-117`): its `_cap` tombstones the
advertisement, and its `installed` is dropped with no `uninstall`. `WasmInstalled.serve` is a `JoinHandle`
(`runtime.rs:724`) aborted only in `uninstall` (`:740-743`); dropped, it detaches, and `serve_loop` (`:493`) keeps
its receiver. Start, install, stop, start again on the same node: one call runs on the retired and the current
build. The MCP door does close, so the two doors disagree. The comment at `provisioner.rs:827-829` says so.

**Every task the crate spawns** (`grep -n -E 'tokio::spawn|spawn_blocking|JoinHandle|JoinSet|abort\(\)|impl Drop'`
over `mycelium-wasm-host/src`):

| Spawn site | Owner today |
|---|---|
| `stem.rs:491`, the ticker | `Stem.ticker` — stop awaits, drop aborts |
| `mesh_source.rs:95`, serve artifacts | `Stem._peer_serve` — leaks on a drop |
| `activation.rs:451`, the re-probe loop | `Stem.reprobe` — leaks on a drop |
| `activation.rs:475`, one probe per entry | nobody |
| `serve.rs:27` | `Stem.serve` — leaks on a drop |
| `runtime.rs:669`, the serve loop | `WasmInstalled.serve` — leaks unless `uninstall` |
| `provisioner.rs:775`, the install task | nobody |
| `provisioner.rs:350`, `:399` | nobody — one-shot and short; left as they are |
| `librarian.rs:94` | its handle aborts in `Drop` |
| `bin/mycelium-stem.rs:204`, the mirror | not traced |
| `activation_egress.rs` | already guarded (`:163`, `:1102-1108`) |

**The change.** `tokio-util` is not a dependency, so there is no cancellation token: guards and a `JoinSet`.

1. **A drop is a stop, by construction.** `WasmInstalled` holds a `oneshot::Sender<()>`; `serve_loop` selects on
   its receiver, `biased`, ahead of `rx.recv()` — in the gateway variant inside the same `select!` as the pinned
   `recv` (`runtime.rs:510-524`). When it resolves, by a send or because the sender dropped, the loop returns and
   its receiver drops. `uninstall` sets `gone` and drops self; **no `abort()`**. A call in flight is awaited inline
   in `serve_one`, so it finishes and is answered, bounded by the host's call deadline (`:479-483`).
2. **The trait's contract.** `Installed` (`runtime.rs:233-245`) gains a defaulted `fn retire(self: Box<Self>) {}` —
   stop serving, keep placed state; `uninstall` stays *stop and remove placed bytes*; the doc says a dropped
   `Installed` must stop serving. `BlobInstalled::retire` keeps the file, which the reuse branch at `:937` relies
   on.
3. **The provisioner's teardown.** The map's value becomes `Mutex<Hosted>` with `struct Hosted { closed: bool,
   map }` — the same lock. `pub fn shutdown(&mut self)` and `impl Drop for Provisioner` both: under the lock, set
   `closed` and take the map; release; then, outside the lock, drop each `_cap` and call `installed.retire()`. All
   synchronous — a mutex, a oneshot drop, a KV tombstone — and so safe in an aborted task's drop.
4. **A late install** (`provisioner.rs:819-861`): under the lock, if `closed` or the token is not ours, do not
   advertise; otherwise advertise and insert. On the not-ours path, `uninstall()` when withdrawn, as now, and
   `retire()` when closed, so a stop does not delete a multi-gigabyte blob it has just pulled. **Install tasks are
   not aborted:** the pull runs on the blocking pool and removes its temp file only on error
   (`runtime.rs:890-892`), so an abort between the pull and the rename leaks a `.tmp-*`.
5. **The stem** (PR 2). `AbortOnDrop` moves from `activation_egress.rs:1102` to a crate-private `task.rs` and holds
   `_peer_serve`, `reprobe` and `serve`, so a drop and `stop()` are the same for them. `stop()` ends in
   `prov.shutdown()`. The struct doc at `stem.rs:116-118`, false for a drop today, becomes true.
6. **The re-probe round** (PR 2, `activation.rs:469-488`): a `tokio::task::JoinSet` in place of the
   `Vec<JoinHandle>`, so aborting the outer task aborts every task still waiting for a permit. A probe already in
   `spawn_blocking` cannot be cancelled; it is bounded by `PROBE_TIMEOUT × REPROBE_ATTEMPTS`, and a kill path is
   listed as not built.
7. **`serve_artifacts`** (PR 2): the doc becomes *abort the handle to stop; dropping it detaches*.

**What a stop keeps.** The advertisement is withdrawn (as today), the serve loop is stopped (new), and placed
bytes are kept on a stop or a replace and removed only on a withdraw, a shed or a probe failure (unchanged).

**Calls during a retirement.** A call already running completes and is answered. Calls queued behind it at the
retiring receiver are dropped unanswered; with ER4 no second receiver exists, so those callers time out —
`DeliveryUnknown`, never a negative. It goes on the feature page (D5c).

**Rejected.** `abort()` in a `Drop` for `WasmInstalled` (kills a reply in flight, and relies on every
implementation writing a `Drop`); aborting a set of install tasks (leaks temp files, cannot stop the blocking
pull); only an async `shutdown().await` (a `Drop` cannot await, so the implicit drop stays open); unregistering the
receiver by kind at the node (other receivers may share a kind).

**Compatibility.** `Installed::retire` (defaulted) and `Provisioner::shutdown` are additive. A behaviour change for
an embedder: a dropped `Provisioner` stops its WASM installs — what `stem.rs:116-118` already claims — with a
`deprecations.md` note. No KV, wire or unit-file change.

**Invariants.** Row 21's type text changes; still one acquisition per function, never across an await, teardown
outside the lock. No direct tokio sleep is added: the baseline counts for `activation.rs`, `runtime.rs`,
`serve.rs` and `stem.rs` (`scripts/sim-seams-baseline.txt:25-35`) must not rise.

**Tests, each seen failing first** (`stem.rs`, `provisioner.rs` and `activation.rs` tests).

| Test | Asserts | On the unfixed code |
|---|---|---|
| `a_restarted_stem_dispatches_only_to_the_current_build` | one completed invocation, the new build's reply | the old build also records |
| `a_dropped_stem_stops_serving_its_installs` | an implicit drop: no receiver on the kind | the loop serves |
| `a_dropped_provisioner_stops_its_serve_loops` | the public API with no stem | the loop serves |
| `an_install_that_finishes_after_shutdown_is_not_advertised_or_served` | no `cap/` entry, no invocation | advertised, then orphaned |
| `a_stopped_stem_keeps_its_placed_blob_and_a_withdraw_removes_it` | retire against uninstall | pin |
| `a_call_in_flight_when_its_install_retires_is_answered` | the reply arrives | the caller times out |
| `queued_reprobes_do_not_start_after_the_round_is_aborted` (PR 2) | twelve entries, a gated probe, an abort: at most eight started | twelve |
| `a_dropped_stem_stops_its_reprobe_serve_and_peer_serve_tasks` (PR 2) | all three end | all three run |
| `withdraw_during_install_tears_down_the_stale_result` (existing) | still passes | — |

Run under `--features gateway` and without: the gateway variant's `select!` holds a `recv` that is not
cancel-safe (`runtime.rs:505-508`); returning from the loop drops it, which is the intended end.

**Documents.** `docs/features/stem.md` (what a stop and a drop do, placed bytes kept, calls in flight);
`hosted-components.md` (retirement); `declared-activation.md` (a running probe is not cancelled); lock-order row
21; the `mesh_source.rs` doc.

**Size M, two PRs: PR 1 is items 1–4 and the ticker, the urgent half; PR 2 is items 5–7. PR 1 before ER4.
State: buildable (D5a–D5c).** **Not determined:** the mirror task's lifetime; whether an embedder relies on a
dropped `Provisioner` leaving its installs serving.

**ER5 PR 2, closed on evidence (2026-12-01, branch `er5-pr2-stem-tasks`; rule 2, each promise beside what delivers it).**
The enumeration, re-run at `cc0d1fb5`: `grep -n -E 'tokio::spawn|spawn_blocking|JoinHandle|JoinSet|abort\(\)|impl Drop|AbortOnDrop'
mycelium-wasm-host/src/*.rs mycelium-wasm-host/src/bin/*.rs`. Since the table above was written, PR 1, ER4 and E1 moved
the install task (now `provisioner.rs:989`, watched by `watch_install_task`, `:123`, which holds the entry's release
guard) and the serve loop (`runtime.rs:811`, started by `activate`, stopped by the retire channel); the stem's three
tasks and the re-probe round were as the table says.

| Promise | Delivered by |
|---|---|
| Item 5: `AbortOnDrop` moves to a crate-private `task.rs` and holds `_peer_serve`, `reprobe` and `serve` | `mycelium-wasm-host/src/task.rs`; the three `Stem` fields are `Option<AbortOnDrop>` (`stem.rs`); the egress proxy's naming task uses it (`activation_egress.rs`) |
| A drop and `stop()` are the same for them | `stop()` drops the three guards after awaiting the ticker; a drop drops them with the struct. Test `a_dropped_stem_stops_its_reprobe_serve_and_peer_serve_tasks` (`stem.rs`): each task's `AbortHandle` taken before an implicit drop, all three finish, and (under `llm`, review M2) a registered `[[serve]]` skill's advertisement goes — seen failing with the serve guard leaked. Seen failing first: `a dropped stem's tasks still run: ["peer_serve", "reprobe", "serve"]` |
| `stop()` ends in `prov.shutdown()` | Already true since PR 1: the ticker `stop()` awaits ends in `prov.shutdown()` (`stem.rs`, the ticker) |
| The struct doc at `stem.rs:116-118` becomes true | The doc now names the three tasks; the test above is its evidence |
| Item 6: a `JoinSet` in place of the `Vec<JoinHandle>`; aborting the round aborts every task waiting for a permit | `reprobe_round` and `Round` (`activation.rs`). Test `queued_reprobes_do_not_start_after_the_round_is_aborted`: twelve entries, probes gated on a FIFO, the round aborted with eight slots full, the gate opened, then a wait until no task of the round holds any entry — at most eight started. Seen failing first: `at most 8 probes started, saw 12`. **The `JoinSet` alone was not enough** (the test failed once under the full suite's load, nine started): an abort is not immediate, so a slot freed by an aborted holder woke a queued task before its own abort landed. `Round`'s drop closes the semaphore before it aborts the set, so every waiting `acquire` fails; a deviation from the row's text, which named the `JoinSet` only. The ordering is guarded deterministically by `a_dropped_round_fails_a_waiting_acquire_before_a_freed_slot_can_reach_it` (review M1: the aborted-round test catches a missing close about once in a hundred runs), seen failing with the close commented out |
| A probe already in `spawn_blocking` is not cancelled; a kill path listed as not built | `declared-activation.md` (*Not built*), the `reprobe_round` doc |
| Item 7: `serve_artifacts`' doc says *abort the handle to stop; dropping it detaches* (D5b) | `mesh_source.rs`; return type unchanged |
| No direct tokio sleep added; the baseline counts for `activation.rs`, `serve.rs`, `stem.rs` do not rise | `scripts/check-sim-seams.sh` passes with `sim-seams-baseline.txt` unchanged; no production clock or timer call was added |
| Locks | None added or changed; no lock-order row changes |
| Documents | `docs/features/stem.md`, `declared-activation.md`; `deprecations.md` §179 (provisional); `CHANGELOG.md`; wiki `dev/.log/2026-12-01-er5-pr2-stem-tasks.md` |

**The two questions left open, answered by reading.** *The mirror task's lifetime:* the `--library <store-url>`
mirror (`bin/mycelium-stem.rs`, spawned beside `spawn_librarian`) is not a stem task and is held by nothing; it lives
for the process's runtime, past `stem.stop()` and `agent.shutdown()`, and ends when `main` returns. The binary starts
one `Stem` per process (a `SIGHUP` re-applies egress hosts, it does not restart the stem), so no restart doubles it;
left as it is. *Whether an embedder relies on a dropped `Provisioner` leaving its installs serving* is not
determinable from the repository; §132 and §179 name it as the case the change breaks.

## 8 · ER6 — a promoted blackboard does not bring back, or reuse, what was completed *(R11-01, R11-04)*

**What the code does.** `sync_from` only adds (`mycelium-blackboard/src/lib.rs:673-695`): it posts the snapshot's
facts that `mark_mirrored` admits (`:687-693`). The snapshot is live facts only (`rpc.rs:304-308`,
`store.rs:311-318`). A returning mirror's store is rebuilt from its own WAL (`store.rs:98-110`), and `init_store`
(`lib.rs:364-402`) never seeds the mirror's index.

- **R11-01.** The mirror logs fact 0 and stops. The primary acks 0; `replicate` finds no secondary
  (`lib.rs:722-726`). The mirror restarts with 0 live, the snapshot lacks 0, nothing removes it. The mirror
  promotes (`:602-611`) and fact 0 is claimable again.
- **R11-04.** `post_with_id` fences with `fetch_max(id + 1)` over live ids only (`store.rs:171`); a single store
  fences past acked ids too (`wal.rs:488-509`, kept through compaction at `:389-398`). A fresh mirror that syncs
  `{0}` after ids 1 and 2 were acked issues id 1 again.
- **A lost ack, with no restart.** `replicate` is fire-and-forget with two tries (`lib.rs:722-743`), and a re-sync
  is triggered only by a WAL refusal (`:434-439`, `:545-553`), never by divergence.
- **A third node.** `MirrorIndex::admit` refuses an id it remembers acked (`lib.rs:278-280`), so a reused id is
  silently dropped there.

**Entry points** (`grep -n "post_with_id\|snapshot_live\|mark_mirrored\|note_mirror_ack\|discard(\|next_id\|mirror_gap"`
over `mycelium-blackboard/src`). Mirror writers: `sync_from`, `apply_replicated`'s Post and Ack
(`rpc.rs:355-382`), `discard` (`store.rs:322-334`), the WAL restore. `next_id` writers: `store.rs:101`, `:147`,
`:171`. The snapshot's producer (`rpc.rs:304`) and consumer (`dec_facts_resp`, `:166-180`). Promotion
(`lib.rs:602-611`, `become_primary` at `:479`), which reconciles nothing.

**The rule: positive evidence, never absence.** *Retire what the snapshot lacks* is the obvious fix and it is
wrong — absence is not proof of an ack. A promoted mirror with a replication gap never held fact 7; when the old
primary returns as secondary, that rule destroys an unacked fact. A transient primary restarted empty would wipe
the mirror's only copy. And it races a post, which allocates its id at `store.rs:147` and inserts at `:153`.

**PR A — R11-01 and R11-04.**

1. **The primary keeps a bounded memory of acked ids**, a range-compressed set in `BoardInner`, capped as the
   mirror's is (`lib.rs:265`). Recorded in `ack` (`store.rs:221`, under the lock it already holds) and in
   `discard` **whether or not the fact was present** (`:323-326`). Rebuilt at open — `fold_wal` returns the acked
   ids, lone `Ack`s included, which it ignores today (`wal.rs:517-522`). Compaction keeps a lone `Ack { id }` for
   the newest K, extending the trick at `wal.rs:389-398`. **No format change**; an older build folds them as
   no-ops.
2. **A trailer on the snapshot**, after the facts: `[u8 ext=1][u64 next_id][u32 n] n × ([u64 start][u32 len])`.
3. **The mirror, in `sync_from`:** add facts as today; for each tombstoned id, `note_mirror_ack(id)` then
   `store.discard(id)`, counting the removals; then `store.fence_past(next_id)`. The index is seeded from the
   restored store in `become_secondary`, which also stops a snapshot re-posting a restored fact (as
   `lib.rs:688-690` does today).
4. **`BoardStore::fence_past(n)`:** `next_id.fetch_max(n)`, and when it moves, persisted with a lone
   **`Claim { id: n - 1 }`**. `fold_wal` counts every record kind toward the high-water mark (`wal.rs:508-509`)
   and a `Claim` never changes liveness (`:523-524`) — so, unlike a lone `Ack`, it cannot kill a live fact
   whatever the record order.
5. The doc of `post_with_id` (`store.rs:168-169`): an issued id is never reissued, live or acked.

**PR B — the lost ack and the third node.** The mirror's existing loop (`lib.rs:545-553`) probes every few
`cap_refresh` with a snapshot request whose body is `[1]`, *digest only*; a new primary answers no facts, the
trailer, and `[u64 live_count][u64 xor-mix of live ids]`. A mismatch held for two probes runs a full `sync_from`.
An old primary ignores the body (`rpc.rs:304`) and returns a full snapshot, which is still correct. Every probe
carries `next_id`, so the fence is refreshed with no restart. When `admit` refuses a live `Post` because of acked
memory, it is counted and sets `mirror_gap` — detection only. Facts the primary cannot vouch for stay, as today,
counted (`mirror_unvouched`). The counters are accessors on `Blackboard`, not fields of `BoardStats`, which is a
public struct that is not `non_exhaustive` (`store.rs:55-65`).

**Rejected.** A high-water mark alone as the retire rule (infers an ack from absence); a new `digest` RPC kind
(needs a `companion_kind_scope` entry in core, `rpc.rs:407-448`, and an old primary times out where it could
degrade); a WAL v2 `Fence` record (an older build refuses the file, `wal.rs:212-217`); a full snapshot every
interval (the board is unbounded by default).

**Compatibility.** The snapshot response gains trailing bytes: an old mirror ignores them (`dec_facts_resp` stops
after n facts), and a new mirror facing an old primary sees no trailer and behaves as today. The request gains a
body an old primary ignores. `replicate` and WAL v1 are unchanged — lone `Ack` and `Claim` records are already
valid — and a downgrade is safe. Additive methods on `BoardStore` and `Blackboard`. One behaviour note: a mirror
now discards facts the primary reports acked.

**Invariants.** No new lock: the fields live in `BoardInner` and `MirrorIndex`, and the mirror takes the index
and then the store one after the other, never nested, as `rpc.rs:369-378` does. Apply-then-WAL kept: `discard`
applies and then appends (`store.rs:323-331`), and `fence_past` sets the atomic and then appends. No ack rung
changes; the page's *exactly-once is not built* stays true. No golden fixture covers the board's WAL
(`tests/fixtures/persistence/` holds `fixint-v1` and `identity-journal-v1`), and its format does not change.

**Tests, each seen failing first.**

| Test | Where | Asserts | On the unfixed code |
|---|---|---|---|
| `a_returning_mirror_retires_facts_completed_during_its_absence` | `mycelium-blackboard/tests/board_failover.rs` | the completed fact is not claimable after a promotion | claimed |
| `a_new_mirror_preserves_the_highest_allocated_fact_id_on_promotion` | same | the next id is above the last acked | `next == 1` |
| `tombstones_survive_reopen_and_compaction` | `wal.rs`, `store.rs` | the memory is rebuilt | new |
| `a_lone_claim_fences_without_killing_a_live_fact` | `wal.rs` | both record orders | new |
| `an_old_snapshot_without_a_trailer_still_applies`; `an_old_mirror_ignores_the_trailer` | `rpc.rs` | both directions of a mixed pair | controls |
| `a_snapshot_racing_a_post_never_discards_it` | `lib.rs` | the post survives | control for the rule |
| **`an_unacked_fact_the_primary_never_held_is_not_discarded`** | `lib.rs` | the guard against the absence rule | control |
| `a_lost_replicated_ack_is_reconciled_without_a_restart` (PR B) | `board_failover.rs` | one probe cycle retires it | stays |
| `a_lost_replicated_post_is_refetched` (PR B) | same | refetched | stays missing |
| `a_third_node_does_not_silently_refuse_a_new_fact` (PR B) | same | no reuse; the counter if one is forced | dropped silently |

**The tuple space has the same flaw, by reading, in three forms** — a new row, **ER6-T**, size M, not designed
further here and **not run**:

1. Compaction drops `Ack` records (`mycelium-tuple-space/src/store.rs:1409-1426`), so a mirror that was away for
   an ack and returns after the primary compacted is never told; its WAL-restored item is served after a
   promotion.
2. A transient primary's `state_chunk` is live `Put`s only (`store.rs:789-833`) — add-only, like the board's
   snapshot.
3. A restarted mirror's index is unseeded (`lib.rs:338`): a replicated `Ack` for a restored item finds no stage
   and is not applied (`lib.rs:949-953`), and a backfilled `Put` for a restored id is pushed a second time
   (`:943-944`).

Its id fence is sound. No existing test restarts a persistent mirror. The shape: seed the index at `init_store`,
keep recent lone `Ack`s through compaction, and emit `Ack` records for remembered ids in `state_chunk` — an
existing kind, so an old mirror decodes it.

**Documents.** `docs/features/blackboard.md:49-54` — what a failover now promises, and what is still *not built*:
an ack older than the tombstone memory, an ack not yet reconciled within one interval, and unvouched facts on a
returning node. `docs/operations/companions.md`; a `what-is-proven.md` row; `docs/plans/mycelium-blackboard.md`.

**Corrections from the re-check (rev 0.3) — the design above is amended by these, and where they differ these
win.**

1. **One acked set, in the store** (simpler shape). `MirrorIndex.acked` (`lib.rs:273`) and the proposed
   `BoardInner` set hold the same thing: keep one, in `BoardInner`, and have `post_with_id` refuse an id in it.
   That gives restart survival, removes the index seeding at `become_secondary` (two call sites, `lib.rs:347`,
   `:640`), and fixes the re-post at `lib.rs:688-690`.
2. **The fence must not become a tombstone.** Compaction rewrites a non-live high-water id as a lone `Ack`
   (`wal.rs:393-398`), so a fence persisted as `Claim { n - 1 }` would, after a compaction and a reopen, read as
   acked. Compaction keeps the high-water mark as a `Claim` unless that id is a known acked id; **tombstones come
   only from `Ack`s**.
3. **Kept tombstones must not kill a live fact.** Compaction writes Posts and then lone `Ack`s; with K tombstones,
   an id both tombstoned and live is rewritten `Post … Ack` and the next fold kills it. Tombstones are written
   *before* the Posts, or dropped for live ids, and `post_with_id` clears an id's tombstone. And the newest K come
   from the log's order: compaction folds under the WAL lock alone (lock-order row 28), never from `BoardInner`.
4. **A refused `admit` gets its own counter, not `mirror_gap`**, which is what the resync reads (`lib.rs:434-439`,
   `:550`); setting it for a refusal no resync can cure is a full snapshot every `cap_refresh`.
5. **PR B's digest is over vouched ids only, compared with a replication sequence the primary sends**: unvouched
   facts stay on the mirror by design and replication in flight differs at every probe, so "a mismatch held for two
   probes" would always be true.
6. **A tombstone is logged only on its first insertion** into the memory; a sync re-applies up to 100k without
   writing them again.
7. **The trailer goes on `snapshot` only**: `facts_to_bytes` and `dec_facts_resp` are shared with the client
   `read` (`rpc.rs:262`, `:306`; `lib.rs:807`). The snapshot is one frame, capped at 10 MiB
   (`mycelium-core/src/framing.rs:15`); a 100k-range trailer is up to 1.2 MB of it.
8. **`ack` takes its guard as a temporary** (`store.rs:221`), so recording the tombstone needs a small restructure.
9. **`BoardStore::discard` is public** (`lib.rs:60`); recording an absent id is a public behaviour change, said in
   the changelog.
10. **ER6 requires ER3.** Without it a transient primary restarted at 0 sends tombstones for its new life's ids and
    a mirror discards old-life facts with the same ids.
11. Documents add `docs/wiki/dev/companions/blackboard.md`, `tuple-space.md` and
    `docs/operations/admission-control.md:33`; lock-order row 27's use column gains the tombstones and the snapshot.
    The board's `companion_kind_scope` table is in `src/agent/http/authz.rs`, not `rpc.rs`.

**ER6-T, the re-check's verdicts (by reading).** All three forms **confirmed**, and a fourth: a lost ack with no
restart, since a re-drain fires only on `mirror_gap` (`lib.rs:416-421`, `:699-709`). **"Its id fence is sound" is
refuted:** `apply_records` fences only through `put_with_id`, and an `Ack`, a `Take` or a `Complete`'s `old_id`
does not (`lib.rs:948-957`). A primary that issued 0, 1, 2, acked 1 and 2 and compacted to `[Put 0, Ack 2]` is
mirrored with `next_id = 1`; after a promotion the mirror reissues id 1 — the tuple space's twin of R11-04. The
cheap fix: fence on every record id in `apply_records`, and end `state_chunk` with a lone `Ack { next_id - 1 }`.
ER3 masks it only when the mirror's fresh base is above the primary's ids. **The fence half is urgent and is built
with ER6-T's first PR; the rest of ER6-T is still reproduced before it is ranked (D6e).**

**Size: PR A M, PR B M; ER6-T M as its own row. After ER3; A before B. State: buildable (D6a–D6d, amended).**
**Risks:** the tombstone bound, and the WAL floor the kept lone `Ack`s add (13 bytes each).

## 9 · ER7 — keyed outputs do not share a slot *(R11-03, with R11-10)*

**What the code does.** `keyed_entries` is one slot per key (`mycelium-tuple-space/src/store.rs:52`).
`dispatch_keyed` inserts and bumps the depth unconditionally (`:437-438`, and the timed-out-waiter branch at
`:431-432`); `take_by_key` removes one entry and decrements once (`:455-456`). `put_keyed(k, a)` then
`put_keyed(k, b)` both return ids and log two `Put`s (`:383-392`); `a` is overwritten and the depth is 2. One take
leaves the depth at 1 for the life of the process, and puts are refused on that counter (`:233`, `:378`).
Reopening the WAL brings `a` back. `complete_keyed` has already removed its input and logged `Complete`
(`:562-576`) before the same dispatch.

**R11-10.** Producers add to `take_total` on a hot hand-off (`:254`, `:397`, `:548`, `:582`, `:617`) and the woken
taker adds again (`:346`, `:358`, `:477`, `:485`). The identity test (`:2729-2775`) only ever takes buffered items.

**Entry points** (`grep -n "keyed_entries\|keyed_waiters\|dispatch_keyed\|take_total\|hot_total"` over
`mycelium-tuple-space/src`). `dispatch_keyed` (`:405`) is called from `put_keyed` (`:394`), `complete_keyed`
(`:579`), `put_with_id` (`:612`, the mirror and replay) and **`requeue_expired` (`:678`) — not in the ticket:** a
keyed item whose lease expires re-queues over a newer item of the same key. **WAL replay has the same overwrite
and leak on reopen** (`:201`, `:205`). Also `take_by_key` (`:455`), `remove_queued` (`:633-636`), `state_chunk`
(`:807-811`). And the waiters (`:55`, `:414`, `:471`, `:491`): a second waiter on a key drops the first, whose
take then returns `Timeout` at once (`:480`), and `:491` removes whichever waiter is present, not its own, against
its comment.

**The semantics: a FIFO queue per key.** The documents promise a join — "claimed only by a `take_by_key` with the
same key … an invoice and its matching purchase order" (`lib.rs:1343-1346`); "keyed puts and takes add joins on a
key" (`docs/features/tuple-space.md:10`) — and nothing public says a key is unique. **A refusal cannot be the
rule:** replication and replay "must not drop" (`store.rs:587-590`), a requeue must put a keyed item back,
`complete_keyed` has already consumed its input, and a pre-check before the WAL append is a race between two
producers. The store must hold more than one item per key on four of its six paths whatever is decided, so a
queue is the only rule that is total.

**The change.**

- `keyed_entries` becomes a map to a `VecDeque<(u64, Bytes, Instant)>`: pushed at the back in `dispatch_keyed`
  and in replay (`:201`), popped at the front in `take_by_key`, the map entry removed when its queue empties;
  `remove_queued` and `state_chunk` adapted.
- `keyed_waiters` becomes a map to a `VecDeque` of senders, and `dispatch_keyed` the same loop as `dispatch`
  (`:272-307`): pop a waiter, register in flight, send; on a failed send undo and try the next; otherwise store. A
  timed-out taker leaves a dead sender, pruned on registration with `retain(|tx| !tx.is_closed())`. The removal at
  `:491` goes.
- **Counting:** `take_total` is incremented **once, where an item enters in flight** — inside `dispatch` and
  `dispatch_keyed` on a successful send, and at the buffered pops (`:335`, `:466`). The five producer-side and
  four woken-taker increments go. A requeue handed to a parked waiter is then counted, and `hot_total <=
  take_total` holds when a woken future is dropped.
- The docs at `lib.rs:1343-1347` and `store.rs:48-55`: same-key items queue in arrival order, and same-key
  waiters are served in arrival order.

**Rejected.** Refusing a second put under a live key (impossible on four paths); replace and account (silently
discards accepted, logged work); queueing the entries and leaving one waiter per key (two parked workers for a
key that now holds two items still lose one, with an early `Timeout`).

**Compatibility.** RPC and WAL unchanged — the WAL already logs every keyed `Put`, so a WAL holding two live
same-key records now recovers both, in id order (`store.rs:1251-1255`). An old mirror of a new primary keeps the
overwrite until it is upgraded. No public API, gateway or SDK change. Three behaviour changes for one
`deprecations.md` entry: a same-key put no longer displaces; a second same-key waiter no longer evicts the first;
`taken` falls to the true figure.

**Invariants.** No new lock; the stage-then-in-flight order (`store.rs:18-20`) is kept, with no I/O under the
stage lock. Apply-then-WAL untouched. `taken` is a counter, not a receipt, and no `floor_*` test pins it.

**Tests, each seen failing first.**

| Test | Where | Asserts | On the unfixed code |
|---|---|---|---|
| `two_outputs_under_one_key_are_both_claimable` | `mycelium-tuple-space/tests/keyed_join.rs` | through `put_keyed` and through `complete_keyed`: both taken in order, depth 0 after the drain, a watermark-2 stage accepts two more | one take, depth 1, `Backpressure` |
| `a_reopened_wal_with_two_same_key_items_serves_both` | same | both served | one |
| `direct_handoff_counts_each_item_once` | same | `(admitted, taken)` is `(2, 2)`, plain and keyed | taken is 3 |
| `metrics_accounting_identity`, extended | `store.rs` | parked successful takers, plain and keyed, and a requeue handed to a parked waiter | the identity breaks |
| `a_requeued_keyed_item_does_not_displace_a_newer_one` | `store.rs` | both remain | displaced |
| `a_mirror_keeps_two_same_key_records` | `store.rs` | through `put_with_id` | one |
| `two_waiters_on_one_key_are_both_served` | `store.rs` | both | the first times out at once |
| `a_timed_out_keyed_waiter_does_not_remove_another` | `store.rs` | the other waiter stays | removed |
| `depth_returns_to_zero_after_keyed_collisions` | `store.rs` | zero | leaks |

**Documents.** `docs/features/tuple-space.md` (one sentence on same-key ordering); `docs/guide/07-pipelines.md`
and `docs/operations/companions.md` (not read — checked in the PR); `docs/operations/admission-control.md` if it
defines `taken`; `deprecations.md`.

**Corrections from the re-check (rev 0.3).**

- **A cold key must not leak.** Removing `:491` with prune-on-registration leaves the map entry of a timed-out
  `take_by_key` on a key nobody touches again — unbounded with per-job keys. On a timeout: `rx.close()`, then
  `try_recv()`, then under the stage lock `retain(|tx| !tx.is_closed())`, and remove the entry if empty.
- **That `rx.close()` closes an existing race too.** After `try_recv` fails (`:483-488`, and `:356-364` for a plain
  take), `rx` is alive until return, so a dispatcher's send can still succeed and the item sits in flight with no
  owner until its lease expires (300 s by default). The plain take gets the same close.
- **A requeue handed to a parked waiter is counted once today**, by the woken taker; only producer-initiated
  hand-offs double-count. Counting once at the in-flight entry is consistent with `hot_total`, `metrics_snapshot`
  and `admission`; `taken` then counts deliveries, redeliveries included, so `taken <= admitted` is not an
  invariant — the docs say so (`docs/operations/admission-control.md:16-21`,
  `docs/plans/mycelium-tuple-space.md:654-664`). `take_total` and `hot_total` are also published to KV
  (`lib.rs:590-591`).
- **A requeued keyed item goes to the back of its key's queue**, as a plain requeue does; said in the doc.
- **The promise is stronger than cited:** `docs/guide/14-patterns-and-pitfalls.md:140-148` promises several items
  per key ("a donation's three partials") and several waiters per key; today that loses two of three partials.
  `docs/plans/v2-wsg-coordination.md:41` says "keyed waiters count too", which `take_by_key` does not do
  (`store.rs:469-472`) — this row makes the depth figure count them, or corrects that line; the PR says which.
- `tests/exposure_doors.rs:118-124` puts key `"k"` twice per fill; check its drain under a queue. There is no
  gateway route for `complete_keyed`, so that test uses the Rust API.

**Size S–M, one PR. Depends on nothing. State: buildable (D7a).**
**Risk:** dead waiters accumulating on a hot key, bounded by the prune.

## 10 · ER8 — a live log subscription delivers every entry once *(R8-01, with R8-09)*

**What the code does.** `subscribe_log` scans from `last_seen` and sets `last_seen = entry.hlc + 1`
(`mycelium-core/src/kv_handle.rs:565-566`) while the scan orders by `(hlc, key)` (`:534`). The gateway's SSE route
filters `r.hlc >= last_seen` and advances the same way (`src/agent/http/overlay.rs:692`, `:701`). A sibling at the
same stamp that replicates afterwards is never sent; nor is an append at a lower stamp that arrives late — a
lagging writer, a healed partition — which is the likelier case. Both loops await only `watcher.changed()`
(`kv_handle.rs:569`, `overlay.rs:709`), so a dropped receiver or a disconnected client is noticed only by a failed
send: on a quiet stream the task and its watch receiver stay, and the prefix-watcher map is walked on every apply
(`mycelium-core/src/store.rs:854-869`).

**Row E's fix, and what of it is reused.** `mycelium-core/src/log_cursor.rs` gives `LogRow { hlc, suffix, value }`,
`rows_after`, and a position `After { hlc, suffix }`, used by the group consumer (`kv_handle.rs:625-634`).
`rows_after` and `LogRow.suffix` are reused, as the scan and as each entry's identity. **The position is not**: a
single position skips whatever sorts before it — right for a persisted group offset, wrong for a live stream. Row
E's idle exit is a 100 ms `tokio::time::sleep` (`kv_handle.rs:636-638`); it is not copied.

**Entry points** (`grep -rnE "subscribe_log\b|subscribeLog|log/subscribe|rows_after|scan_log\("`). Live readers:
`KvHandle::subscribe_log` (`kv_handle.rs:555`) and `gw_overlay_log_subscribe` (`overlay.rs:671`), called by the
Python and TypeScript SDKs through the route. The group readers are out of scope; the snapshot readers
(`scan_log`, `gw_overlay_log_scan`, five sites in `mycelium-commitment`) are unaffected. No in-tree Rust caller of
`subscribe_log` exists outside tests and examples.

**The contract** (the parent plan's D10). Every live entry at or after `since` is delivered once per
subscription. The backlog and each batch are in `(hlc, key)` order. An entry that arrives late is delivered when
it arrives, so across batches the order is arrival order. `since` is a floor, not a resume token.

**The change.** A new type in `log_cursor.rs`:

```rust
pub struct LiveCursor { since: u64, delivered: HashSet<Arc<str>> }   // key suffixes
impl LiveCursor {
    pub fn new(since: u64) -> Self;
    /// Live rows at or after `since` not yet handed on, in (hlc, key) order.
    /// Forgets delivered suffixes that are no longer live.
    pub fn pending(&mut self, kv: &KvState, stream: &str) -> Vec<LogRow>;
    pub fn mark(&mut self, row: &LogRow);          // after the send succeeded
}
```

Both loops become: send what is pending, marking each row after its send succeeds; then select on `tx.closed()`
(R8-09), the watcher, and the node's shutdown (`ctx.shutdown_tx.subscribe()` in core, `HttpCtx::shutdown_rx` at
the gateway). **No timer**, so nothing is added to the sim-seams baseline. Memory is bounded by the number of live
entries of the stream at or after `since`, one suffix each, and `compact_log` shrinks it. Comparisons only, so a
crafted `ffff…` stamp cannot overflow and the `saturating_add` at `overlay.rs:697-701` goes.

**Rejected.** An `(hlc, key)` cursor (still loses late rows); a lateness window by HLC time (loses entries from a
partition healed after it); delivering from write notifications (the prefix watcher carries a counter, not keys,
`kv_handle.rs:393`); a local arrival sequence on store entries (a Layer I format change for one overlay).

**Compatibility.** No wire, key or signature change; the SSE payload is unchanged. Behaviour: a subscriber
receives entries it used to miss, and may see a stamp lower than the previous one — a `deprecations.md` entry. The
SDKs need no code change; their resume advice does: `entry.hlc + 1` is lossy, so resume from `entry.hlc` inclusive
and expect repeats.

**Invariants.** No new lock — the set is task-local. No papaya `compute`. No clock. Layer I untouched.

**Tests, each seen failing first.** All single-node and deterministic: the sibling keys are written directly with
`kv.set("log/s/{H:016x}/zz", …)`.

| Test | Asserts | On the unfixed code |
|---|---|---|
| `a_live_subscription_delivers_a_same_stamp_sibling_that_arrives_later` | the sibling at H arrives after H | never |
| `a_live_subscription_delivers_a_late_append_with_a_lower_stamp` | the entry at H−1 arrives | never |
| `each_entry_is_delivered_once_across_rescans`; `since_is_a_floor` | controls | pass |
| `the_delivered_set_forgets_compacted_entries` (`log_cursor.rs`) | the set shrinks after `compact_log` | new type |
| `dropping_an_idle_log_receiver_ends_its_task` | the prefix sender's receiver count reaches 0 with no append | stays 1 |
| `a_log_subscription_ends_at_shutdown` (`src/lib_tests.rs`) | the task is gone | stays |
| a two-node test with sampled stamps | first, second and sentinel all arrive | the second is missing |
| gateway (`src/agent/http/remainder_tests.rs`): the sibling and late-lower cases over SSE | both arrive | missing |
| gateway: `a_disconnected_idle_log_stream_releases_its_watcher` | receiver count 0 | stays 1 |
| a crafted `log/s/ffffffffffffffff/x` entry | does not reset or stall the stream | keeps the pin at `overlay.rs:697-700` |

The SDKs' live suites stay green (`mycelium-ts/tests/live/gateway.test.ts:221`,
`mycelium-py/tests/live/test_gateway.py:301`).

**Documents.** **No feature page covers the log overlay** — a grep of `docs/features` for
`subscribe_log|overlay/log` returns nothing, and the registry has no entry — so under rule 5 the PR adds one or
says why not (D10a). The doc at `kv_handle.rs:550-554`; the false comment at `overlay.rs:688`; `log_cursor.rs`;
`docs/wiki/dev/architecture/runtime-invariants.md` near `:559` (the live contract, and the group consumer's
remaining limit); `docs/guide/04-consensus.md` and `10-language-bridges.md`; the SDK docstrings
(`agent.ts:1359-1362`, `agent.py:1839`); `deprecations.md`.

**Size M, one PR for core and gateway, which share `LiveCursor`. Depends on nothing; ER17 of the parent plan
would cut the rescans a re-applied tombstone causes. State: buildable (D10 and D10a–D10c).**
**Risks:** memory on a very large uncompacted stream; a consumer that assumed stamps only rise.

## 11 · ER9 — a governed group's `gcap/` follows its membership *(R10-01)*

**What the code does.** `reconcile_emergent_groups` removes governor-owned groups from `want_joined`
(`src/agent/emergent_groups.rs:209-210`) and from the leave sweep (`:253-254`). The join branch fuses the `grp/`
write and the projection's spawn (`:219-227`); the leave branch fuses the `grp/` tombstone and dropping the
projection (`:257-260`). Excluding one excludes both. `spawn_group_membership` (`:268`) is the only writer of
`gcap/` (`:314`, `:321-337`) and of the `requires` opacity keys (`:317`, `:338-355`); the governor's only act is
`emit_membership` (`membership_governor.rs:345`); wiring reads only `gcap/` (`wiring.rs:135-159`), and so does
`demand_snapshot` (`demand.rs:58-69`). The watcher wakes on `cap-group/` and `cap/{self}/`
(`lifecycle.rs:998-1004`), never on `grp/` or the membership intents.

The node joins `south` emergently and projects; an intent drains it and the governor tombstones
`grp/south/self`; the watcher keeps the projection, whose task re-asserts `gcap/` every 60 s (`:396-399`);
`north`, governed from the start, is joined by the governor and never projected. Dispatch to `south` reports a
send to an empty group; `north` is `Unwired`.

**Siblings.** The `requires` opacity is the same task: never tracked for a governed joiner, never cleared for a
governed leaver. Electorate groups (`:147-149`, added to the same set by #601) never project `provides`. After an
intent evaporates, the group is in `joined`, so `:219` skips `emit_membership` — the node projects and is not back
in `grp/`. And three other doors move a governed group's `grp/` and never touch a projection: the govern routes
(`src/agent/http/govern.rs:498`, `:698`), in-process `join_group` and `leave_group`
(`mycelium-core/src/mesh_handle.rs:100-117`), and a peer's write of `grp/{g}/{this}`
(`mycelium-core/src/connection.rs:1147-1160`).

**Entry points** (`grep -rn -E 'emit_membership|spawn_group_membership|governor_owned_groups|"gcap/|gcap/\{'`,
`'grp_prefix|"grp/|grp/\{'`, `'group-req'` over `src` and `mycelium-core/src`). `gcap/` is written only at
`emergent_groups.rs:321-337` and tombstoned at `:428-437` and in the shutdown sweep (`lifecycle.rs:1493`); read at
`wiring.rs:135`, `demand.rs:58`, the watch subscriptions (`capability_handle.rs:483`, `:554`) and the gateway's key
listing.

**The change. The watcher reacts to membership for governed groups; the governor stays unaware of projections.**
"Am I a member" is split from "do I project":

1. `governor_owned` is computed as now. For each governed group with a definition, `member` is *`grp/{g}/{self}`
   is live in the store* — the LWW truth, the read `connection.rs:1157-1159` uses.
2. `want_projected = want_joined_emergent ∪ { g governed : member, and the definition's filter matches own
   caps }`.
3. Emergent groups keep today's branches. For a governed group: wanted and not joined — spawn the projection
   only, no `emit_membership`; joined and not wanted — remove it only. The task then tombstones its `gcap/` keys
   and clears its opacity keys (`:428-442`); **that is the tombstone on a drain, and it already exists**. A changed
   definition rebuilds, as at `:229-244`.
4. **Evaporation.** A task-local `was_governed` set across passes: for a group that left the governed set and
   matches the filter, `emit_membership(join)` when `grp/{g}/{self}` is not live, even if already in `joined`.
   Restricted to the transition, so an emergent group the application left by hand is not rejoined.
5. **Wake sources** (`lifecycle.rs:998-1004`): a predicate subscription on `grp/` for keys ending in `/{self}`,
   and one on the membership intents' prefix, both into the existing debounce loop. **No new timer** — every
   refresh of an own advertisement already wakes the watcher.
6. **Eligibility:** a governed projection requires the filter match (D9a). The governor only joins eligible
   nodes, but the govern route and `join_group` do not check, and the governor never removes a member that stopped
   matching.
7. One shared function for "governed" in place of the two of §1 (D9c); the module doc (`:24-29`) and the comments
   at `:206-208`, `:251-252` are corrected.

**A second PR — the readers check membership** (D9b). `wiring_snapshot` and `demand_snapshot` ignore a `gcap/`
contributor that is not a live member of `grp/{group}/`, through one helper. It fixes dispatch at upgraded readers
while older drained nodes keep re-asserting their projection, which is the rolling-upgrade window. It adds no
security — `grp/` is itself unsigned — and it needs the wiring watchers to wake on `grp/` too.

**Rejected.** The governor projecting when it writes `grp/` (misses the routes, `join_group`, electorate groups
and remote writes, and needs the `joined` map shared between two tasks — a lock); wiring reading `grp/` in place
of `gcap/` (loses the `provides` attributes and the ranking); a periodic reconcile (a new seam timer for no gain).

**Owner-signed records.** `cap-group/` and `gcap/` are in the inventory at
`docs/wiki/dev/owner-signed-records.md:240`, `grp/` at `:215`, the intent at `:224`, all *Does not hold*. ER9
changes no status. It does newly make a forged `grp/{g}/{victim}` cause the victim to project for a governed group
(an emergent forced join already did), and a forged drain remove a projection; both are added to rows `:215` and
`:240`. If the second PR ships, "a contributor is not checked against `grp/`" is reworded.

**Compatibility.** No key shape or public API change. In a mixed fleet an older governed-joined node still does
not project and an older drained node still does, until upgraded — the upgrade note says so, and the second PR
covers the readers. A `deprecations.md` entry: a governed member now projects `provides` and tracks `requires`
opacity; a drained member stops; an ineligible forced member does not project.

**Invariants.** No lock — both sets are task-local. Layer I untouched: the watcher reads `grp/`, and
`apply_and_notify` gains no guard. Individual-scope forwarding untouched. No new timer; the pass keeps its single
`now_ms()` read (`:197`). More wakes mean more passes, and so more recorded wall reads: **whether any recorded
corpus includes a governed group was not determined, and is checked before merge.**

**Tests, each seen failing first** (`src/lib_tests.rs`, beside
`test_membership_intent_governs_against_emergent_autojoin` at `:1000`).

| Test | Asserts | On the unfixed code |
|---|---|---|
| `a_governed_groups_projection_follows_a_drain_and_a_join` | `gcap/south/…` tombstoned, `gcap/north/…` present; `south` is `Unwired`, `north` is sent to and received | the reverse |
| `a_drained_member_clears_its_group_requirement_opacity`; `a_governed_joiner_goes_opaque_on_an_unmet_group_requirement` | the opacity follows | it does not |
| `a_node_joined_through_the_govern_route_projects`, and the leave | the route's door | no projection |
| `an_electorate_group_member_projects_its_provides` | projected | not |
| `after_an_intent_evaporates_a_projecting_node_is_back_in_the_roster` | `grp/` restored | absent |
| `a_governed_member_that_does_not_match_the_filter_does_not_project` | no `gcap/` | new rule |
| `an_emergent_group_left_by_hand_is_not_rejoined` | control for item 4 | passes |
| `test_membership_governor_converges_to_min` (`:952`) and `:1000` (existing) | the governor keeps authority over `grp/` | — |
| `a_projection_from_a_non_member_is_not_a_group_provider` (PR 2; `wiring.rs`, `demand.rs`) | ignored | counted |

**Documents.** `docs/features/governed-membership.md` (what a governed member projects, under *Guarantees* and
*Not built*); `capability-discovery.md` where it describes groups; `docs/guide/02-capabilities.md:366-378`;
`owner-signed-records.md` rows `:215`, `:240`; `src/lib.rs:92-95`; `deprecations.md`.

**Size M, one PR; the readers' check S–M. Independent of every other row. State: buildable (D9a–D9c).** *Not built:* the second PR (D9b): `wiring_snapshot`/`demand_snapshot` do not check a `gcap/` contributor against `grp/`; `a_projection_from_a_non_member_is_not_a_group_provider` is not written; ER9-F1 waits on it.

## 12 · What every reviewer checks

Beyond the row's own tests, the independent reviewer of each PR:

- re-runs the row's grep and confirms no entry point was added since `01bb75b2`;
- reads the reviewer's reproduction for the ticket and confirms the fail-first test covers its sequence;
- checks the feature page and the registry entry (rule 5), and the `deprecations.md` entry where the row names one;
- for ER2 and ER9, confirms the replay corpora still replay with no re-record, or that the re-record is stated;
- for ER4 and ER5, confirms lock-order row 21's text and that nothing is held across an await.

## 13 · Decisions — taken 2026-11-27 by delegation

The maintainer delegated these on 2026-11-27: *decide as recommended, provided the recommendation is consistent
with the architectural objectives and with a Promise approach.* Each was therefore put to two tests before it was
taken. **The architecture:** a library and not a platform; no coordinator; detection, not prevention, at Layer I;
an ack names its rung and nothing above it; a security-bearing record is checked where it is read. **The promise:**
an agent promises only its own behaviour; the library does not promise on behalf of an application or a peer it
does not control; nothing is promised that is not kept; and the party relying on a promise assesses it — counts
what was broken — rather than the library enforcing it on another's behalf. The last column is the test's result.

Decisions of the parent plan keep their numbers there (D2, D9, D10, D14) and are repeated where a row turns on
them. The re-check of ER3, ER6 and ER7 (rev 0.3) kept D3a and D6a–D6c, amended D6d, and changed ER6's design (§8).

| # | Row | Decision | Against the two tests |
|---|---|---|---|
| D9 | ER1 | The log route's key shape; the old shape read with no removal date. | The sender names itself in a key it writes. The sender stays unauthenticated — a claim the receiver assesses, as the page's *Not built* says. |
| D9′ | ER1 | R7-03 rides with ER1, mailbox only. A `/` in a mailbox kind is refused at `deliver` in a follow-up. | The delete's rung is said as it is: queued to the WAL, not synced. |
| D14 | ER2 | The writer replaces its own entry when no reader would count it; no operator route. | A node corrects only its own record; another node's poisoned entry is ignored, not overwritten. |
| D14b | ER2 | `sched.run` goes to revision 2; the phase and clock-step cases are named in the changelog as fixed. | The rule changed, so its revision says so. |
| D3a | ER3 | A fresh id space starts from the wall clock, with the limit named on the page and in `what-is-proven.md`. The lineage design is not built. | The id space promises *I do not reissue an id* about its own behaviour, and names the one assumption under which it holds; a durable space does not need it. A destination's `Replayed` is the destination's promise, and stops being broken by an issuer's reuse. |
| D6a | ER6 | The primary's tombstones retire a mirror's fact; absence from a snapshot retires nothing. | The mirror acts on what the primary says it did, never on what it did not say. |
| D6b | ER6 | Compaction keeps 16 384 tombstones. | A bound that is stated; an ack older than it is under *Not built*. |
| D6c | ER6 | A fact the primary cannot vouch for is kept and counted. | Detection, not prevention: nothing is destroyed on no one's word. |
| D6d | ER6 | The fence is persisted as a lone `Claim`; no WAL v2; compaction keeps it a `Claim` unless the id is known acked (rev 0.3). | No format change, and a downgrade stays safe; a fence never reads as a tombstone. |
| D6e | ER6-T | Reproduced before it is ranked. | Nothing is claimed about it until it is observed. |
| D7a | ER7 | A queue per key, for entries and for waiters. | A put that was accepted and logged is kept: the store does not break its own acceptance. |
| D4a | ER4 | Upgrades are retire-then-replace, in a separate PR after ER4; a build is retired only while a trusted replacement line is present. | A node promises one build per name. Another member's tombstone of the old line alone retires nothing — no member imposes a retirement. |
| D4b | ER4 | R17-01: the conflict is named now; aliasing later. | Said aloud in place of a wrong `already_hosted`. |
| D5a | ER5 | `stop()` does not wait for installs in flight. | The `closed` flag keeps a late install from advertising: nothing is promised after the stop. |
| D5b | ER5 | `serve_artifacts` keeps its return type; its doc is corrected. | The sentence matches the behaviour. |
| D5c | ER5 | Calls queued at a retiring build are dropped unanswered, and the page says so. | The caller sees a timeout — *unknown*, never a negative — and assesses. |
| D10 | ER8 | Every entry once; late arrivals out of stamp order, said so. | Arrival order is what a node can promise. |
| D10a | ER8 | The log overlay gets a feature page. | Rule 5; a feature with no page promises nothing an adopter can read. |
| D10b | ER8 | No cap on the delivered set now, the bound documented; an SSE `id` with the SDKs later; the closed sender is not evicted in this PR. | — |
| D10c | ER8 | The group consumer's late-row loss gets a `what-is-proven.md` row. | A limit that is known is stated. |
| D9a | ER9 | A governed projection requires the filter match. | `gcap/` is the node's own statement of what it provides; a join made for it by an intent, a route or a peer's write does not make it state what is not so. |
| D9b | ER9 | The readers' membership check ships as a second PR. | The reader assesses a projection against membership before relying on it. |
| D9c | ER9 | One shared definition of "governed". | — |

**What ER9 leaves, said here.** With this row a forged `grp/{g}/{victim}` makes the victim project for a governed
group, as a forced emergent join already does: another member's write induces a node to state a promise. The
statement is still true of the node (D9a) and is written by the node's own task, so it is not a promise made on
its behalf — but `grp/` is unsigned, and the inventory rows of `owner-signed-records.md` say so. Signing it is the
critique plan's work, not this row's.

## 14 · What is open

- **ER3, ER6 and ER7 were designed without a shell and re-checked with one** (rev 0.3): the citations held; the
  corrections are in each row's *Corrections* paragraph. ER6's are design changes, and ER6 now follows ER3.
- **ER6-T is confirmed by reading in four forms, and the tuple space's id fence is refuted by reading**; no one has
  reproduced either.
- *(rev 0.3; superseded by the status line)* **Nothing was built or run.** Every failing-first claim in the tables above is a prediction from reading.
- **Not determined by reading**, by row: ER1 — (whether a `NodeId` can hold `/` is now determined: it cannot, §3) whether the bare
  `{hlc:016x}` grant request id at `state_machine.rs:602` can collide across nodes; ER2 — whether the replay
  corpus pins `sched.run`'s revision; ER4 — what a second MCP tool registration under one name does to calls in
  flight; ER5 — the mirror task's lifetime; ER8 — whether the check-then-subscribe window at
  `kv_handle.rs:401-403` is reachable; ER9 — whether a recorded corpus includes a governed group.
- **The parent plan was corrected** in its rev 0.2 (2026-11-27): the phase change (ER2), the lock note (ER4), the
  retire rule and the new row ER6-T (ER6), the two extra overwrite paths (ER7), and the `runtime-invariants.md`
  citation for row E.

### Found while building (2026-11-27/28), queued as follow-ups

- **ER8-F1 — the per-key subscribe has the same check-then-subscribe window** that ER8 closed for prefixes
  (`KvHandle::subscribe`, `mycelium-core/src/kv_handle.rs:431-455`; `ops::kv_subscribe`, `ops.rs:275-294`): a receiver
  can attach to a sender an evictor (`apply_and_notify`'s per-key conditional remove, the GC tick at
  `src/agent/tasks.rs`) has just removed, and then ends or goes stale. Confirmed real by ER8's reviewer. The prefix
  fix does not drop in: the per-key map holds a bare `watch::Sender`, so it needs `Arc`-wrapped values (then the
  same `ptr_eq` confirm in a `compute`) or a generation id. Tier 2.
- **ER8 answered §14's question:** the prefix window was reachable; closed in `7b46d6be` with a deterministic test.
- **ER2-F1 — a node whose wall clock steps back by more than about three lease refreshes goes silent** for the
  length of the step (`CapEntry::is_fresh` reads its own candidacy as future-stamped). General capability-freshness
  behaviour, not ER2's; to be checked against `docs/operations/what-is-proven.md` and ranked.
- **ER1, from review:** a `NodeId` cannot hold `/` (determined, §3).
- **ER5-F1 (pre-existing, narrowed by ER5 PR 1):** a stale install's receiver is registered and its loop spawned
  (`mycelium-wasm-host/src/runtime.rs:682`, `:704`) before the completion hold, so a late install that finds the
  provisioner closed or the token foreign serves for the moment before `retire`/`uninstall`. Closing it needs gated
  activation — a defaulted `Installed::activate` the completion hold sends — not the trait split ER4 rejected.
- **ER5-F2 (pre-existing):** a blob withdraw-then-re-reserve of one artifact: the stale completion's `uninstall`
  removes `{place}/{hex}`, the file the new reservation placed; it goes Live with no file until the next probe.
- **For ER4 (from ER5's review):** check `closed` inside the reservation hold beside `NameHeld`
  (`provisioner.rs:800-810`), not only through `provision_round`'s early return; keep the failed-install removal
  (token-ours only, `:928-933`) releasing the name; `NameHeld` is per provisioner and does not close ER5-F1 — say so
  on `demand-provisioning.md`; add the name check to lock-order row 21's sites; no await in the hold.
- **ER9-F1 (from review):** three more "governed" readers keep their own reading — `declared_electorate_min`
  (`src/agent/helpers.rs:100-110`, by key, own TTL), `detect_governed_group_conflicts` (`emergent.rs:118`) and
  `governed_group_statuses` (`emergent.rs:803`, inline freshness). Fold into `governed_groups` with ER9 PR 2.
- **ER9-F2 (pre-existing):** a definition rebuild's old task tombstones after the new task's first write
  (`emergent_groups.rs:258-266`; the debounce loop does not select on `cancel_rx`), so the projection can vanish
  for up to 60 s; an own capability that ages out sends no wake; `grp/` liveness differs between the watcher
  (`Some(..)`) and the governor (non-empty).
- **Decisions taken by delegation in ER9's review (2026-11-28):** (a) a projection is the node's promise that it is
  a member, so an emergent group's projection is gated on `grp/{g}/{self}` too, and a group seen left is not
  rejoined — the node promises only what it keeps; (b) a governed or electorate member's group-requirement opacity
  stays and reaches consensus under the operator's opt-in `abstain_when_opaque` — it is the node's true statement
  about itself, and suppressing it would hide that; documented, not changed.
- **For ER6 and ER6-T (from ER3's review):** ER3 masks R11-04 and the tuple fence gap whenever the mirror's store
  is created after the primary's (its base is larger), so the reproductions must create the mirror first, or reset
  `LAST_FRESH_BASE` under `#[cfg(test)]`; assert relative to ids, never `next == 1`. Test `fence_past(n)` with `n`
  below the mirror's base. Acked-id sets stay sets or range-compressed — ids across lives jump by ~elapsed ms × 1024,
  so a dense range or bitmap blows up. A lone persisted `Claim` gives a fresh WAL history (fences at max+1, D3a).
- **ER3-F1 (pre-existing):** two primaries of one namespace with no history starting in the same millisecond issue
  the same ids (no process discriminator); `fetch_max(id + 1)` overflows on a wire id of `u64::MAX` (tuple
  `store.rs:601`, board `store.rs:205`); under `sim`, the static must be reset per kernel before a corpus includes a
  companion.
- **D14b amended by delegation (ER2's review, 2026-11-28):** the clock-step-back case is **not** named as fixed. On
  the reachable paths (store replay, peer) the entry keeps its original stamp: within `max_clock_drift_ms` the
  node is silent until its clock catches up; beyond it the replacement loses LWW and the old re-run persists — the
  general `#far-future-stamp-holds-its-key` row, which needs a Layer I change. Promise test: nothing promised that
  is not kept. ER2 fixes the poisoned entry written by another member, the lengthened period and the phase skip
  (for slot numbers; destination dedup still keys by slot). `sched.missed` also moves to revision 2 — a deviation
  from D14b's text, kept because its input text and R6-05 behaviour changed.
- **Deferred until the urgent and medium rows are worked (the maintainer, 2026-11-28):** formalising the
  adversarial review (a repo template, a weekly sweep on `main`) and a Quint model-based-testing pilot (tuple-space
  keyed queue, KV prefix scan, schedule last-run; traces committed as fixtures, models written from the feature
  page, not the code). Both proposed in-session; neither started.
- **ER9-F3 (pre-existing, ordering changed by ER9 round 1):** when the filter stops matching for a group in `left`,
  `left.retain` runs before `to_drop`, which writes a fresh departure for a membership already gone; if the
  application joined by hand in the same window, that tombstone wins LWW over the join (`emergent_groups.rs:247`,
  `:316-318`).
- **ER5-F3 (pre-existing):** every loading tier in a namespace advertises the same key, `cap/{node}/{ns}/loading`,
  so a stopped tier's late tombstone (written by its persist task) can mask a live sibling's step — a
  withdraw-then-re-reserve, or two concurrent installs in one namespace — until the sibling's next step or refresh.
- **SF-1 (found 2026-11-28, pre-existing since #822, blocks CI on every PR ~1 run in 11):** a ticketed caller of the
  identity fold (`refresh_answers`, `refresh_through` → `revoke_key`, `change_roots`' wait, `client_cert`) that
  finds `running` clear becomes `SingleFlight::run`'s holder and loops while `again` is set; any frequent asker
  keeps it there, so its own answered ticket is never returned. The mirror image of #822's livelock. Root-caused by
  sampling a hung run on `01bb75b2` (`succession_tests.rs` `tickets_are_answered_under_a_busy_fold_and_changing_roots`;
  8 CI failures before ER8, one on `main`). Being fixed on `single-flight-drafted-waiter`: askers ask; a runner folds.
- **FL-1 (new flake, not ER7's; for `post-360-hardening.md` §3.6):** `mycelium-tuple-space/tests/failover.rs`
  `client_ops_wait_for_discovery_under_default_config` failed once under load with "agents never peered" in
  `wait_peered` (`failover.rs:50-57`, a 20 s deadline), before any `TupleSpace` exists: two bare `GossipAgent`s with
  SWIM off did not see each other. Not in §3.6, `what-is-proven.md` or the testing pages; no CI hit in the 15 latest
  failed runs. A load-sensitive peering deadline in gossip bootstrap — root-cause, do not widen.
- **ER7, review round 2 (decision by delegation):** front-on-undo is kept; concurrent undone hand-offs may come back
  reversed relative to each other, stated as a limit rather than fixed with a per-stage sequence number (the second
  review round on this one choice; simplify, do not add mechanism).
- **ER4-F1 (made worse by ER4; follow-up row):** no install is bounded — the HTTP source's client has no timeout
  (`mycelium-wasm-host/src/http_source.rs:192`) and neither the runtime nor the provisioner sets a deadline — so a
  pull that never completes now holds `{ns}/{name}` on that node until restart, and every sibling digest defers
  `capability_already_held`. Fix: a bounded install deadline through `sim_seam`, failing the install and freeing the
  name. Tier 2, next after ER10.
- **ER5-F1, reachable form (from ER4's review):** across provisioners at a stem restart (D5a: `stop()` does not
  wait for installs in flight). The old install finishes after the new stem's `tool/x` is live, re-registers
  `tools/x/{node}` under a newer HLC, sees `closed`, retires, and its `McpToolHandle` drop tombstones the key — the
  live tool is undiscoverable for good (written once, never refreshed). Within one provisioner no production path
  withdraws an `Installing` entry.
- **For ER10 (from ER4's review):** two registrations of one tool name share one `tools/{name}/{node}` key, written
  once and never refreshed; whichever drops first tombstones it for both; two tool loops on `MCP_INVOKE` both serve
  a matching name. Smallest fix, covering ER5-F1's stem path and D4a too: `register_tool` keeps its write's HLC, and
  `run_mcp_tool_task` tombstones at exit only if the key still carries that stamp (`src/agent/mcp_handle.rs:166`,
  `src/agent/mcp.rs:214`). D4a's retire must retire Live entries only and carry this in the same PR.
- **ER4-F2 (pre-existing):** a capability literally named `x.shadow` collides with `x`'s shadow (`shadow_name`,
  `provisioner.rs:177`) — since ER4 they block each other rather than double-dispatch; refuse catalogue names ending
  `.shadow`. And an install task that panics outside `spawn_blocking` leaves its entry `Installing` — since ER4 it
  also holds the name.
- **FL-2 (flake, not ER4's):** `agent::lock_lifecycle_api_tests::row13_a_release_ends_an_adopted_recommit` ("the
  re-commit is the top") failed once in a full `test-frame-filter` lib run on ER4's branch (no `src/` change), and
  passed twice alone. Root-cause; do not widen.
- **ER6, review round 1 (decisions by delegation, 2026-11-28):** the snapshot trailer is bounded (summed run
  lengths ≤ `TOMBSTONE_MEMORY`, `next_id` < 2^53); a refused-and-live id is folded into the mirror's digest so it
  cannot drive a resync loop; and under steady writes the probe syncs after K consecutive mismatches regardless of
  the replication sequence, with the repair bound stated — the simpler fix, not a per-replicate sequence on the wire.
  Pre-existing and left: `replicate` and `snapshot` answers are not tied to the elected primary.
- **SF-1, review (2026-11-28):** an explicit-state model checker (SC, every interleaving, up to 1.1M states)
  found no lost request, no second runner and no hang in `run_for`'s hand-over, reproduced the drafted-waiter cycle
  on the old code, and caught two planted protocol bugs; loom 0.7 proved unusable for this handshake (it models
  `SeqCst` as `AcqRel`). Model: session scratchpad `sfrev/sfmodel.py` — worth committing as a test asset if the
  pattern recurs. The nested-call hang is being closed with a thread-local held set.
- **SF-F1 (pre-existing):** a panicking pass loses a pending request (documented, `single_flight.rs:39-40`);
  `gw_identity_revoke` (`src/agent/http/compliance.rs:145`) calls `refresh_through` synchronously on a tokio worker
  and spins until answered; `revocation::refresh_once`'s last `return false` neither answers nor asks again,
  relying on the change of roots to ask.
- **ER6-F1 (cost, follow-up):** on a board that both posts and acks under steady load, an `Ack` in flight during a
  digest-triggered sync counts as a repair and resets the threshold to 4, so the back-off rarely engages — about one
  whole-board snapshot per mirror every 4 probes. Fix: decide the threshold at the next probe, not counting a
  retired id whose replicated `Ack` arrives after the sync. Stated on `docs/features/blackboard.md`.
- **ER10, review (2026-11-28):** round 1 found nothing important; five nits (opacity tracked the oldest filter
  while the record carries the newest; an unwritable replacement took the name; unit-file docs and the
  `semantic_coordination/agent-b.toml` example; lock-order row 83 also under row 22; the API wording) fixed in round 1.
  A stress test (8 threads × 200 register/drop, random orders) kept the oldest live holder's value every run.
- **ER10-F1 (pre-existing):** `register_written` (MCP) does not pass the soft-state gate, so a tool registered after
  the shutdown sweep is written live; successor writes and tombstones for `tools/` are not handed to the WAL while the
  first `register_written` is, so crash replay restores the last WAL'd schema.
- **ER10-F2 (scope):** `gcap/` has the same shape (ER9-F2) — route it through `HeldKey`; `cap-group/{g}` is fixed only
  within one node; the 422 for two editions is per request, not across unit files or doors; `declare.rs` still
  retracts before it redeclares, which ER10 now makes safe to reverse; `wire-check` could flag two editions.
- **ER5-F3, likely softened by ER10 (untested):** since ER10, the loading tier's withdrawal of its previous step
  writes nothing over a newer registration, so a stopped tier probably no longer masks a sibling's
  `cap/{node}/{ns}/loading`; add a test before closing. Stale comment at `provisioner.rs:946` ("tombstone the
  previous step first") to fix with ER5's next PR.
- **ER10 broke main's `schedule_replay` (2026-11-28), found after merge:** registering at call time moved the
  persist task's first tick two wall reads earlier, so the y2 corpus diverged at seq 111; decisions unchanged.
  Re-recorded in the open (branch `fix-schedule-replay-er10`). Lesson for the gates: a change to
  `run_kv_persist_task`, or any periodic loop's start, runs the replay corpora (`--features sim` tests under `tests/`)
  locally; and the ten urgent PRs were merged before their CI finished (a merge script whose pending-check grep
  errored) — CI on `main` caught this, a PR's own run would have.
- **Urgent follow-ups as two PRs (agreed 2026-11-28; decisions delegated, each checked against the architecture
  and Promise Theory):** E1 · WASM host — ER4-F1 (a bounded install deadline through `sim_seam`, failing the install
  and freeing the name), ER4-F2 (refuse catalogue names ending `.shadow`; a panicking install task releases its
  entry), ER5-F2 (a stale completion's `uninstall` removes only the file its own reservation placed), ER5-F3 (a test),
  ER5-F1's remainder (**decided:** a defaulted `Installed::activate` that the completion hold calls, so a stale
  install never serves — the install promises to serve only once its own reservation is confirmed). E2 · core and
  root — ER8-F1 (per-key subscribe: `Arc`-wrapped senders and the `ptr_eq` confirm in `compute`), ER9-F2 (route
  `gcap/` through `HeldKey`; the debounce loop selects on cancel), ER9-F3 (no fresh departure for a membership
  already gone), ER10-F1 (MCP registration through the soft-state gate; `tools/` successor writes and tombstones to
  the WAL), SF-F1's executor block (`gw_identity_revoke` off the tokio worker), ER3-F1 (`checked_add` on a wire id;
  **decided:** a random per-process discriminator in a fresh id base, so two primaries started in one millisecond do
  not collide — each node promises only ids it can tell apart from another's). **Decided: ER2-F1 stays a stated
  limit** until the Layer I far-future-stamp work (`#far-future-stamp-holds-its-key`): a Layer I write guard is
  prevention, against *detection, not prevention*.
- **Decisions by delegation on resume (2026-11-28):** R10-06 (ER33's draw counter) is built and the seed-recorded
  corpora re-recorded in the open — the plan already said a fix changes every seeded draw; re-recording stops if a
  decision, not only a draw, changes. Bucket A's F1: a node clears its own opacity marks at start and its watcher
  re-derives them — it states only what it observes now (another node's marks are never touched). ER3-F1's
  overlap after ~340 ids stays a stated limit (no stride): it needs two primaries of one namespace started in one
  millisecond and a healed split-brain. ER10-F1's gate half ships from E2 (`933f9d23`); bucket A drops its copy.

### FL-3 (found 2026-11-29, bucket C): a reason gateway test fails locally, passes in CI
`mycelium-reason/tests/gateway.rs:1913` `a_client_route_passes_over_a_provider_whose_marker_is_not_held` fails 4/4 on
this machine under `llm,gateway,ollama,knowledge` (± `compliance`), on base `5f081b26` and on bucket C alike: the route
answers 200 `echo: hi` where `404 no_provider` is expected after the caller-context marker is deleted. main CI (83c74919)
passed it with the same reason code. Suspected: the marker is re-written before the route call (timing-dependent).
Not root-caused; a bug report, not a timeout to widen.

### call_soak bound 1, recurring (2026-11-29)
`agent::call_soak_tests::a_thousand_cancellable_calls_half_cancelled_while_running_all_reconcile` failed bound 1 in CI
on #852 (2138 ms, call 563, A2a) and #854 (2415 ms, call 601, A2a) within the same hour; main's last three runs passed.
In both, the revocation was signed within 12 ms of the cancel and the provider confirmed its stop within ~15 ms of
being asked; the time is between the revocation and **the stop being asked at the provider** (+2137 / +2405 ms) — the
forwarding leg, on the A2a lane. Neither branch touches that path. Re-run, not widened; the forwarding delay under a
loaded runner is the bug to root-cause (the known-flake entry in BRIEF-MEDIUM).
- Fourth failure, #858 (wiki-only, 2026-11-29 14:39): 2430 ms, call 589, lane **Both**, revocation signed +0 ms, stop
  asked at the provider +2421 ms. So not A2a-specific: the forwarding leg from the revoking checkpoint to the
  provider's stop request is ~2.1–3.2 s under CI load in 4 of ~9 runs today (#852 ×2, #854, #858). Main's own runs
  passed. Also failing once on #852: `lib_tests::a_carrier_with_the_switch_off_carries_as_before_whatever_the_members_record`
  (ballot 2 timed out, `votes_last_ballot: 0`). **Root cause inferred 2026-12-02 (the consensus drop counters): a
  consensus message shed by its receiver's load-shed** — reproduced once in 720 local test runs with the new counters in
  the failure message: N2 promised ballot 2 and accepted nothing, and its `consensus.propose` `shed_inbound = 1` was the
  only loss on any node (counted over the whole test then; the helper now prints each step's own). Nothing
  re-sends it inside the ballot and the tests allow one; whether consensus messages may be shed is the maintainer's
  decision (the PR's options). **Decided (option C), 2026-12-02:** the four consensus kinds are never shed
  (`signal::never_shed`, stacked on #873, `deprecations.md` §183 provisional). After it, 720 of 720 carrier-test runs
  under load decided ballot 2 at ballot 2 — no measured change in the flake's rate (1 in 1170 before, p ≈ 0.54); the
  consensus shed counts are 0 by construction. The case rests on the mechanism.
