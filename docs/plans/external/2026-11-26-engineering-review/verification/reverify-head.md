# Re-verification at `01bb75b2` (origin/main) of the candidate-urgent tickets validated at `542df4ae`

Read-only, by code reading and `git diff 542df4ae HEAD`. Nothing was built or run. Working tree clean at
`01bb75b22a970a77755c20fc3dfbb86dcd16a16d`; 161 commits since `542df4ae` (117 non-merge).

All ten `validate-r*.md` files were present and read. (A `validate-r18-19.md` also appeared during this pass; not used.)

## Method

1. `git diff --stat 542df4ae HEAD` over every file the tickets name. Only these changed:
   `mycelium-wasm-host/src/provisioner.rs` (19 lines, one test), `src/agent/a2a.rs`, `src/wire_check.rs`,
   `src/agent/state_machine.rs`, `mycelium-core/src/swim_membership.rs`, `mycelium-core/src/writer.rs`,
   `mycelium-ts/src/agent.ts`, `src/agent/lifecycle.rs`, `src/agent/topology.rs` (comments + one evict line),
   `mycelium-reason/src/route.rs` (11 lines), the LangGraph `saver.py`.
2. **Byte-unchanged since `542df4ae`:** `src/agent/mailbox.rs`, `src/schedule.rs`, all of `mycelium-effects/`,
   `mycelium-tuple-space/`, `mycelium-blackboard/`, `mycelium-wasm-host/src/{stem,runtime,gateway,catalog}.rs`,
   `mycelium-core/src/{kv_handle,kv_persist,store,signal}.rs`, `src/agent/http/overlay.rs`,
   `src/agent/{emergent_groups,membership_governor,wiring,capability_handle,llm_handle}.rs`, `src/declare.rs`,
   `src/capability.rs`, `mycelium-ts/src/sse.ts`, `src/span_export.rs`.
3. For the unchanged files I also grepped the whole source diff (`src`, `mycelium-core`, `mycelium-wasm-host`,
   `mycelium-reason`) for `gcap`, `mailbox`, `subscribe_log|scan_log`, `spawn_group_membership|emit_membership`,
   `run_kv_persist_task`, `partial_cmp_cap|cmp_optional`, `publish_installable`, `sched/|fleet_last`,
   `TupleConsumer`, `blackboard`: **zero** added or removed lines mention any of them, so no caller or helper
   elsewhere was changed to compensate. `mycelium-core/src/ops.rs` gained one new function (`emit_signal_control`)
   and nothing else; `persistence.rs` gained a test-only append hold.
4. For each changed file the specific path was re-read at HEAD (below).

## Per ticket

### 1 · R7-01 mailbox sender collision — STILL PRESENT (file unchanged)
`src/agent/mailbox.rs:302-323` `deliver_event_ctx`: `ts = ctx.hlc.tick()` (`:309`), key
`mailbox/{target}/{kind}/{ts:016x}` (`:311`), no sender component. `:223` still says "keys are unique HLC timestamps";
`:233` still parses the suffix as hex with `unwrap_or(0)`. `docs/features/mailbox.md` "Not built" (`:41`) still lists
only the unauthenticated sender.

### 2 · R7-03 mailbox tombstone never handed to the WAL — STILL PRESENT (file unchanged)
`src/agent/mailbox.rs:183-195` `tombstone`: `apply_and_notify` + `dispatch_gossip_try_send`, no `ctx.wal`. The insert
at `:315-318` does `wal.append_try`. `store.rs` (`apply_and_notify`) is unchanged, so nothing below it appends.

### 3 · R6-02 schedule period lengthening — STILL PRESENT (file unchanged)
`src/schedule.rs:711-714`: reads only the slot from its own `last` entry, `mine.map_or(slot, |m| m.max(slot))`, writes
it with the new period and phase. `fleet_last` `:356-375` filters on period+phase (`:366`) and drops entries more than
`MAX_AHEAD_SLOTS` ahead (`:368-372`). `docs/features/recurring-work.md:84-86` (unchanged) still documents "stop it
everywhere and start it again" as supported.

### 4 · R4-01 transient tuple queue reuses effect ids — STILL PRESENT (both crates unchanged)
`mycelium-effects/src/tuple_consumer.rs:86-88` `operation_id = tuple/{namespace}/{stage}/{id}`;
`mycelium-tuple-space/src/store.rs:171` transient `next_id = 0`, `:189` persistent fenced past the WAL.

### 5 · R12-01 one request on two builds — STILL PRESENT
`mycelium-wasm-host/src/provisioner.rs:1009` `started_caps` is still a per-round local (checked `:1025`, inserted
`:1090`); `is_hosted` by `ArtifactId` `:712`. The only change to the file since `542df4ae` is the test
`a_long_guest_call_does_not_block_another_task_on_a_current_thread_runtime` (~`:2272-2310`, commit `372262ae`, fuel
budget → deadline). `runtime.rs:648` `rpc_rx(invoke_kind)` and `mycelium-core/src/signal.rs` unchanged.

### 6 · R14-01 retired component keeps serving — STILL PRESENT (stem.rs, runtime.rs unchanged)
`mycelium-wasm-host/src/stem.rs:538` `drop(prov)`; `stop` `:675`; `impl Drop for Stem` `:694`. No `impl Drop` in
`provisioner.rs` or `runtime.rs` (grep). `runtime.rs:724` `serve: JoinHandle<()>`, aborted only in `uninstall` `:740`.
The self-describing comment is still at `provisioner.rs:829`.

### 7 · R17-01 two names, one content address — STILL PRESENT
`provisioner.rs:712` `is_hosted` by digest; demand path `already_hosted` `:1014`; presence floor `:1140-1143`;
`StartOutcome::AlreadyHosted` `:912`. Untouched by the one test change.

### 8 · R11-01 completed blackboard fact returns after failover — STILL PRESENT (crate unchanged)
`mycelium-blackboard/src/lib.rs:673-695` `sync_from`: posts ids `mark_mirrored` admits (`:688-690`), removes nothing;
snapshot is `snapshot_live` (`rpc.rs:306`); `become_primary` `lib.rs:479`.

### 9 · R11-03 two keyed outputs share one slot + depth leak — STILL PRESENT (crate unchanged)
`mycelium-tuple-space/src/store.rs:405` `dispatch_keyed`: unconditional `keyed_entries.insert` + `depth.fetch_add(1)`
at `:437-438` and `:431-432`; `take_by_key` removes one `:455`.

### 10 · R11-04 promoted board reuses a completed fact id — STILL PRESENT (crate unchanged)
`mycelium-blackboard/src/store.rs:170` `post_with_id` (`next_id.fetch_max(id+1)`), snapshot of live facts only.

### 11 · R8-01 live log subscription skips replicated appends — STILL PRESENT (both files unchanged)
`mycelium-core/src/kv_handle.rs:555-573` `subscribe_log`: `scan_log(stream, last_seen, MAX)` `:565`,
`last_seen = entry.hlc + 1` `:566`. Sibling SSE route `src/agent/http/overlay.rs:683-701`:
`.filter(|r| r.hlc >= last_seen)` `:692`, `last_seen = entry.hlc.saturating_add(1)` `:701`.

### 12 · R10-01 governed groups never project `gcap/` — STILL PRESENT (three files unchanged)
`src/agent/emergent_groups.rs:209-210` (governed groups removed from `want_joined`), `:254` (excluded from the leave
sweep), `spawn_group_membership` `:268`; `membership_governor.rs:345` only `emit_membership`; `wiring.rs:135` group
providers from `gcap/` only. No line in the source diff mentions `gcap`.

### 13 · R10-02 / R10-05 declare watcher — STILL PRESENT (file unchanged)
`src/declare.rs`: `declared_skills` local `:256`, pushed `:265`, published to `self.skills` only at `:267`;
`let _ = self.send(... DELETE ...)` `:270`; `self.seen = now` `:273`. `refuses_the_watch` `:63`; a non-refusing status
sets `self.seen = now` and returns `Tick::Rejected` `:239-241`.

### 14 · R10-11 ranking comparator not a total order — STILL PRESENT (both files unchanged)
`src/agent/wiring.rs:205-223` `cmp_optional_capvalues`: `partial_cmp_cap(..).unwrap_or(Ordering::Equal)` `:213`; same
in `better_value` `:190`; `sort_by` callers `:162`, `:176`. `src/capability.rs:324` `partial_cmp_cap`.

### 15 · R6-06 / R10-03 shared-key persist task tombstones on drop — STILL PRESENT (all three files unchanged)
`mycelium-core/src/kv_persist.rs:133-143` unconditional tombstone on exit; `src/agent/capability_handle.rs:105, :289,
:423` one task per call on the shared key; `src/agent/llm_handle.rs:89` `Arc::ptr_eq` guard.

### 16 · R15-01 gateway 503 "not written" — STILL PRESENT (files unchanged)
`mycelium-wasm-host/src/gateway.rs:94-95`; `catalog.rs:374` `publish_installable` returns `kv.set(..)`.

### 17 · R9-01 A2A cancel finality — PARTLY FIXED
Commits: `830fe52b` (I4 PR 3a, #799), `7babcddf`, `19b522d2` (its review rounds), `913b4546`, `af7da6b6`, `b3f14d65`
(§9 O10, #821).

**Fixed (the store half):**
- `TaskReservation::complete` (`src/agent/a2a.rs:391-425`) writes only over its own reservation: `compute` inserts the
  completed task only when `t.pending == Some(token)` (`:413-419`). A task a cancel removed stays removed.
- When the cancel has begun but not finished (`cancel_asked()`), the answer is **parked** on the call handle
  (`:392-398`) and `handle_tasks_cancel` (`:1171-1240`) decides by the provider's answer to the forward: `Stopped` →
  canceled; `NotRunning` → recorded completed, cancel answers `-32002`; anything else → recorded, cancel answers
  `-32603` (`:1196-1214`).
- A pre-0.2 re-send of a still-pending task starts no second call (`reserve_task` `:470`, `Unclaimable::InFlight`).
- The sibling in the earlier note (another principal reserving the id after the cancel, then overwritten by the first
  sender's completion) is closed by the same conditional write.
- The final removal is conditional too: a task that completed meanwhile is not cancelled (`:1223-1233`).

**What remains:**
1. **The sender is still told `completed` after the cancel was answered `canceled`.** Stream: `:1518-1521` —
   `reservation.complete(task.clone())` then `send_all(stream_events(.., Step::Completed(&task)))` unconditionally.
   Unary: `:1042-1045` returns `Ok(task)` (state `completed`). `complete` has no return value, so neither caller can
   know its write was refused. This is stated design: "An answer that arrives after the cancel removed the task
   reaches its sender only, as before" (`:1169-1170`). So `tasks/cancel` → `canceled`, `tasks/get` → `-32001 not
   found`, and the original stream/response → `completed`: three views of one task.
2. The same holds on the parked path: `complete` parks and returns, and the stream still emits `Step::Completed`
   whatever the cancel then decides.
3. On a gateway that does not mint a `call:` mandate (no handle), `tasks/cancel` still stops no work
   (`docs/plans/identity-and-lifecycle.md:1613`, stated *not built*).
4. By reading only, narrow, not traced end to end: a re-send of an already **completed** legacy task has `token = None`
   and takes the unconditional `insert` at `:421-423`. If that entry is evicted by the TTL while the re-send's dispatch
   is in flight and another principal reserves the id, the re-send's completion would overwrite it. Needs a run or a
   closer trace of the eviction to confirm.
5. Stale doc: `docs/reference/adapter-contract.md:15` still says `tasks/cancel` "stops no work: a task runs inside its
   request and is done before a cancel can arrive".

Not determined: which branch the reviewer's fixture takes (whether a call handle is minted in its configuration).

### 18 · R7-05 / R7-06 / R7-07 wire-check — STILL PRESENT, all three
`src/wire_check.rs` grew by 645 lines (#814: `2adc8260`, `9672b296`, `1a71fad2`, `1ccde6af`, `79c7fa8e`,
`c8cc881b`, `c8d44bcb`). I extracted `impl Resolver` and the `── presence ──` section from both revisions and diffed
them: **byte-identical**. The rework is confined to the authority overlay (a new ~290-line block after `call_shapes`,
`hosted_edge`, the hosted branch in `check` ~`:1173-1215`) and tests. The only change on the requirement path is one
line adding a third call shape to an edge whose provider is a hosted component (`:985`, `:995`); it does not touch
findings from `resolve`.
- **R7-05** presence floor counts non-declaring hosts: `:1017-1050`; `hosting` = `resolver.hosts_for(a)` for every
  matching artifact (`:1028-1032`), `hosts_for` `:738-744` tests only `[hosts].can_host`.
- **R7-06** type-cross error ignores hostable artifacts: `resolve` `:747`; the check `:762-781` compares against
  `same_name` offers only and pushes `Severity::Error` before artifacts are considered (`:783-828`). The ranking
  diagnostic `:859-873` still looks only at `self.offers`.
- **R7-07** `Ne` across types: `src/capability.rs:340` `Ne(expected) => value != expected` (file unchanged);
  `resolve` lists the provider by `filter.matches` (`:748-749`) and reports type-cross for every operator.
None of the new what-is-proven wire-check rows (hosted edge, deployed edge, `requires_values`) names these three.

### 19 · state_machine.rs — STILL PRESENT, all three
The only change (`14f12bde`, #819) is in the grant wait (`:636-683`): a grant copied under another request's key is
read as absent. The three paths are untouched.
- **R8-04** `write_policy_kv` `:820-842`: `Err(_) => return` at `:823`; `state_timeouts: HashMap<ExecutionState, Duration>` `:120`.
- **R12-03** `write_kv_and_signal` `:744` (apply `:755`), `write_counter_kv` `:799` (apply `:810`), `write_policy_kv`
  (apply `:834`): no WAL hand-off. `write_owned_kv` `:959-963` does append.
- **R12-05** `turn_count >= max` at `:426` and `:464`; incremented on entering `Planning` `:436`.

### 20 · the changed-file group
- **R8-07 SWIM one-update sampling — STILL PRESENT.** `mycelium-core/src/swim_membership.rs:239` `gossip_sample`:
  `recent = n.div_ceil(2)` `:250`, `want = n - recent` `:259` → 0 at `n = 1`. Changes (`3596a435` #798, `fd5f0809`
  #801) added `probe_candidates`, `fact`, `is_probed` and `gossip_sample_for` (`:212`), which carries a
  `Suspect`/`Dead` fact about the datagram's *target* — it does not carry an older `Alive` member, so the ticket's
  case is unchanged. `config.rs` still has no minimum on `swim_gossip_updates` (field `:1393`, default 12 `:2406`,
  env parse `:3312`; no mention in `validate`).
- **R8-05 TS `shardFor` — STILL PRESENT.** `mycelium-ts/src/agent.ts:1422-1431`: `fetch(url, { headers: this.auth })`,
  no signal. The file's changes are I4 PR 3b's serve stream and I7's grant shapes.
- **R11-05 stale locality — STILL PRESENT.** `src/agent/lifecycle.rs:1232-1233` `advertise_locality` returns on an
  empty `locality_path` (called `:791`); shutdown retracts only when configured `:1465-1466`. No line of the
  lifecycle diff mentions locality.
- **R11-09 `connected_peers` — STILL PRESENT.** `src/agent/topology.rs:27-29` still returns every key of
  `peer_writers` (the diff only adds "Data writers only" to the doc and a lane evict in `disconnect_peer`).
  `mycelium-core/src/writer.rs:547` `get_or_spawn_writer` → `claim_or_spawn` `:581` inserts the pending entry before
  any dial (`:617-620`). **New since the review:** `WriterEntry` now has `connected: Arc<AtomicBool>` (`:523-527`,
  B1 `ee132c5b`), "whether the task holds a connected socket now" — the state the ticket asked for exists, but
  `connected_peers` and `cached_connections` (`src/agent/introspect.rs:189-192`) do not read it.
- **R5-01 LangGraph pending-writes order — STILL PRESENT.** `saver.py:603`:
  `sorted(writes, key=lambda w: (w[0], w[1]))`; `task_path` written `:881`, `:1025`, never read. The file's changes
  (`a177116e`, `0b746c45`, 0.3.5) are the untrusted-row deserialisation fix. `pyproject.toml:14` now floors
  `langgraph-checkpoint>=4.1.1` (`523e3a22`), so the 4.x reference order is squarely inside the supported range.
- **R9-04 — STILL PRESENT.** `mycelium-reason/src/route.rs:545-549`: constraints folded with `CapFilter::with`.
- **R9-11 — STILL PRESENT.** `route.rs:150-159` `set`, `:162-174` `meta_capability`. The file's only change is the
  #802 pass-over at `:726-736`.

## Other commits touching reviewed areas

| Commit(s) | Area | Effect on the reviewed tickets |
|---|---|---|
| `830fe52b`, `7babcddf`, `19b522d2` (#799); `913b4546`, `af7da6b6`, `b3f14d65` (#821); `9dc0ec2e`, `20c45ef2` (#826) | A2A cancel, cancel-forward | R9-01 partly fixed (above). R9-02 (stream vs poll states) not re-traced: `reserve_task` still inserts `submitted` (`a2a.rs:472`) and `handle_tasks_get` (`:1113`) renders the stored entry, so likely still present. |
| `2adc8260` … `79c7fa8e` (#814) | wire-check authority overlay | R7-05/06/07 untouched. `node-decided edge` and `mandate-dependent edge` are now errors — new findings a re-run of the reviewer's fixtures could show. |
| `3596a435` (#798), `fd5f0809`, `1a1baf0c`, `8f2229bd` (#801) | SWIM | R8-07 unchanged; probe rotation and targeted gossip are new. |
| `ee132c5b`, `31423aae`, `f8918431` (B1, #832); `ee78ee81` (C5, #836) | `writer.rs`, control lane | R11-09 unchanged; adds the `connected` flag. |
| `a177116e`, `0b746c45` (#828), `523e3a22` | LangGraph adapter 0.3.5, companion floors | R5-01 unchanged. Strands adapter: only README, pyproject, one test changed — R5-02/R5-03 code untouched. |
| `14f12bde` (#819) | `state_machine.rs` grant wait | R8-04, R12-03, R12-05 unchanged. |
| `0a8d3517`, `dcc379dd` (#802/#804) | `route.rs`, gateway caller marker | R9-04, R9-11 unchanged. |
| `12700498`, `d8ebbc24` (#806) | `src/agent/mcp.rs`, TS serve stream | R8-03 cites `sse.ts`, unchanged. R7-03's sibling tombstones in `mcp.rs` were not re-traced. R12-04 cites `runtime.rs`, unchanged. |
| `372262ae` | wasm-host | test only. |
| `c0010e01`, `969b6e25`, `0d1b1bed` | fleet history index, `journal.rs` | no candidate ticket; R9-05 cites `span_export.rs`, unchanged. |

No commit touches mailbox, schedule, blackboard, tuple space, effects, declare, the wiki crate, schema evolution, span
export or the governors.

## Docs at HEAD

- `docs/operations/what-is-proven.md` (43 lines changed) and `docs/plans/` (changed: `README.md`,
  `identity-and-lifecycle.md`, `post-360-hardening.md`, `adopter-surface.md`, `rust-ecosystem-watch.md`, new
  `security-operations.md`): **no row acknowledges any of tickets 1–16 or 18–20.** I grepped the added lines for
  mailbox, schedule, blackboard, tuple, stem, provisioner, declare, governed, presence, swim, locality,
  `connected_peers`, langgraph, `subscribe_log`, persist task, NaN, ranking; the hits are unrelated (a flake note
  naming `mailbox/deliver` as a door, the `governed-call` scaffold's `connected_peers` wait, the LangGraph
  untrusted-row row `#checkpoint-rows-deserialized-unsigned`).
- There is no plan file for this review at HEAD (`docs/plans/` has `external-review-2026-10-31.md` and
  `external-critique-2026-11-12.md` only).
- A2A cancel is the one acknowledged area: `docs/features/a2a.md` (new bullet, "a cancelled task stays cancelled"),
  `docs/plans/identity-and-lifecycle.md:1580-1616`, deprecations §114/§124. None says the sender's stream still ends
  `completed`; the code comment at `a2a.rs:1169-1170` is the only statement of it.
- `docs/features/mailbox.md`, `docs/features/recurring-work.md` and the blackboard, tuple-space, declare and presence
  pages are unchanged since `542df4ae`.

## Not determined by reading

- Nothing was executed, so every "still present" rests on unchanged or re-read code, not a reproduction.
- R10-11: whether `slice::sort_by` panics on this comparator at realistic provider counts.
- R5-01: LangGraph's reference ordering (no copy of the package was consulted).
- R9-01: which `handle_tasks_cancel` branch the reviewer's fixture takes; item 4 above (the re-send insert).
- R9-02, R12-04 and the `mcp.rs` siblings of R7-03 were not re-traced beyond the notes above.
