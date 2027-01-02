# Deterministic replay — the nondeterminism inventory, the coverage map, and the trace schema (item 6 PR 1)

**Status:** adopted 2026-09-13 · **item 6 PR 1** of `docs/plans/v3-contracts-axis.md` §4 (decisions D12, D13,
D14; §10.12.6). A record, not code: it names every place production behaviour depends on something the process
did not decide, says which mechanism will own each (a replaceable seam under the `mycelium-sim` kernel, Loom, a
fuzz target, or a Docker suite), and fixes the shape of the **choices trace** and the **failure bundle** the
kernel records and replays. PR 2 (event kernel, clock/RNG interfaces, record/replay) and PR 3 (storage/channel
adapters, WAL writer seams, **the static forbidden-call check**) implement against this list; a site not in this
list that reaches a covered path is a defect in this record first.

> Posture: the production decision logic runs **unchanged** behind adapters. Nothing here conditions signal
> propagation or KV replication (rule 1); the seams are injection points, not semantics. A seed is not a
> reproduction artefact (D14): exact replay checks each requested effect against the recorded next effect and
> **detects divergence** — it never merely re-seeds.

## 1. Method

Counted with `grep` over `mycelium-core/src`, `src/agent`, `src/consensus.rs` and `src/capability.rs`,
**production paths only** (lines before each file's test module), on `main` at `cafbdd7` (2026-09-13). Test-module
sites are excluded: a test that sleeps is the test's problem, and the structural-poll rule already governs it.
Eight kinds:

| Kind | Pattern | What makes it nondeterministic |
|---|---|---|
| **W** wall clock | `SystemTime::now` | host time; skew between nodes; jumps |
| **M** monotonic clock | `Instant::now` (std and tokio) | host uptime; only intervals are meaningful; not comparable across nodes |
| **R** RNG | `fastrand::*` | unseeded per-thread generator |
| **T** timers | `tokio::time::{sleep, interval, timeout, timeout_at}` | the runtime's timer wheel and scheduling |
| **F** filesystem | `tokio::fs`, `std::fs` | volatile vs durable bytes, directory entries, `sync` vs write completion, crash vs power loss |
| **S** scheduling / channel readiness | `tokio::select!`, bounded `mpsc` `try_send` | which branch wins; whether a queue was full at that instant |
| **H** hash iteration order | `AHashMap`, `HashMap` iteration | per-process random keys unless seeded |
| **C** CAS retry | `papaya` `compute` / `update` closures | which thread wins a retry — a *thread interleaving*, not a single transition |

**Totals (production sites):** W 22 · M 71 · R 27 · T 46 · F 15 · S — every `select!` (not counted per site; owned
by the kernel's scheduler adapter) · H the anti-entropy digest's hasher seeded (`store.rs` `HASH_SEED`) and `framing.rs`
`shard_hasher` seeded under `sim` (2026-10-28); the store map itself per-process (`papaya`'s default `RandomState`),
its scans returning keys sorted since 2026-10-28; the rest per-map · C the wiki's recurring race family.

## 2. The inventory, by module

Each row: the site(s), what decision depends on it, and the **owner** — the mechanism that makes it deterministic
under replay (§3). Line numbers are anchors at the commit above and will drift; the pattern and the function are
the canon.

### 2.1 Clocks

| Site | Depends on it | Owner |
|---|---|---|
| `mycelium-core/src/hlc.rs` `wall_now_ms` (**the one HLC read**, line 130) | every HLC tick, so every write's LWW rank | **wall-clock seam** — the clean seam the plan verified; the kernel's wall clock feeds `Hlc` |
| `src/consensus.rs:337` `wall_now_ms` → `causal_now_ms` (= `max(wall, hlc physical)`) — used at 14 call sites: 3 in `consensus.rs`, 3 in `consensus_handle.rs`, 4 in `http.rs`, 1 in `overlay_consistent.rs` | **lease expiry**: whether a committed slot is live, whether a lock is held (D13: clock injection must reach these reads, not only the HLC) | wall-clock seam, via `causal_now_ms` taking the injected clock |
| `src/agent/opacity.rs:108,130,149,359` · `capability_ops.rs` `now_ms`/`age_now_ms` and `intent.rs` `now_ms` (**routed through the seam 2026-10-12**, post-360 row J — they read `SystemTime::now()` directly until then) · `lifecycle.rs:464` · `tasks.rs:968` · `wiring.rs` · `consensus_handle.rs:187,250` · `mesh_handle.rs:253,316` · `kv_handle.rs:227,345` · `signal.rs:468` · `prompt.rs` | freshness of soft state (`is_fresh`, opacity, requirement expiry, intent TTLs), evidence timestamps | wall-clock seam (one `now_ms()` on the kernel clock) |
| **OIDC verification** — `oidc.rs` `CachedKeys` (the JWKS cache's fetch and attempt instants, read against `JWKS_TTL` and `JWKS_REFRESH_COOLDOWN`) and, **inside `jsonwebtoken`**, the wall-clock read behind `validation.validate_exp = true` (`oidc.rs:96`) | whether a token is accepted now, and whether the JWKS is refetched | **the verified result is the recorded input, not the token.** Recording the JWT and the JWKS response does *not* make authentication replayable: the same bytes replayed later fail an expiry check that reads the real wall clock inside a dependency we do not own, and the cache's monotonic TTL decides refetching independently. The kernel records `input oidc/verify → principal=…` (or the refusal) and **authentication internals are declared outside its coverage**; the JWKS cache's `Instant` reads are ours and, since 2026-10-10 (the single-flight fix), go through `sim_seam::mono_instant` / `mono_elapsed` — the TTL and the forced-refresh cooldown both; `oidc.rs` left the forbidden-call baseline then. Corrected 2026-09-14 after review — the first draft listed this module under the wall clock and called the token a sufficient input |
| `mycelium-core/src/writer.rs:57,78,124,131,177` (idle timeout, reconnect backoff) · `connection.rs:131,168,240,373,464` (rate window, state-request cadence) · `swim.rs:160,222,232,237,473` · `swim_membership.rs` · `signal.rs:375–1014` (dedup windows, suppression, quorum-evidence trim, pending ordering) · `tasks.rs:780,867` · `mesh_handle.rs:136,165,271` · `rpc.rs:146,148` · `a2a.rs:124,318,400` · `http.rs:2718,2726` · `membership_governor.rs:186,191` (the **cooldown**, WP5) · `capability_handle.rs` | every interval-based decision: is this peer alive, is this signal a duplicate, has the backoff elapsed, has the cooldown elapsed | **monotonic-clock seam** — separate from the wall clock (the plan's rule: "monotonic and wall clocks separately"); `Instant` values become kernel ticks. **Seam landed 2026-09-17** (`sim_seam::mono_now_ns` / `mono_since`); `writer.rs`'s reconnect backoff and `connection.rs`'s rate window + anti-entropy cooldown are through it |

**Why the monotonic seam is a second function and not a use of `wall_now_ms`.** Every site above
measures an *interval*. `Instant` is monotonic, so a backwards NTP step cannot make an interval
negative or enormous; `SystemTime` gives no such guarantee. Routing these through the wall clock
would have been one function fewer and a new class of bug — a rate window that never expires, a
backoff that fires instantly. `Instant` has no epoch, so the seam supplies one (the first read),
which is what `Seams::mono_now_ns` already meant by "since the run began" — **offset by
`MONO_ORIGIN_NS`**, a year, so that a point *before* the run is representable. That offset is not
cosmetic: `Instant` has the property (it is internally signed on Linux and offset on macOS, so
`Instant::now() - 600s` is fine however young the process is) and a bare count from zero does not.
`SignalLog::seed` reconstructs an entry that arrived `age_ms` ago and `warm_quorum_from_layer1` calls
it *at startup*, so a zero origin would clamp every warmed record to the run's start and make stale
quorum evidence read as live. `mycelium-sim`'s `Sources` starts at the same origin — a harness that
disagreed here would disagree in the direction that hides the bug. `mono_since` replaces
`Instant::elapsed` and saturates, because "earlier is actually later" cannot happen and a wrap would
express that impossibility as five centuries elapsed — which a cooldown reads as long expired.

**Deliberate admission (2026-09-17, reversing part of the same day's work).** The peer table,
`SwimMembership`, `SignalHandlers` and `MeshHandle::last_signal` were converted to `u64` monotonic
nanoseconds and have been **converted back to `Instant`**. Those are public types
(`CoreCtx::peers`, `ConnContext::peers`, `pub mod swim_membership`, `pub mod signal`,
`pub mod mesh_handle`), and changing them forced a MAJOR release for a representation change with
**no consumers in the workspace** — every external use is `agent.peers()`, the method, which never
changed.

What a replay must reproduce is the **decision, not the representation**, and every staleness
decision is one of three shapes. Each now has a seam, and the `Instant::now()` sites that merely
*take a stamp* are admitted here because nothing branches on them directly:

| Shape | Seam | Used by |
|---|---|---|
| "how long since this" | `mono_elapsed(&Instant)` | sender-log window, quorum windows, `last_signal_age` |
| "how long between these two" | `mono_span(&Instant, &Instant)` | SWIM suspicion timeout, quorum-evidence rate limit, reorder hold |
| "has this deadline passed" | `mono_before(&Instant, &Instant)` | suppression expiry, sender-log trim cutoff, peer eviction |
| "an instant to store" | `mono_instant()` | `CatalogObservation::observed_at` as constructed by the federation client (item 2 PR 8) — identical in both arms; the read stays `mono_elapsed` |

The third exists because two stamps taken at different moments, compared directly, would have a
replay comparing *its own* elapsed wall time rather than the recording's. Recording the **verdict**
is what makes that reproducible without touching the stored type.

The same admission covers `src/federation/catalog.rs` (item 2 PR 3): `CatalogObservation.observed_at`
stores an `Instant`, and the one decision derived from it — *has discovery expired* — goes through
`mono_elapsed`. The file's only forbidden-check hit is the `use std::time::Instant` import, which the
check counts because such an import *enables* unqualified calls; there are none. **PR 8 (the federation client) is the first production site that *constructs* such an instant**, and it does so through `mono_instant()` — the seam owns the construction, the resolver still reads the age through `mono_elapsed`, and the client has no forbidden-check hit at all.

**Three kinds of `Instant` live in this list, and only one of them is this seam's.**

1. *Function-local elapsed timers* — `writer.rs`'s `last_fail`, `connection.rs`'s
   `rate_window_start` and `last_state_sent`. A `u64` of monotonic nanoseconds, converted in place.
   These are done.
2. *`tokio::time::Instant` deadlines* — `writer.rs`'s `idle_deadline`, fed to `sleep_until`. These
   belong to the **timer seam**, not this one: converting the reading without owning the sleep would
   leave the deadline deterministic and the wait still real.
3. *`Instant` in a shared type* — `Arc<papaya::HashMap<NodeId, Instant>>`, the peer table's
   last-heard-from stamp, which appears in `CoreCtx`, `ConnContext`, `SwimState`, `TaskContext` and
   their tests. **Done 2026-09-17**, together with `SwimMembership`: `merge_gossip` reads the clock
   once and passes the same `now` to the membership table *and* to the peer table, so converting
   either alone would have left that function reading two clocks. `SwimMembership` needed no
   restructuring — it has always taken its clock as a parameter.

**What the representation costs, and what that bought.** Monotonic nanoseconds count from *process
start*, so `Instant::now() - Duration::from_secs(600)` has no equivalent — a test process alive for
milliseconds has no "ten minutes ago" to insert. This made `compute_view_confidence`'s staleness
branch unreachable from a test, which the existing test had never covered. The answer is the pattern
`SwimMembership` already demonstrated: `compute_view_confidence_at(ctx, now_ns)`. The conversion
therefore left the function *more* testable than it found it, and that is the question to ask at
every remaining site — **what was the old type quietly making impossible to test?**

### 2.2 Randomness

| Site | Depends on it | Owner |
|---|---|---|
| `mycelium-core/src/ops.rs:57,95,130` · `mesh_handle.rs:156` · `rpc.rs:138` · `a2a.rs:155` · `http.rs:1448,2382,2410` · `consensus_handle.rs:433` · `federation/client.rs` `request_body` | **nonces** (signal dedup, RPC correlation, lock values, handle ids, a federated call's JSON-RPC `id` — #696) | **named RNG stream `nonce`** |
| `ops.rs:42` · `connection.rs:518` | **opacity shedding roll** (`fastrand::f32() >= fill`) | stream `shed` |
| `writer.rs:25` (jittered backoff) · `consensus.rs:877,1084` (ballot retry jitter) · `tasks.rs:554` (tick jitter) · `membership_governor.rs:229` (pass jitter) | **jitter** | stream `jitter` |
| `swim.rs:446,455` · `swim_membership.rs:211` · `tasks.rs:417,484,497,656,737` | **peer selection and shuffles** (ping target, fan-out victims, bootstrap order) | stream `select` |
| `membership_governor.rs:182` (`decide(…, fastrand::f64())`) | the **self-election roll** — the decision function is already pure; only the roll is random | stream `govern` |

| `src/agent/http/mesh.rs` `new_stream_id` — `rand_core::OsRng`, 16 bytes (2026-11-17, identity-and-lifecycle I4, PR 3b) | an `rpc/serve` stream's **name**: 128 bits only its holder knows, so no sibling process can name it. It must be unguessable, which the named streams (`fastrand`) are not | **routed**: drawn inside `sim_seam::input("rpc-serve/stream-id", …)`, so a recording stores the name and a replay returns it without drawing. **By reading only**: no replay recording opens a serve stream (`tests/`, `mycelium-sim/`), so this input has never been recorded or replayed. The gate counts the `OsRng` token whether or not it is routed: baseline row `mesh.rs` at 1. **Since 2026-12-06** (ed25519-dalek 3, rust-ecosystem-watch W10) the draw is `sim_seam::os_random_fill`, still inside the same `input`; the gate counts that door's callers as it counted `OsRng` (#915's review, M1), so the row stays at 1. A failed OS source now refuses the stream (`503 os_random_unavailable`) instead of panicking |
| `mycelium-core/src/tls.rs` — `rand_core::OsRng`, four lines the gate counts — **three draws** (`publish_minted_ca`'s fleet number and its temporary files' tag, and `generate_key`'s `SigningKey::generate`) **and one `use` line** (seen 2026-11-17, when the gate learned `OsRng`; they predate it) | **key material and a CA's fleet number**, at start, in `mycelium tls ca` and at an identity rotation | admitted deliberately, **unrouted** — the same paths as this file's storage row (§2.4): start-time identity, an operator's CLI, and a rotation no recording contains. Baseline `tls.rs` 23 → 27. **Since 2026-12-06** (ed25519-dalek 3, whose rand_core 0.10 has no `OsRng`; W10) all five `OsRng` lines in `tls.rs`, these four and `commit_successor`'s temporary's name, call the one named door for OS randomness, `sim_seam::os_random_u64` / `generate_signing_key` (`os_random_fill` underneath, getrandom 0.4). They are still deliberately **not replayed**: a recording must never be able to predict a key, and the gate counts the door's callers (#915's review, M1). A failed OS source is now a refusal (`GossipError`) at each of them, not a panic. Baseline `tls.rs` 40 → 38: the `use rand_core::OsRng;` line is gone, and the CA mint's two draws share one closure, counted once where it is defined |
| `mycelium-core/src/process.rs` `Names::draw` — the standard library's `RandomState`, one draw per start | the **name of a process**, 64 bits: a call that leaves by relays carries it, and another process of the node refuses it. It must differ from start to start, and nobody need be unable to guess it | admitted, **routed as an input**: `sim_seam::input("process/name")`, so a replay is given the recorded name. A recording made before it diverges at this input and is re-recorded |
| `sim_seam::rng_u64_from` — the draws of every named stream that asks for a number at or above one: `nonce`, `call-nonce` (calls, bulk payloads, `MeshHandle::request`), `kv-nonce`, `handle-id` (capability and lock handles), `a2a/task-id`, `schedule` runs, salts (2027-01-01) | numbers a stranger must not **work out**: who holds a call's can answer it | under `tls` the hash of a secret drawn at start from the operating system, and a count, no longer `fastrand`; **routed** as before, by its stream. Left at `fastrand`: the shedding roll, jitter, selection, and the ids of operations (`receipt.rs`, `authz.rs`), which are names and no secret |
| `src/agent/grant_spent.rs` `start_draw` — `sim_seam::os_random_u64`, one call (2026-12-22, #1068 PR 1; review round 1, M1) | the **start tag** a grant request id ends with: 64 bits that make "minted by this start" unguessable to an earlier process, so the start fence's lift cannot be reached by a pre-written id | admitted deliberately, **routed as an input**: the draw is wrapped in `sim_seam::input("grant/start-tag")`, so a recording keeps the value and a replay supplies it (one draw per start). A recording made before it diverges at this input and is re-recorded: the checked-in `y2-schedule-run` corpus was (`deprecations.md` §249); `x9-selective-recovery` and the core `scenario-a` corpus do not reach it. Not a `rng_*` stream: those are fastrand in a shipped build, which is not cryptographic. A failed OS source turns the lift off for that start (fails closed). Baseline `grant_spent.rs` 0 → 1 |
| `src/agent/revocation.rs` `own_certificate_frame` — `sim_seam::os_random_u64`, one call (2026-12-26) | the **nonce** of the frame that carries a node's certificate record, one on each connection it makes: a peer drops a frame whose nonce it has seen, so it must not be one a member can work out, which the seam's named streams (`fastrand`) are | admitted deliberately, **routed as an input**: drawn inside `sim_seam::input("identity/own-record-nonce")`, so a recording keeps the value and a replay supplies it. Only a node with `[tls]` draws it, and no checked-in recording has one. The gate counts the token whether or not it is routed: baseline row `revocation.rs` at 1 |
| `src/agent/standing.rs` `write` — `sim_seam::os_random_u64`, one call (2027-01-01) | the **ending** of the key a copy of an authority's record is written at, when a member occupied the record's own key with a stamp nothing gets past: it must not be one that member can work out | admitted deliberately, **routed as an input**: drawn inside `sim_seam::input("standing/copy-ending")`. Only a node that lists an authority, and holds a record of it, draws it |
| `src/agent/record_memory.rs` `turns` — `sim_seam::os_random_u64`, one call (2027-01-01) | **where a pass begins** among the records whose signatures wait, when more wait than it checks: for revocations, removals and policies. It must not be one that a member can work out | admitted deliberately, **routed as an input**: drawn inside `sim_seam::input("reader/begins-at")`. A run in which every pass checks all that waits draws none |

Five named streams, each a seeded PRNG in the kernel; recording captures the draws per stream so a replay can
detect a draw made out of order (divergence), not merely reproduce the sequence.

### 2.3 Timers and scheduling

| Site | Depends on it | Owner |
|---|---|---|
| `swim.rs:287,322,432` · `rpc.rs:91` · `http.rs:1464,1890` · `mesh_handle.rs` deadlines | **timeouts** (ping ack, RPC reply, lease heartbeat, scatter) | timer seam: a deadline is a kernel event; expiry is a scheduled transition, never a wall wait |
| `swim.rs:432` · `membership_governor.rs:224` · `emergent.rs:749` · `a2a.rs:121` · `tasks.rs` health/anti-entropy tickers | **periodic loops** | timer seam (`interval` → kernel tick stream). **Routed 2026-09-18** (`sim_seam::interval_ms` → `Ticker::tick`) for nine sites in `src/agent`: the tuner, opacity (one stream per kind), the detectors, `gcap` reassert, the intent reconciler (one stream per key), the A2A sweep, the health ticker (both constructions) and GC. The recorded decision is the **nominal schedule** — an immediate first tick, then one period each — so a replay ticks the loop's written cadence, not the wall's jitter; a tick and a sleep are different requests (`tick(…)` vs `sleep(…)`). **The remaining seven routed the same day:** `kv-persist/{key}`, `mesh/emit/{kind}`, `mesh/stale/{kind}`, `persistence/snapshot`, `rate/decide` (`Delay` — a late decision shifts the schedule rather than bursting), `swim/probe` (its 1 ms floor kept: `interval_ms(0)` would panic exactly as `tokio::time::interval(ZERO)` does) and `membership/tick`. **Every periodic loop in the tree now ticks through the seam.** The alias gap the nine exposed (`time::interval` through `use tokio::time`, three of the nine never counted) was closed the same day in the script (`alias_pattern`, the `time` half) |
| `consensus.rs:878,1085` · `consensus_handle.rs:157,162,223,232,447,494` · `http.rs:2395,2468,2702,2709` · `a2a.rs:387` · `kv_handle.rs:385` | **fixed sleeps inside protocol logic** — the 1 s "let the winning commit converge" after `distributed_lock`'s commit is the one whose *duration is a correctness assumption* (§4, and the 2026-09-13 lock-race finding) | timer seam; each is listed in the coverage map as a **schedule the kernel must explore** (0, exact, and > the sleep). **Routed 2026-09-18** (`sim_seam::sleep_ms`) for `consensus_handle.rs`'s six sleeps — the two converge sleeps as `lock/converge` and `elect/converge`, the ballot defers as `consensus/defer` and `consensus/suggest-defer`. The request is `sleep(<ms>)` and the result the *effective* elapsed time: a replayed sleep advances both simulated clocks and **never wall-waits**. Because replay checks the request but supplies the result, an edited trace line makes the timer return 0 or 5000 — the **hook** for exploring, not the exploration: in exact replay the clock reads that follow are supplied from the trace too, so **exact replay reproduces and cannot explore**. Re-deriving those reads is scenario replay (§5), which the two-mode kernel does not yet have; the seam test pins that boundary. The remaining sites in this row are not yet routed |
| a local write's bounded waits (#1152): `persistence.rs` `WalHandle::handed_and_answered` (streams `wal/room`, `wal/answer`), `outbound.rs` `GossipTxs::send_counted` (`gossip/room`) | **whether the wait ran out**, and for the log whether the record had been handed over | timer seam, `sim_seam::timeout_nth`: **the outcome is recorded, not the timer**. An answered wait writes nothing; one that ran out writes `timeout(ms)` on its stream and number (`wal/answer#7`), so a replay knows at the start of a wait that it will run out, whatever its own disk and shard do: it hands over what the recording handed over, throws the answer away, and goes on at the recorded place (`a_wait_for_the_log_that_ran_out_replays_as_one`, `a_wait_for_room_that_ran_out_replays_as_one`, `a_bounded_wait_replays_the_outcome_it_had`). Every file effect of the log and of a snapshot (read, write, sync, rename, directory sync), the writer's drains, and the two clock readings a snapshot stamps its opacity mark with wait behind a recorded timeout that is next (`a_wait_that_ran_out_behind_a_snapshot_replays_as_one`). **Limits.** Any other clock reading or draw by another task, the writer's timers included, cannot wait, so one that ran after the timeout and is reached before it in the replay is a divergence, by name. The numbers are per log and per node's shards, in the order the waits began, which two tasks on several workers may change. **A recording of an earlier build does not replay if it holds a receipt write**: the two clock readings around its send are gone. The spacing of the log lines (`local_wait::log_clock_ns`), how long a full shard held a frame and the time a node-local journal took (`clock_ns` in `journal.rs`) are read off the kernel: none decides anything a replay compares |
| `tasks.rs` membership + health tickers (`membership/tick`, `health/tick`) | **two periodic loops' tick order** | timer seam, both routed, and **the second arm** (zero-gaps Z5, 2026-10-03): a tick due at the same paused instant as another that is not the next recorded choice *waits its turn* (`sim_seam::wait_turn`, bounded, divergence when nothing moves), the replay ticker keeps the recording's absolute grid, and ticker state moves only after a check-in. A live node now replays decision for decision — `tests/decision_trace_replay.rs::a_recorded_node_replays_decision_for_decision`, in CI |
| every `tokio::select!` in `connection.rs`, `writer.rs`, `tasks.rs`, `swim.rs`, `signal.rs`, the governors, `mcp.rs`, `lifecycle.rs`, `schedule.rs` (the loop's stop/shutdown/tick, and a run against its deadline — adopter-surface Y2) | **which ready branch wins** | **scheduler seam**: the kernel decides readiness order; exploration permutes it. **Measured 2026-09-18 (CN2):** a *whole node* recorded under the kernel — a linearizable award on a started `GossipAgent`, same identity for both runs — diverges at seq 7: the recording has the membership governor's `rng jitter` draw where the replay has the award round's `consensus/defer` timer. The two tasks' interleaving is this row's, and until it is owned, a single task's effects replay (scenario A, the corpus) and a node's do not. Pinned as a gap by `mycelium-commitment`'s `a_whole_node_recording_of_a_linearizable_award_diverges_without_a_scheduler_seam`, which asserts the divergence and names it, so that landing this seam flips it into the claim |
| bounded `mpsc` `try_send` (`gossip_txs` shards, WAL channel, signal handlers, the writer channels, the audit drain, the AE evidence journal) | **"was the queue full"** — drops a frame, skips a WAL append, `false` from `kv().set` | **channel-readiness seam**: capacity and fullness are kernel state, so "full" is a schedulable fault. **Routed** as of 2026-09-17 |
| `mycelium-core/src/persistence.rs` `wal_writer_task` — the KV WAL writer's group commit (identity-and-lifecycle §9 O11, PR 1, 2026-11-21): after an append, `try_recv` until the queue is empty, a boundary (`Sync`, `TriggerSnapshot`, `Shutdown`, the test poison) or the cap (4 096 appends, ≈ 4 MiB) | **how many messages were already queued** when the writer looked — scheduling, not input — and so how many records one `write_all` carries, whose bytes and offset are the `fs wal.bin` effect a recording checks | **channel seam, a recorded count**: `sim_seam::chan_drain`, stream `wal/drain`, request `drain`, result the number taken. Recorded **only when it took something** — or, by a **poisoned** writer, always (its refusal records no file effect, so an empty drain left unrecorded would replay the next batch's count as its own: #824's review, M1; `a_poisoned_batch_that_drained_nothing_replays_without_a_later_batchs_drain`) — so a lone append records exactly what it did before group commit (one `write_all`, one `sync_data`, no drain). In replay the writer awaits exactly the recorded number of messages, and a batch that ends before it is a divergence (`a_drain_is_a_recorded_choice_and_a_lone_append_records_none`, `a_replay_that_drains_a_different_batch_diverges`). **No recorded trace needed re-recording** (checked 2026-11-21): `scenario-a-wal-snapshot` drives `wal_append` and `do_snapshot` directly, not the writer; the `x9` and `y2` corpora's only `wal`-named choices are `wall` reads (their fleets' writers run outside the kernel). The same PR routes the `Sync` message's `fdatasync` through `fs_sync_data` (stream `wal.bin`), where it was a direct `sync_data()` call |

**Stream identity is per destination, not per call site.** A drop on gossip shard 2 and a drop on
shard 5 are different events; so are a drop to peer A and a drop to peer B. `targets` is an
`AHashSet`, whose iteration order is not stable across processes (§2.5), so a single shared stream
would hand one peer's recorded verdict to another — and the failure would look like a frame lost
rather than a trace misread. Forwards and pings get *separate* stream families even though they share
a channel, because they run in two different tasks and the interleaving of two tasks on one channel
is itself nondeterministic; one sequence each is what lets each replay independently.

**The control lane's streams (B1, 2026-11-22, `docs/design/control-lane.md` §4.4).** A control lane is one more peer
writer: its sends go through `chan_try_send` on `writer/control/{peer}`, so a recording holds each lane's verdicts
apart from the data writer's (`forward/…`, `ping/…`), and its yield tick is a seam **ticker** on
`writer/control-yield/{peer}`, made once per lane (#832's review, F6), its period a quarter of the reconnect backoff
(50 ms–1 s, F2). It was first a `sleep_ms` armed in every
iteration of the writer's `select!`, which a frame's arrival cancelled: `Record` writes a sleep only when it completes,
and an unpaused `Replay` asks for it on its first poll, so the first recording with an idle lane would have diverged.
The ticker's state moves only after a tick completes, so a tick a sibling arm cancels is asked again, not skipped — the
same contract as every other periodic loop here. **What remains, stated:** an unpaused replay still consults the
ticker's next entry on the first poll of a tick, as it does for every ticker; `call_cancel::answer` had the
cancellable-sleep shape too; it waits on a seam `Deadline` now (§3.1.7). The
lane's `run_peer_writer` otherwise reuses the data writer's sites (the `jitter` draw, `mono_now_ns`), so the gate's
baseline row for `writer.rs` does not move. The name is formatted per control frame — a cold path, at most 64
in flight per peer — not cached as the gossip streams' are. Two sockets to one peer are real network timing, which is
outside the kernel by this inventory, so replay needs nothing new. **Checked, not assumed:** the two reader tasks at
the receiver deliver into one stream, `signal/handler`, which every connection already shares — so the order of two
readers' deliveries is the same class of interleaving as two peers' today, and the recorder asserts no order per
connection. No checked-in recording contains a control frame.

**The seam's stream argument is eager, so a name is never formatted per event.** `chan_try_send`
takes `&str`, and the argument is evaluated whether or not a kernel is installed — so a `format!` at
a call site costs an allocation *in production builds*. Shard names come from a static table
(`framing::SHARD_STREAMS`, with a cold formatted fallback above it, since `gossip_shards` is only
validated non-zero); peer names are built once and cached beside the sender. A harness that makes the
system slower in order to watch it has changed the thing it was measuring.

**Deliberately outside the seam: the A2A SSE channels** (`a2a.rs:408,429`). Each is a fresh
per-request channel of capacity 8 whose first send happens immediately on creation, so it cannot be
full; recording it would add an event that is always `Sent`. The second send is worse than useless —
it runs in a detached task after a 100 ms sleep, so recording it would make the trace depend on the
tokio scheduler, which is precisely what the kernel exists to remove. These are a *decision*, not
debt; they stay in the baseline as counted sites so that a *new* send in that file still fails the
check.

**Deliberately outside the seam: the decision sink's tap** (`mycelium-core/src/decision.rs` `record`, adopter-surface
Y4). Whether the span collector kept up decides nothing: the ring keeps the record either way and the trace changes
no decision (G7). Routing the send through `chan_try_send` (as #684 first did) made a recording depend on whether a
collector ran — a recording made with one diverged when replayed without it, and a replay with one attached
panicked in `record` on a `Sent` the collector's wall-clock drain did not reproduce. So it is a plain `try_send`,
one counted baseline site, shown by `tap_replay_tests::a_tap_records_nothing_so_a_recording_replays_with_or_without_one`.
Since #692 the sink has a tap per reader (`TapSlot`: the collector and the gateway's by-hash record index); the one
site sends to each live slot in turn, and whether either reader kept up decides nothing, for the same reason.

**Outside the seam: the replies to a call that is sent more than once** (`src/agent/mod.rs`, the reply interceptor's
`ReplyTo::Every`, read by `rpc::Replies`). The caller reads at once and a call has at most six copies, so the queue of 64 is
full only under a flood of replies from the call's own target; a reply dropped then is one more of a flood. The oneshot of a call
sent once is not a queue. One counted baseline site.

### 2.4 Storage

| Site | Depends on it | Owner |
|---|---|---|
| `mycelium-core/src/persistence.rs`: `open_wal` (418), `wal_append` (429–), `fsync_dir` (465), `do_snapshot` (493–: read-back 549, `tfs::write` 583, `File::open`+`sync_data` 585, `rename` 588), `replay` (212, 259) | **durability**: what survives a process kill versus a power loss; whether a write is in the page cache or on the platter; whether the directory entry for `snapshot.bin` is durable before `wal.bin` is truncated | **storage adapter** with the plan's five distinctions: volatile bytes · durable bytes · directory entries · process death ≠ power loss · write completion ≠ sync. The first scenario (PR 4) is the WAL/snapshot race with a merge-removed witness |
| `src/agent/lifecycle.rs:64` (`create_dir_all`) · `http.rs:349,350` (cert PEMs) · `schema_handle.rs` | start-up I/O, configuration inputs | recorded **external inputs** (bundle §5), not a fault surface |
| `src/effects/external.rs` (in `mycelium-effects` until adopter-surface X9 moved the contract into the substrate, 2026-10-25): `Reconciler::send_through_seam` (the apply, the retry, the compensation) and `probe` (2026-10-24, adopter-surface X5) | **an external side effect**: a destination outside the fleet reached once — a replay that re-executed it would pay twice, or ship twice | routed through `mycelium::sim_seam::input` (`ChoiceKind::Input`, streams `effects/apply` · `effects/retry` · `effects/compensate` · `effects/probe`; the request names the key, the content hash and the class): recorded when recording, **not made** in replay — the one seam whose effect is suppressed, because the effect is someone else's. The first production use of the `Input` class; `mycelium-effects/tests/external_replay.rs` shows the mock destination reached zero times in replay, and X9's `tests/faults_recovery_replay.rs` the same over a three-node fleet's recovery, from the corpus |
| `src/main.rs` `record::run_recorded` — `std::fs::create_dir_all` for the bundle directory (2026-09-26) | nothing recorded: it runs **after** `take()` has removed the seams, to write the bundle of the run that just ended (`Bundle::write` does the file I/O itself). Under `sim` only. | admitted deliberately — the write is the recording's *output*, not a choice inside it; routing it through a seam would record the act of saving the recording |
| `src/main.rs` `wire_check_cli` — `std::fs::read_dir` over the units and artifacts directories, `read_to_string` of each description, and `git rev-parse` for the revision (2026-09-28) | nothing recorded: the `wire-check` subcommand exits before any node is built. It is a pure function over files (`wire_check::check` reads nothing itself), run at design time, never inside a recorded run | admitted deliberately — a design-time tool that reads the declarations it checks; there is no run to replay. The baseline row for `src/main.rs` rises to 3 for these, and to 4 with `--schemas` (a `read_dir` walk of the schema directory, 2026-09-30) |
| `mycelium-wasm-host/src/**` — 68 sites in 14 files (2026-10-03: `std::fs` placement and staging in `runtime.rs` / `artifact.rs` / `http_source.rs`, the activation and probe timeouts and the re-probe sleep in `activation.rs`, the artifact tool's reads in `bin/mycelium-artifact.rs`, `mycelium-artifact keygen`'s one write of a new key file and its read of a CA certificate in `tools.rs` (2026-12-27; the key's randomness is the seam's), with 2026-12-22's `verify --unit` read of the operator's unit file (#1081; the library's `UnitTrust::from_unit_str` takes the text and reads no file); 2026-11-28, ER18: `http_source.rs`'s sweep of an earlier process's `.part` files when a stage opens — a `read_dir` and a `remove_file`, outside the seams with the staging they clean, and since 2026-12-27 the `remove_file` by which a full stage makes room (`reserve`) and the list of what it may remove (`.staged`: read and written anew when a stage opens, a line appended for each artifact staged), the same; 2026-10-17, post-360 row M: `activation_sandbox.rs`'s five — the symlink check on a confinement profile's declared paths, the `O_PATH` opens that pin them on Linux, and the device/inode reads that record and re-check what was pinned (#636's review follow-up) — outside the seams with the activation they confine; 2026-10-18, #641's review: the resolution became a walk of `openat(O_NOFOLLOW)` / `fstatat` / `fstat` through `rustix`, and since round 3 the gate counts `rustix::fs::` (§6, the fourth gap). `activation_sandbox.rs` now counts 16 sites. Fourteen are the walk's reads in `walk`, `final_component` and `dev_ino`, counted with their `rustix::fs` type paths and imports, plus the descriptor conversion in Landlock's `restrict`. Two came in round 4: `shared_devices` reads `/proc/self/mountinfo` and takes a device's `major:minor`, to find a write root's filesystem mounted twice. That read is once per resolution, Linux only, and a failure to read it fails closed. They sit outside the seams with the activation they confine; since 2.36.0, rows L and M: the activation egress proxy (`activation_egress.rs`) — its loopback socket, its upstream connections and its per-proxy token drawn from the OS random source (`getrandom`, deliberately unseeded: a secret must not be reproducible) — none of which the gate pattern-matched, so the baseline did not move (since 2026-12-06 the gate names `getrandom::`, `SysRng` and `OsRng`, and the token's one line is admitted as baseline row `activation_egress.rs` at 1: the host's `mycelium` dependency has no `tls`, where the core's `os_random_fill` lives); its accept back-off, pre-auth deadline, idle-tunnel watchdog and `CONNECT` dial deadline sleep through `sim_seam::sleep_ms`, and `check_confined_secrets`' `Path::canonicalize`/`metadata` reads are ones the gate does not see; the proxy's peer-uid admission (`peer_uid.rs`) asks `sock_diag` over a netlink socket on Linux (a `rustix::net` socket the gate does not pattern-match), reading `/proc/net/tcp{,6}` only where netlink is unavailable (`std::fs`, baselined) and runs `/usr/sbin/sysctl` on macOS — both the kernel's present state, outside the seams with the sockets they describe; 2026-12-12, ER36: `BlobRuntime::install`'s already-placed branch reads the placed file's length with `Path::metadata` (`runtime.rs`, the completion progress tick, R21) — a read the gate does not see, outside the seams with the placement it measures; and `activation_sandbox.rs`'s Seatbelt probe launches `sandbox-exec` through the activation runner (`std::process::Command`, its `std::thread::sleep` poll) on its own thread or a blocking-pool thread, its backoff measured through `sim_seam::mono_now_ns` — the platform's present answer, outside the seams with the activations it decides) | nothing recorded: a stem's artifact fetch, placement and activation timing are **outside the seams** — a recording of a stem does not cover them, and I6's comparison reports a decision that read them as *unattributable*. The host is **scanned** now (a new site fails the gate) and not seamed; routing it waits for a stem recording to exist | admitted deliberately — a design-time tool that reads the declarations it checks; there is no run to replay. The baseline row for `src/main.rs` rises to 3 for these, and to 4 with `--schemas` (a `read_dir` walk of the schema directory, 2026-09-30) |
| `mycelium-wasm-host/src/host.rs` `spawn_epoch_ticker` — a dedicated thread per `WasmHost` that `std::thread::sleep`s `EPOCH_TICK` (10 ms) and calls `Engine::increment_epoch` (2026-10-10, row D) | **whether a guest call reaches its wall-clock deadline** (`WasmHostError::DeadlineExceeded`, `InvocationOutcome::DeadlineExceeded`): it depends on wall time and the guest's speed, so a recording does not reproduce it — unlike *fuel exhausted*, which counts instructions and replays. The ticker reads no clock and decides nothing; it is the wall-clock half of a bound | admitted deliberately — a host is built outside a tokio runtime as often as inside one, so the seam's async `Ticker` cannot drive it; `std::thread::sleep` is not a pattern `check-sim-seams.sh` matches, so this row, not the baseline, is the record. A replay that needs a call's outcome to match should bound it by fuel |
| `mycelium-wasm-host/src/host.rs` `HostState::new` — the guest's WASI context (`WasiCtxBuilder::new().build()`) grants a hosted component the **wall and monotonic clocks and the secure random source** from wasmtime-wasi's defaults, read by the dependency, not through `sim_seam` (2026-12-19, SR3) | **a guest's own time and entropy**: what a component computes from `wasi:clocks` or `wasi:random` — a timestamp it writes to its KV subtree, a random id it emits — differs between a run and its replay | admitted deliberately — SR3 decided the grant is **stated, not narrowed** (`host.component_no_ambient`'s promise says it, and `the_clocks_and_randomness_grant_is_as_stated` in `mycelium-wasm-host/tests/ambient.rs` pins that both are granted); making them replay belongs with the sim work. A replay that needs a component's output to match should use a component that reads neither |
| `src/main.rs` `tls_pin` — `std::fs::read_to_string` of the certificate whose pin it prints (2026-10-27, adopter-surface Y8); since identity-and-lifecycle N3 the one read is `read_cert_file`, which `--format json` also calls to fingerprint the certificates `tls ca` and `tls issue` just wrote | nothing recorded: `mycelium tls pin` runs on the issuer's host in a process that starts no node and installs no seams, as `tls issue` and `tls ca` do (their file writes are `mycelium-core`'s `issue_node_cert` and `mint_ca`) | admitted deliberately — an operator's tool over one file; there is no run to replay. The baseline row for `src/main.rs` rises to 10 |
| `src/main.rs` `tls_revoke` and `identity_cli` — the one write of the file `mycelium tls revoke` makes (`create_new`, so never over another) and the one read of it by `mycelium identity carry` (2026-12-26) | nothing recorded: both run in a process that starts no node and installs no seams; what a node takes in arrives over HTTP | admitted deliberately — operator commands |
| `src/audit_cli.rs` `read_file` — `std::fs::metadata` and `File::open` of an evidence file and of the CA certificates, and `src/main.rs` `audit_cli` — `std::fs::write` of the file `evidence` makes | nothing recorded: `mycelium audit verify` is a function of the files it is named, in a process that starts no node and no runtime; `evidence` asks a gateway | admitted deliberately — a tool that reads what it checks |
| `src/main.rs` `explain_cli` — `std::fs::read_to_string` of the decision trace and of the catalogue document (2026-10-03) | nothing recorded: `mycelium explain` is a pure renderer over two files, run in a process that starts no node and installs no seams; the trace it reads was written by a stem's sink at shutdown | admitted deliberately — a design-time tool that reads the declarations it checks; there is no run to replay. The baseline row for `src/main.rs` rises to 3 for these, and to 4 with `--schemas` (a `read_dir` walk of the schema directory, 2026-09-30) |
| `src/doctor.rs` `run` — `std::fs::read_to_string` of the configuration file and `std::fs::metadata` of `persistence.base_path` and its ancestors (2026-10-23, adopter-surface X1) | nothing recorded: `mycelium doctor` runs no node — it builds one and never starts it — and reports over a file and the environment; the directory is read, never created (`validate()` creates nothing either, since the same row: `deprecations.md` §57) | none needed: outside every recording, as `wire_check_cli` and `explain_cli` are |
| `src/agent/guarantee.rs` `cert_in_file` — `std::fs::read_to_string` of `[tls] cert_pem`, where the node's identity is not loaded yet | nothing recorded: it says in `mycelium doctor`'s report, before a start, whether the certificate names the node; a node that runs has its identity loaded and reads no file here | admitted deliberately, as `doctor`'s own reads above |
| `src/init.rs` `write` — `std::env::current_dir` and `std::fs::canonicalize` (the destination must not be the current directory), `read_dir` of the destination (empty or absent, never overwritten), `create_dir_all` and `write` of the template's files (2026-10-23, adopter-surface X2; the two reads added by #666's review) | nothing recorded: `mycelium init` runs no node; it copies an embedded template into a new directory and exits | none needed: outside every recording, as `wire_check_cli` and `doctor` are |
| `src/declare.rs` — `std::fs::read_dir`, `metadata` (modification time and size, the change fingerprint) and `read_to_string` of a project's `units/` and `skills/`; `tokio::time::sleep` as the watch's poll (2026-10-23, adopter-surface X10) | nothing recorded: `mycelium declare` runs no node; it reads files and talks to a gateway over HTTP, and a watched session is not a thing it records — the plan's *Input*-class seam for a filesystem event source is not built, a poll needs none | none needed: outside every recording, as `wire_check_cli`, `doctor` and `init` are |
| `src/closure.rs` — `std::fs::read` of the evidence journals and decision traces handed to `mycelium explain --correlation` / `--closure`, and of a `decisions.stats.json` beside a trace (2026-10-23, adopter-surface X4); `std::fs::File::open` in `find_in_trace`, the declared trace the by-hash read route reads (2026-10-27, Y4) | nothing recorded: the reader runs no node; it reads files an operator names, after the fact, and renders them — the records it reads were written under their own seams. The route's read changes no decision: it answers a holder and nothing on the node reads its result | none needed: outside every recording, as `wire_check_cli`, `doctor`, `init` and `declare` are |
| `src/faults.rs` — `std::fs::create_dir_all` and `remove_dir_all` of the run's own temporary directory (one per class), `read_dir` of a units directory (`load_units` — which `[authority]` also calls inside a node's `start()`, the row below), `OpenOptions::append` of one fleet node's WAL (the `restart` class plants a record that does not decode), `read_dir` of that node's directory (the quarantined file), `std::fs::write` of each `replay` recording's trace into the class's directory (`node-<i>.choices.trace`, after `take`; #913's review, so a kept run holds it and `tests/faults_replay.rs` pins its shape), `std::fs::read_dir` and `read_to_string` in `test_cli` (`src/main.rs`: the units, `--against`, `--library`, `--schemas`) (2026-10-24, adopter-surface X6) | the command's own housekeeping around the fleets it builds; the fleet's nodes run under the seams as any node does, and the `replay` class records each node on a kernel of its own — the housekeeping happens before `install` and after `take`, so no recording holds it; the other classes record nothing | none needed: the tool's reads and writes sit outside every recording, as `doctor`, `init`, `declare` and `closure` do; a replayed node's persistence directory is the class's own (`persist-record`, `persist-replay`), never the recording's |
| `src/agent/declared_authority.rs` — `plan` (identity-and-lifecycle I0, 2026-11-07): `faults::load_units` (`read_dir` and each unit file's read) of `[authority].declarations`, and `check_writable`'s `symlink_metadata`, `OpenOptions::append` of an existing journal or epochs file (opened and closed, never written) and, for a missing one, a probe file created and removed in its nearest existing directory; `DurableEpochs::check` reads the epochs journal | **start-up configuration input** read by `preflight()`, before the lifecycle boundary and before any traffic: which rules this node enforces, and whether its journal and epochs can be opened. `mycelium doctor` runs the same `preflight()` over a node it never starts | recorded **external inputs** (bundle §5), as `lifecycle.rs`'s start-up I/O is: a recording that starts a node with `[authority]` reads the declaration and probes the paths before `install` has anything to order; a replay reads the same files. Not a fault surface: a failing probe refuses the start by name |
| `src/faults/recovery.rs` — `std::fs::write` of `closure.txt`, the `recovery` class's rendering of `mycelium explain --closure` over the run's three journals, beside the run (2026-10-25, adopter-surface X9) | the report's artefact for a kept run (`--keep`); nothing reads it back — the checks read the rendering from memory | none needed: the write is the class's housekeeping, made after the recovery phases' kernel is taken and outside every recording; the recovery's own decisions go through the `Input`, clock and channel seams (the row above on `Reconciler`) and are what the corpus bundle `tests/replay-corpus/x9-selective-recovery/` holds |
| `mycelium-core/src/persistence.rs` `withhold_votes`, `votes_withheld`, `files_set_aside` — the file `votes-withheld` in the node's KV directory, written before files are set aside and read at every start, and the names of the files set aside, for a warning (2027-01-01) | nothing recorded: startup-only, runs inside `start()` before the writer exists; whether the node may vote is fixed from then on | admitted deliberately, as `quarantine_unreadable` below |
| `mycelium-core/src/persistence.rs` `quarantine_unreadable` — `std::fs::rename` of `snapshot.bin` / `wal.bin` to `*.unreadable-N`, and back again where the other cannot be moved (2026-10-03, 2027-01-01) | nothing recorded: startup-only, runs inside `start()` before the writer exists and only under `on_unreadable = "quarantine"` after replay refused the files; a recording of such a start begins from what was readable | admitted deliberately — a design-time tool that reads the declarations it checks; there is no run to replay. The baseline row for `src/main.rs` rises to 3 for these, and to 4 with `--schemas` (a `read_dir` walk of the schema directory, 2026-09-30) |
| `src/agent/journal.rs` `open` — the recovery scan (`File::open` + `metadata`), the torn-tail truncation (`set_len` + `sync_all`) and `fsync_parent` (`File::open` on the directory + `sync_all`) (2026-10-04, realignment repairs R1) | nothing recorded: all of it runs inside `open`, before the writer task exists and before any append a recording could contain; what a recording sees is the journal's sequence numbers, which the repair makes *consistent* with what a reader returns rather than one ahead of it | admitted deliberately — the same class as `quarantine_unreadable` above: startup-only repair, no choice inside a run. The baseline row for `src/agent/journal.rs` rose from 5 to 12 with R1 and falls to 7 with R2, when the lock moved to core (next row) |
| `src/agent/journal.rs` `gather` — the node-local journals' group commit (2026-12-27, identity-and-lifecycle §9 O12): after an append, `try_recv` until the queue is empty, a rewrite, or the cap (256 appends, 1 MiB) | nothing recorded: how many waited is scheduling, as in the KV log's writer, but there the count decides the bytes of a **recorded** file effect, and this journal's disk is outside the recorder. What a recording sees of an append is that it was handed over, and its sequence number and answer, which the size of the group does not decide. So a run with a sync for each record and one with groups replay each other, and the corpora recorded before groups needed no new recording (`tests/faults_recovery_replay.rs`, whose recording holds the evidence journal's appends) | admitted deliberately. A failed sync can fail more appends than one; it was not recorded before either |
| `src/agent/journal.rs` `read_as_2_x` — one `std::fs::read` of a journal that does not read as 3.0's (2026-12-27) | nothing recorded: called from `preflight`, for the words of a refused start |
| `mycelium-core/src/owner_only.rs` — the mode of what a node writes for itself, set where it is made, at an open and at the start (2027-01-01) | nothing recorded: who may read a file decides nothing in a run; whether the node's directory is somebody else's (`anothers`) refuses a start, before anything runs | admitted deliberately: the one place that makes such files, for the callers' own rows, which shrink |
| `mycelium-core/src/persistence.rs` `open_wal`, `after_snapshot` — the sync of a log that is taken over, and the log's length after a snapshot that failed (2027-01-01) | nothing recorded: the first runs once, before the writer's loop; the second reads the length that the recorded effects left | admitted deliberately |
| `src/effects/history.rs` — reading a ledger's first bytes at an open, and the two operator's commands, which make a ledger or read a 2.x one (2027-01-01) | nothing recorded: the open runs before the reconciler's first effect, beside the journal's own open; the commands start no node | admitted deliberately |
| `src/agent/journal.rs` `Journal::open_anew` — the `rename` that puts a fresh journal over the old one — and `Journal::within`, the wait for it (2026-12-27, #1088) | nothing recorded. Unlike `open` it can run **inside** a recording: the audit sink's drain starts its head journal anew after a failed append. Whether that worked is the disk's answer and not the recording's, so a replay may mirror to the sink where the recording did not, or the reverse. The sink, the `/stats` flag and the log lines are all that depends on it: no record is sealed, and nothing is sent to a peer, because of it | admitted deliberately: as the failed append before it, which is not recorded either. **Its clock and its wait are outside the recorder too** (`clock_ns`, `within`), as an append's are: a wait recorded inside a `select!` takes its place in the trace whether or not it ran out, so a replay whose disk answers otherwise would find another wait there and stop. The baseline row for `src/agent/journal.rs` rises from 12 to 15: the rename, the removal of the new file where the start is given up, and the wait; and by three more for the device and inode of a journal's file (`Which`, `there`): read at an open and around each rename of its own, to replace no other file of that name, and after each group of appends, which is answered only while the file of that name is still the journal's. A replay opens its own files, and nothing recorded says which they are |
| `mycelium-core/src/persistence.rs` `OwnershipLock::acquire` — `OpenOptions` on `<file>.lock` + `File::try_lock` (2026-10-04, realignment repairs R2; R1's journal lock, moved here so the WAL and the journal share it) | nothing recorded: taken by `start()` before replay and by the journal's `open`, held for the handle's lifetime; a second owner is a refusal at start (`WouldBlock`), the same class as the other start-time refusals. `start()`'s call site in `lifecycle.rs` is not a `std::fs` pattern and adds no row there | admitted deliberately — startup-only ownership, no choice inside a run. The baseline row for `persistence.rs` rises from 8 to 12 |
| `src/item_ledger/disk.rs` — `read_dir`, `OpenOptions::open`, and `owner_only::create`, `rename`, `remove_file` inside `sim_seam::fs_blocking`; `src/item_ledger/log.rs` `Log::open` — `symlink_metadata`, a read of the first bytes of a file where a directory is expected, and the names in the directory before anything is made there (2026-12-26, the item log) | every effect that changes the disk (make, write, cut, sync, rename, remove, sync of the directory) goes through `fs_blocking`, streams `item-log/{store}` and `item-log/{store}/{file}`, so its outcome is recorded and a recorded failure is an effect that does not happen. What is only read (the listing, the files' content, the 2.x check) is not recorded: a replay reads what it wrote itself | admitted deliberately — the counted sites are either the effect inside the seam or startup-only reads. **The kernel is one thread's:** a sync or rewrite run on a blocking thread is outside a recording, so a companion calls `Store::maintain` in place when a kernel is installed. `tests/item_log_replay.rs` replays a run with a failed rewrite |
| `mycelium-core/src/persistence.rs` `create_dir_all_synced` and `sync_parent_dir` — `std::fs::create_dir_all` and `File::open` on a directory + `sync_all` (2026-11-06, external review 2026-10-31 R6) | nothing recorded: called by the node-local journal's `open`, the companions' WAL opens and `start()`'s `[persistence]` directory, all before any writer exists and before any append a recording could contain; a failed sync is a refusal at open, the same class as the other start-time refusals. Moving the journal's `fsync_parent` and `create_dir_all` here takes two sites off `journal.rs` (7 → 5), and `start()`'s `tfs::create_dir_all` becomes a call to it and the `tfs` alias goes (`lifecycle.rs` 8 → 6) | admitted deliberately — startup-only directory creation and sync, no choice inside a run. The baseline row for `persistence.rs` rises from 14 to 16 |
| `mycelium-core/src/persistence.rs` `do_snapshot` — the opacity mark's `written_at_ms` (`physical_ms(hlc.current())`, C11) | **the snapshot-deferral decision** since 2026-10-09: `defer_snapshot_on_self_opacity` compares the mark against `sim_seam::wall_now_ms` with the fleet's freshness bound, so the stamp is no longer inert — it was classified "a stamp, not a decision" | reclassified in `scripts/hlc-current-baseline.txt` as a stamp that feeds a decision; fails closed (an HLC ahead of the wall reads the mark fresh and defers), and the comparison's clock is the seam's |
| `mycelium-core/src/persistence.rs` `snapshot_body` and `wal_append_torn` — two more mentions of the `tfs` alias (2026-10-09: steps 2–4 of `do_snapshot` moved into `snapshot_body` so the opacity mark is lowered on every exit; `wal_append_torn` is the writer's injected short write behind `spawn_wal_writer_with_fault`) | nothing new recorded: both are **type mentions** (`&mut tfs::File` in a signature), not calls — every effect inside them still goes through `sim_seam::fs_write_all` / `fs_sync_data` / `fs_rename`, and `wal_append_torn` runs only when a test set the fault | admitted deliberately — the check counts the alias wherever it appears, which is the stated over-approximation (§6). The baseline row for `persistence.rs` rises from 12 to 14 |
| `src/agent/egress_credentials.rs` `EgressCredentials::load` — `std::fs::read_to_string` of a credential binding's `value_file` (2026-10-17, post-360 plan row L) | nothing recorded: it runs once, inside `start()`, before any task exists, to read a secret into the egress gate; a value that cannot be read is a refusal at start, the same class as the other start-time refusals. The value is attached to outbound HTTP requests only, which the kernel does not record | admitted deliberately — startup-only read, no choice inside a run. A new baseline row for `egress_credentials.rs` at 1 |
| `src/agent/bulk.rs` `bulk_roots_from_pem` and `check_bulk_trust` — `std::fs::read` of `gateway_tls.bulk_ca_pem_path`, and of `cert_pem_path` to verify the node's own operator certificate for its address (2026-11-06, external review R7 and its review round 1) | nothing recorded: it runs in `start()`'s preflight (and `mycelium doctor`'s) and once more when the bulk `https` client is installed, before any bulk ticket can arrive; a file that cannot be read or holds no certificate is a refusal at start, the same class as the gateway's certificate read in `http/mod.rs`. The roots verify outbound fetches, which the kernel does not record | admitted deliberately — startup-only reads, no choice inside a run. The baseline row for `bulk.rs` rises from 2 to 4 |
| `mycelium-core/src/owner_only.rs` — the mode of what a node writes for itself, set where it is made, at an open and at the start (2027-01-01) | nothing recorded: who may read a file decides nothing in a run | admitted deliberately: the one place that makes such files, for the callers' own rows, which shrink |
| `mycelium-core/src/tls.rs` `imp` — 23 lines of bare `fs::` under `use std::{fs, path::Path, sync::Arc};`: `load_or_create_ca` and `load_existing_ca` / `load_ca_cert_only` (reading `ca-cert.pem` and `ca-key.pem`), `generate_and_publish_ca` and `publish_minted_ca` (`rename`, `hard_link`, `remove_file` of the staged CA), `load_or_generate` (the node certificate), `mint_ca` and `creation_temporaries` (`read_dir` of the CA directory, `remove_file` of a crashed creation's temporaries), `write_with_mode` and `create_private_dir` (`OpenOptions`, `DirBuilder`, `set_permissions`), `writable_by_others` (`metadata`), `take_ca_lock` and its drop (`create_new`, `remove_file`), `load_key_raw` / `load_key_from_pkcs8_pem` (the identity key); and `mycelium-core/src/config.rs` — `persistence_base_path_problem`'s `fs::metadata` (`validate()`) and `load_from_file`'s `fs::read_to_string` (2026-11-12: seen when the gate learned the grouped `fs` import, §6; they predate it) | **Two paths, and only one of them before a node's tasks exist.** *Start and the CLI:* `start()` loads or creates the TLS identity (`lifecycle.rs` → `load_or_generate`), `validate()` and `load_from_file` read the configuration, and `mycelium tls ca` (`mint_ca`, `tls_writable_by_others`) runs in a process that starts no node; a file that cannot be read or written is a refusal at start, the same class as the other start-time refusals. *Rotation, on a started node:* `generate_rotation_after` (`tls.rs:579`) writes the new key through `save_key_raw` → `write_private` → `write_with_mode` (`:822`, `:829`) and reads the CA through `load_existing_ca` (`:782`, `:786`, and `creation_temporaries` `:923` through `lone_key_state` `:778` when the CA is the auto-generated one). It is reached from `GossipAgent::rotate_identity` (`src/agent/mod.rs:2534`), before the rotation's KV writes, and from `rotate_identity_on_compromise` (`mod.rs:2695`). This I/O decides one thing: whether the rotation **errors before it writes anything** to the mesh — the new key and certificate are random (`OsRng`) and are carried to the mesh as data, so nothing downstream branches on what the files held. *A replay of a rotation* would need the I/O's outcome (ok or the error) as an input and the generated key as recorded data; neither is recorded today, so a recording that contains a rotation does not reproduce it. None does: `mycelium test --faults` rotates in-run only in the `revoke` class (`src/faults.rs:1092`), which records nothing (the faults row above: only `replay` records, and its `run_once` starts, applies a unit, ticks the governor, writes once and shuts down — no rotation). The CA wait loop's `std::thread::sleep` (`load_or_create_ca`) is a host wait the gate does not pattern-match | admitted deliberately — start-time identity and configuration I/O, and an operator-invoked rotation whose I/O decides only whether it errors before it writes; routing it waits for a recording that contains a rotation. New baseline rows: `tls.rs` at 23, `config.rs` at 2 |
| `mycelium-core/src/tls.rs` `imp` — `commit_successor` and `pin_ca_commitment` (2026-11-17, identity-and-lifecycle I2, PR 2b-1; the baseline row rises from 27 to 40 — thirteen source lines: in `commit_successor`, the read of an existing `ca-commit.pem`, the read of the successor certificate, the `OsRng` draw that names its temporary, the one sync-open line (called for the successor's key, its certificate and the commitment), `hard_link` and `remove_file` (six); `held_ca_commitment`'s `fs::metadata` (one); `pin_files`' `fs::read_dir` (one); in `pin_ca_commitment`, the read of each pin file, the read of the operator's file, the sync open, `hard_link` and `remove_file` (five)): `commit_successor` reads the successor certificate it minted, `hard_link`s and `remove_file`s its staged `ca-commit.pem`; `pin_ca_commitment` reads `ca-commit.pem` and the pin files `succession/pin-{predecessor}.pem`, opens and `sync_all`s the staged pin, and `hard_link`s it into place; and `src/agent/journal.rs` — `rewrite_file` and `remove_stale_compaction` (the same PR; its baseline row rises from 5 to 12): `read_journal` of the file being rewritten, `OpenOptions` for `<journal>.compact` and for the reopened journal, `rename`, `remove_file` (three) | *The issuer and start:* `commit_successor` runs in `mycelium tls commit`, a process that starts no node; `pin_ca_commitment` runs once in `start()` (`lifecycle.rs` → `ca_commit::at_start`), before the TLS identity is installed and before any task a recording could contain. A commitment that cannot be read or assessed is a refusal at start. *The compaction, on a started node:* `rewrite_file` runs inside the identity journal's writer task when the kept-anchor budget is met or a change of roots asks (`revocation.rs` `compact`). It decides nothing a replay compares: which records are kept is a function of the node's kept anchors, which the fold derives from recorded inputs, and the journal is read only at start | admitted deliberately. The journal's I/O was already outside the seam (the rows above); the compaction adds no clock or RNG site (its backoff reads `wall_now_ms`), and its channel send goes through `chan_try_send` on the journal's stream. **Stated:** a recording made across a compaction replays the same appends and the same rewrite request; what the file holds afterwards is not compared by a witness |
| `mycelium-core/src/consent_key.rs` — the key store's file handling: `std::fs::OpenOptions` (the key opened `O_NOFOLLOW` and read from that descriptor; a new key created `O_EXCL`), `symlink_metadata` and `metadata` (the directory's and its ancestors' type, owner and mode), `canonicalize` (the real path), `rename` and `remove_file` (a replacement written beside the key and renamed over it); `ring::rand::SystemRandom` for the key and for each ECDSA signature's nonce, and `rustix::process::geteuid` (neither a pattern the gate matches; recorded here). And `src/dev_consent.rs` `TtyApprover::ask` and `discard_typed_ahead` — `std::fs::OpenOptions` on `/dev/tty`, the terminal a person answers at (once to ask, once non-blocking to count what was typed before the prompt; `rustix::termios::tcflush` then discards it) (2026-11-18, identity-and-lifecycle I7, PR 3a; counts after #813's review, 2026-11-19) | nothing recorded: both are `mycelium dev consent`'s, a command a developer runs on their own device that starts no node — it creates a consent key, keeps it, and signs a grant decision that reaches a node as an HTTP request body. No node's run reads the key file, the terminal or this generator; the signed decision is an input to the node's door like any other request, and `t` inside it is `sim_seam::wall_now_ms`. The directory is created through `tls.rs`'s `create_private_dir`, counted there | admitted deliberately — a developer-side tool's key file and terminal, outside any recording. New baseline rows: `mycelium-core/src/consent_key.rs` at 16 (13 until #813's confirm round: the read now names the checked `File` in its signature, and a file not written whole is removed), `src/dev_consent.rs` at 4 |
| `mycelium-core/src/tls.rs` `imp` — `own_record`, `list_own_key`, `renewed_record` and `configured_certificate_end` (2026-12-27): the certificate a node that signs for itself keeps, and the file `cert_pem` names, read again at each round of the identity upkeep; `src/tls_renew.rs` — the certificates and the list `mycelium tls renew` reads, and the files it writes (`create_new`) | nothing recorded: a round that finds a later certificate changes what the node presents and publishes, and a recorded run has no operator who replaces a file | admitted deliberately — an operator's file, and an operator's command in a process that starts no node |
| `src/authority.rs`, `src/main.rs` `authority_run` and `mycelium-core/src/tls/key_file.rs` `PairKey::read` — an authority's directory (its key, its fleet, the list of what it signed), the files it signs, and the CA certificate it is made for (2026-12-27) | nothing recorded: `mycelium authority` runs in a process that starts no node and installs no seams |
| `mycelium-core/src/tls/key_file.rs` `PairKey::generate` (2026-12-26) — two calls into the seam's own operating-system random source (`generate_signing_key`, `os_random_fill`), for the Ed25519 and the ML-DSA-65 half of a new CA or node key; `tls.rs` reads and writes the file. `src/tls_show.rs` `show` — `std::fs::read_dir` and `std::fs::read` of the files `mycelium tls show` was given | **Start, a rotation, and the CLI**, as the row above for `tls.rs`: `check_identity_files`, `ca_at_rest` and `pre_issued` read the same files as `load_or_generate`, and `replaceable` the files an issue would replace, each earlier in the same start or command and only to refuse; `write_whole` syncs and renames a key or certificate it wrote under a temporary name, beside the file a link leads to (`symlink_metadata`, `canonicalize`). `tls show` runs in a process that starts no node, and reads `ca-cert.pem` beside a certificate it was given. `mycelium-core/src/tls/issue_list.rs` — the lock of `issued.lock`, tried every 100 ms on the system clock up to a fixed count (30 s for a command, 5 s for a starting node, never at a rotation), `read` and `append` of `issued.jsonl` under it, and the copy `tls commit` gives a successor, beside the CA's key: at an issue, at a start and at a rotation of a node that signs its own certificate | admitted deliberately — the class of the `tls.rs` row above. New baseline rows: `tls/key_file.rs` at 2, `tls/issue_list.rs` at 5, `tls_show.rs` at 3; `tls.rs` at 44 |
| `src/agent/signed_stamps.rs` `open` (`std::fs::read_to_string` of `identity/signed-stamps.jsonl`) and `src/agent/journal.rs` `replace_file` (`create_dir_all`, `OpenOptions`, `rename`), which it writes that file with (2026-12-26) | **Start, and the signing path.** Read once at a start under `[persistence]`: the cut-off of a key replaced before that start comes from it, so a recording that starts there depends on the file it found. Written ahead of the stamps, on the path of the first signed write and then on a blocking thread; nothing in a run reads it back | admitted deliberately, **unrouted**, the class of the `tls.rs` rows above: a file read once before anything is sent, and one written that no decision of the run reads. New baseline row at 1; `journal.rs` rises from 12 to 15 |
| `mycelium-core/src/sig.rs` — `SecretKey::randomised` (2026-12-26): the ML-DSA-65 and ECDSA P-256 signatures of the signing envelope, whose randomness aws-lc-rs draws inside the call and gives no way to supply | the signature's bytes | **recorded**: through `sim_seam::input_bytes`, which records the finished signature under a request naming the key and the message, returns it on replay without signing, and stops a replay that signs something else. The randomness and the key are in no recording. Tested by `sig::envelope_tests::recorded` under `sim,tls`. Ed25519 is deterministic and needs no seam |
| `mycelium-wasm-host/src/peer_uid.rs` `run_bounded` — `std::thread::sleep(5 ms)` between `try_wait` polls of the `/usr/sbin/sysctl` child the macOS peer-uid lookup runs (`:233`; the deadline is `sim_seam::mono_now_ns`) (recorded 2026-11-12, #765's review F5; the gate does not pattern-match `std::thread::sleep`, so the baseline does not move) | nothing recorded: the poll's period decides only how soon a finished child is noticed; whether the lookup times out is the seamed deadline's decision. It runs inside the activation egress proxy's peer-uid admission, outside the seams with the sockets it describes (the `mycelium-wasm-host/src/**` row above) | admitted deliberately — a host wait on a child process, outside every recording, as the wasm host's other activation timing is |
| `mycelium-wasm-host/src/activation.rs` `run_with_env` — `std::thread::sleep(50 ms)` between `try_wait` polls of an activation or probe command (`:155`; the deadline is `Instant::now()`, counted in the baseline), reached from `run` and from both confinement backends in `activation_sandbox.rs` (`:650`, `:882`) (recorded 2026-11-12, #765's review F5; until now covered only by the `mycelium-wasm-host/src/**` row's "activation and probe timeouts") | nothing recorded: the period decides only how soon a finished command is noticed; whether it timed out is the deadline's decision, counted with the `Instant::now` it reads | admitted deliberately — a host wait on the operator's command, outside every recording; the gate does not pattern-match `std::thread::sleep` |
| `src/agent/lifecycle.rs` `shutdown_with_timeout` — `time::timeout` around `WalHandle::shutdown` (2026-10-04, realignment repairs R2) | nothing recorded: it runs after every task has been drained, so no recorded choice can follow it; it bounds how long `shutdown()` waits for the WAL writer's final snapshot and exit, the same class as the drain timeout above it in the same function | admitted deliberately — shutdown-only bound, no choice inside a run. The baseline row for `lifecycle.rs` rises from 7 to 8 |
| Real-socket deadlines on the gossip transport (2026-10-10, post-360 hardening row B; revised by the adversarial review of #602): `src/agent/tasks.rs` `serve_inbound` — `time::timeout(handshake_timeout_ms)` around `tls_accept`; `mycelium-core/src/connection.rs` `handle_connection` — `tokio::time::sleep` as the read loop's silence arm (a frame's **first byte** within `handshake_timeout_ms` for the first frame, then `inbound_idle_timeout_secs`); `mycelium-core/src/writer.rs` `run_peer_writer` — `ttime::timeout` around the connect + TLS handshake (`handshake_timeout_ms`); `mycelium-core/src/stall.rs` `StallGuard` — the progress bound on a frame in flight, both directions (`tokio::time::Instant::now` at arming and `tokio::time::sleep` as the no-progress timer: `peer_read_stall_timeout_ms` / `peer_write_stall_timeout_ms`, `peer_min_rate_bytes_per_sec`) | whether a socket that is silent, or a peer that stops moving bytes, is given up on — a connection closed, a write failed into the reconnect backoff | admitted deliberately — each bounds an operation on a **real socket**, and real sockets are outside the kernel (§3.1, the network seam is a record of its own): a recording does not contain the socket's bytes, so it cannot contain the moment the socket went quiet. Routing the deadline through `sim_seam::sleep_ms` would be worse than leaving it: in replay that seam consults the trace, and a deadline that *did not fire* in the recording leaves no entry to consult. **Correction (#602's review, finding 6):** this row first said the `writer.rs` sites "go through the `ttime` alias and were already in the file's alias count" — false: `writer.rs` imports the alias inside a grouped `use tokio::{…, time as ttime, …}`, which `check-sim-seams.sh` did not recognise, so the file's `ttime::` sites were never counted — two pre-existing (the idle deadline's `ttime::Instant` / `sleep_until` lines) and, in that first revision, five new whole-frame timeouts. The gate now recognises a grouped `time as <alias>` — and since the re-review every spelling, read from whole `use` statements with planted-file checks (`scripts/test-check-sim-seams.sh`); with it, `writer.rs` counts 5 on `main` before row B and 6 now (the connect timeout; the whole-frame write timeouts are gone, replaced by `stall.rs`). Baseline rows: `connection.rs` 2 → 3, `tasks.rs` 6 → 7, `writer.rs` 3 → 6 (two of the three are the pre-existing sites the gate could not see), `stall.rs` new at 3. Same pass: `a2a.rs`'s row falls from 7 to 5 — the file held 5 on `main` already (the cleanup ticker's change here moves no site), so the baseline had drifted, row J's family |
| Two more of these (2026-12-27, #1194): `mycelium-core/src/writer.rs` `run_peer_writer` — the 500 ms after which the calls that wait for a slow dial go to the relays; `mycelium-core/src/connection.rs` `handle_connection` — the second for which a connection asked to leave is read on | whether a call goes by relay, and when a caller's connection ends | **outside the recorder**: each is one arm of a `select!`, and a wait that the other arm drops leaves nothing in a recording, so taken through `sleep_ms` a replay asks the trace for it and diverges (`a_recorded_first_dial_replays_on_both_clocks`). Baseline `connection.rs` 3 → 5, `writer.rs` 5 → 6. `sim_seam::Deadline` is the form for them once it is in |
| Real-socket deadlines on the gateway's listener (2026-11-06, external review 2026-10-31, row R5): `src/agent/http/listener.rs` `serve` — `tokio::time::timeout(handshake_timeout_ms)` around the gateway's TLS accept; `PrefaceDeadline` — a `tokio::time::sleep` armed until the request's preface arrives (`handshake_timeout_ms`); a `tokio::time::sleep` as the accept loop's one-second backoff after a process error such as `EMFILE` (#719's review, finding 2); and hyper's own `TokioTimer` on both builders, which runs the HTTP/1 header-read bound inside hyper (not a site in this crate, so the gate does not count it) | whether a gateway connection that stays silent in its handshake or preface is closed, returning its `gateway_max_connections` permit | admitted deliberately, for the gossip row's reason above: each bounds an operation on a **real socket**, outside the kernel; the gateway's requests are recorded by what they do, not by when a socket went quiet. Baseline row: `listener.rs` new at 3 |

### 2.5 Hash iteration order (D13)

| Site | Depends on it | Owner |
|---|---|---|
| `mycelium-core/src/seen.rs` `ShardedSeen::proven` — a `RandomState`, one draw per start | **where the entry of a proven write lies** in the seen-set (`signed_entry`, `record_entry`), so that no other node can work it out | none needed: whether a write is a copy is the same wherever its entry lies |
| `mycelium-core/src/store.rs:356` — `RandomState::with_seeds(1, 2, 3, 4)` | store hashing is **fixed** (Merkle/anti-entropy stability) | none needed — already deterministic |
| `mycelium-core/src/store.rs` — the store map (`papaya::HashMap::new()`, a per-process `RandomState`) and every scan over it: `scan_kv_prefix`, `scan_scope`, `scopes_under`, and `capability_ops`' `scan_prefix_kv_with_ts` / `scan_cap_by_ns_name` | **the order a scan returns keys in**, which a caller that writes while it walks one follows: the tally's `withdraw_aged_entries` and `collect_residue` (each heartbeat tick), `KvHandle::compact_log`, the identity re-sync's node list. Note the seeded hasher above is the Merkle digest's, not the map's | **fixed 2026-10-28** (#700's review, finding 2): every scan returns its keys sorted, so no caller inherits the map's order; `store::tests::every_scan_returns_its_keys_in_order` (20 keys, sorted by chance with probability 1/20!), seen failing on the unsorted scans. Enumerated by `grep -rn 'scan_kv_prefix\|scan_scope\|scopes_under\|store.pin()' src mycelium-core/src`: the rest of the direct `store.pin()` iterations fill keyed in-memory maps or count, and write nothing in order |
| `mycelium-core/src/framing.rs` — `shard_hasher()` (process-global, once) | **which gossip shard a key maps to** — and so which channel stream a send is recorded on (`gossip/shard{n}`): per-process random, so a recording replayed in **another** process diverged at its first sharded send. Every whole-node replay before 2026-10-28 (`decision_trace_replay`) ran in its recording's own process, which shares one seed, and the checked-in corpora (`x9-selective-recovery`, scenario A) record no gossip send, so none could see it | **fixed under `sim`, 2026-10-28** (adopter-surface Y2's replay, found by the first checked-in recording of a whole node): `RandomState::with_seeds` under `sim`, `RandomState::new` in a shipped build (no workload chosen ahead lands on one shard); pinned by `framing::shard_seed_tests::under_sim_a_key_maps_to_the_same_shard_in_every_process`, seen failing on the random seed (two processes, two maps) |
| `mycelium-core/src/config.rs` `GossipConfig::default` — `gossip_shards` from `std::thread::available_parallelism()` (a host read, not a clock or a draw, so outside the seams gate) | **how many gossip shards there are**, so which shard a key masks to: a recording made on a 12-core machine (16 shards) diverged at its first sharded send replayed on CI's 4-core runner (4 shards) | **fixed under `sim`, 2026-10-28** (found by #700's CI): the default is `SIM_GOSSIP_SHARDS` (4) under `sim`, the host's parallelism in a shipped build; `config::tests::under_sim_the_default_shard_count_does_not_read_the_host`, seen failing on the host read (12 ≠ 4). A configuration that sets `gossip_shards` (or `GOSSIP_GOSSIP_SHARDS`) is the recording's input like any other setting |
| `src/agent/lifecycle.rs` `shutdown_with_timeout` — the soft-state sweep, its keys collected by iterating the store | **the order of the sweep's tombstones**, each a send through the channel seam: the store map iterates in its per-process hasher's order, so a recording replayed in another process diverged inside the sweep | **fixed 2026-10-28** (the same finding): both key lists are sorted before they are tombstoned, in every build. Seen failing first: the sort removed, the checked-in Y2 recording's replay diverged at the sweep (choices 88, 90) in two runs of three |
| `mycelium-core/src/persistence.rs` `do_snapshot` — `entries` built by iterating the store | **the snapshot file's bytes**: two nodes holding identical logical state wrote byte-different files, so any byte-level comparison (checksum, dedup, fixture diff) was unsound — and a recorded run could not reproduce its own snapshot | **fixed 2026-09-17** (item 6 PR 4, found by replaying the WAL/snapshot scenario): entries are sorted by key before encoding, so the file is a function of the state it represents. The store's *hasher* was already seeded; its *iteration* was not, and this encoder was an order-sensitive consumer this section had not listed |
| `src/consensus.rs` (21 `AHashMap` uses; e.g. `voters.values().flatten()` at 419) · `tasks.rs` · `emergent_groups.rs` · `capability_handle.rs` · `swim*.rs` · `wiring.rs` · `opacity.rs` · `helpers.rs` | **iteration order** where an algorithm picks "the first" or accumulates order-sensitively (voter locality sets, fan-out victim sets, group rosters) | seeded hasher under replay; each order-sensitive consumer listed in the coverage map; the static check (PR 3) forbids new unseeded maps on covered paths |

### 2.6 CAS retries (D13, owned by Loom)

`papaya` `compute`/`update` closures (`mycelium-core/src/store.rs`, `ops.rs`, `signal.rs`, `src/agent/*` —
the recurring "act on a stale read" family in `docs/wiki/dev/concurrency/lock-free-and-atomics.md`) are **thread
interleavings**, not single-transition choices; a one-transition kernel cannot represent them. They are
assigned to `loom-spike` (exhaustive interleavings under `--cfg loom`, models citing the real code) and to
real-thread stress tests — *explicitly outside* the kernel's coverage claim.

### 2.7 External inputs

OIDC JWTs and JWKS fetches (`oidc.rs`), MCP servers reached by the client bridge, LLM backends, A2A peers, the
evidence sink, configuration files and certificates: **recorded**, redacted per the threat model's §6 (bearer
credentials and keys replaced by stable placeholders; a protected-artefact class for what cannot be redacted and
still reproduce), and replayed from the bundle.

## 3. The coverage map — what each mechanism owns, and what it does not

| Mechanism | Owns | Explicitly does not cover |
|---|---|---|
| **`mycelium-sim` kernel** (PR 2–4) | clocks (W, M as two seams), the five RNG streams, timers, ~~`select!` readiness~~ (*not yet — no site is routed, and §3.1 says what routing it would take*), channel fullness, storage faults, external inputs; **divergence detection** on exact replay; **task interleaving on one node**, where the order comes from seamed waits on a `current_thread` runtime (§3.1.1, armed by `pause_clock_for_replay`) | CAS interleavings (C); real network timing; anything a Docker suite exists for; a **multi-threaded** runtime; **two tasks runnable at the same instant** with no wait between them (§3.1.1) |
| **Loom** (`loom-spike`) | C — the atomic patterns: once-guard, unique-id, publish-then-observe; new patterns cited from real code | tokio-linked code (cannot compile under `--cfg loom`); protocol-level schedules |
| **Fuzz** (`fuzz/`: `wire_decode`, `capability_decode`, `frame_apply`) | decoder robustness on adversarial bytes | semantics |
| **Docker suites** (integration 13 scenarios, overlay S11–S13, scale) | real network partitions, restarts, multi-process timing at scale | determinism — they are evidence of behaviour under real timing, classified by the CI flake tier |
| **Structural-poll rule** (`docs/wiki/dev/testing/testing.md`) | every multi-node test's readiness | — a rule, not a mechanism; the kernel removes the need for it inside the harness |

### 3.1 The scheduler seam — a design note, not a design (2026-09-18)

The row above listed `select!` readiness among what the kernel owns. It does not, and the gap was measured
twice on 2026-09-18: a whole node recorded under the kernel — a started `GossipAgent` committing a
linearizable award (CN2) — replays on the same identity and **diverges at seq 7**, the recording holding the
membership governor's `rng jitter` draw where the replay holds the award round's `consensus/defer` timer. Two
tasks, both routed through the seams, in a different order. A single task's effects replay (scenario A, the
corpus); a node's do not. `mycelium-commitment` pins the divergence so the seam's arrival flips it into the claim.

**What a `select!` wrapper can and cannot do.** Wrapping each of the 51 `select!` sites to *record which branch
won* makes the trace richer and lets exact replay **detect** that an interleaving changed. It cannot
**reproduce** one: the kernel supplies recorded *results* to requests the code makes, but which task makes the
next request is the runtime's decision, and no result the kernel hands back changes that. A wrapper alone would
turn every whole-node replay into a divergence report — true, and useless.

**What reproduction needs.** Two things the plan's adapter list already names and this record had not sized:

1. *A deterministic executor.* On a `current_thread` runtime with tokio's clock **paused**
   (`tokio::time::pause`; `test-util` is already a dev-dependency), a wakeup's order is a function of the
   recorded waits — *if the seams' replay arm advances the paused clock by the recorded duration instead of
   yielding once*. Today `sleep_ms`/`tick` replay by `yield_now`, which is exactly what reorders the governor's
   jitter against the round's defer: the recording waited, the replay did not. Advancing the paused clock keeps
   every task's relative wait, and tokio's paused clock auto-advances when idle, so the replay still never
   wall-waits. This is a change inside `sim_seam`'s replay arms, gated on the clock being paused; it needs no
   wrapper at any `select!`.
2. *A network seam.* A started node binds a listener and runs SWIM and gossip against real sockets; their
   readiness is I/O, outside any executor. Whole-node replay therefore first means a node with **no peers** —
   the listener bound, nothing arriving — which is what CN2's pinned test already is. Peers need the network
   adapter the plan lists after storage, and that is a record of its own.

**The first arm, and its gate.** (1) alone, then the pinned test is the gate: `a_whole_node_recording_of_a_
linearizable_award_diverges_without_a_scheduler_seam` fails the day the replay arm advances the paused clock and
the node's tasks keep their order — and is flipped into the claim. If it does not flip, the divergence that
remains names the next seam. The `select!` wrapper is worth having *after* that, for divergence reports that
name the branch; not before, when it would only name what cannot yet be reproduced.

**What this note does not claim:** that (1) suffices — a recording taken on a multi-threaded runtime, or with
real peers, has orderings no paused clock restores; those runs are the Docker suites' evidence, not the
kernel's.

### 3.1.1 The first arm, built — and the thing the note had wrong (2026-09-19)

**The pin flipped.** `mycelium_core::sim_seam::pause_clock_for_replay` arms the replay arms to take each wait
on tokio's paused clock; with it, the whole-node recording of a linearizable award **replays without
divergence**, and `mycelium-commitment`'s pin is now the claim
(`a_whole_node_recording_of_a_linearizable_award_replays_under_the_scheduler_seam`, with the unarmed replay of
the same trace kept beside it as the plant). `resume_clock_after_replay` is the pair, so that plant starts from
the clock discipline the recording had.

**What the note had wrong, and it is worth stating plainly.** Pausing the clock *alone* did not flip the pin —
the first build of (1) left the divergence exactly where it was, at seq 7. The blocker was an asymmetry this
record had not noticed: **`Record` wrote its trace entry *after* the wait, and `Replay` checked its request
*before* it.** So a recording's order was the order waits **completed** while a replay's was the order tasks
**entered** them, and those differ whenever two waits overlap — which is the only case the arm exists for. The
seam now checks in at the same point in both modes, and the paused clock does the rest. The measurement that
found it is a two-task unit test (50 ms spawned before 10 ms, so spawn order and completion order disagree),
not the whole-node run, which is the argument for having both.

**A second consequence, recorded for the next arm.** The replayed wait is the caller's **nominal** duration, not
the kernel's effective one: the effective value is only knowable by consuming the trace entry, which *is* the
check. In an exact replay the code asks for what it asked for, so the ordering is reproduced; a kernel that
rewrites a duration is authoring a different schedule, which is scenario replay and a different mode.

**What is now owned, and what still is not.** Owned: task interleaving on **one** node, on a `current_thread`
runtime, for a node whose orderings come from seamed waits. Not owned, unchanged: a multi-threaded runtime;
real peers (the network seam, still a record of its own); and any interleaving decided by two tasks that are
*both runnable at the same instant* with no wait between them — the paused clock orders waits, it does not
choose between two ready tasks. The `select!` wrapper is now worth having, per the note above, for divergence
reports that name the branch.

**Order-sensitive consumers the kernel must schedule (from §2):** the 1 s convergence sleep in `distributed_lock`
and its gateway twins (`http.rs:2395,2468,2702`) · ballot retry jitter · the reconnect backoff window (`writer.rs`)
— the 2026-09-13 finding that a write fanned out before a bootstrap peer listened left that direction dropping
frames for the backoff window is exactly a schedule the kernel should reach on purpose · the anti-entropy tick
versus a snapshot threshold · the governor cooldown versus the tick.


### 3.1.2 The second arm — ticks due at one instant (2026-10-03, zero-gaps Z5)

The first arm ordered waits *of different lengths*. What it could not order was two tasks runnable
at the **same** paused instant — `membership/tick` and `health/tick` at one period fall due together,
and tokio's wake order decided which checked in first; a live node's recording replayed under the
first arm diverged at the kernel's 20th choice. The second arm is an **arbiter**, not a scheduler: in
replay, a timer choice that completed but is not the next recorded choice answers *not yet*
(`Kernel::next_is`, `Seams::timer_if_next`) and the task **waits its turn** — yields while the kernel's
position moves, every few rounds a 1 ms paused sleep so an otherwise idle runtime can auto-advance —
until it is next; when nothing has moved for `ARBITER_STALL_ROUNDS`, and since #1107 for ten more minutes of paused time, the recorded choice is one this
run will never make, and the ordinary check runs to a divergence naming both sides. Two more things
the arm fixed on the way: the replay `Ticker` now keeps the recording's **absolute grid** (a next
deadline advanced by one period) instead of a relative wait from whenever `tick` was called, and its
state (`first`, a deferral, the deadline) moves only **after** the check-in, so a tick cancelled by a
`select!` sibling is asked again rather than skipped. What it still is not: a seam for which branch of
a `select!` wins when two *different* events are ready (row 142) — the arbiter orders *timer* choices
by the recording and nothing else.

### 3.1.3 A persisted node, found diverging (2026-10-24, adopter-surface X6)

`mycelium test --faults replay` records one node at a time, two governor periods, and replays it (`src/faults.rs`,
the `replay` class). Without `[persistence]` the scaffold's node and all seven co-op units replay to the end,
decision for decision. **With `[persistence]` the replay departs at seq ~37–39**: the recording took the kv-persist
writer's first `fs wal.bin write_all` where the replay takes the governor's `rng jitter draw` (or the class's own
`timer faults/settle`) — two seams whose relative order the runtime's schedule decides, and the arbiter of §3.1.2
orders *timer* choices only; the WAL writer's first write is not a timer and sits outside it. Found by the class
against the scaffold's configuration plus `[persistence]` (#675's review, finding 9); recorded on
`docs/operations/what-is-proven.md`'s third table, not fixed. What would fix it: the writer's first write taken
through the scheduler seam's arbiter (a *storage* choice ordered against the timer grid), then the class green in
CI against a persisted configuration.

### 3.1.4 An unrecorded wait ahead of a recorded read (2026-12-04, #887)

The arbiter of §3.1.2 orders the waits it sees. A wait taken on tokio's timer directly is not one of them, and when a
seamed read follows it, the read's place in the run is decided by that wait — on the wall in a recording, on the
paused clock in a replay, which do not agree. Found in CI by `tests/faults_replay.rs` (run 47353717851): the emergent-group
watcher's 50 ms debounce window (`sleep_until(deadline)`) began a millisecond or so after the membership governor's
56 ms jitter. The replay, on the paused clock, always ended the window first and read the wall for the reconcile; the
recording, on a slow runner where more than ~6 ms passed between the two waits starting, ended the jitter first —
`recorded: membership/jitter sleep(56ms)`, `replayed: wall now_ms()` at seq 17. Reproduced by holding the recording's
watcher 10 ms before its window (20 of 20 diverged, with CI's signature; 0 of 20 with the fix); unplanted, 0 of 50
locally before and after. **Routed:** every `WATCHER_DEBOUNCE_WINDOW` site — `watch_capabilities`,
`watch_requirement`, `watch_wiring`, `watch_demand`, the emergent-group watcher and a group's requirement watcher —
through `capability_ops::debounce_window` (`sleep_ms`, one pinned future per window, so its end is fixed when it
begins, as the deadline fixed it), and the health monitor's start-up jitter (`health/jitter`), which a non-SWIM node
follows with sends. **Still direct, enumerated 2026-12-04.** The grep: tokio's `sleep`, `sleep_until`, `timeout`, `timeout_at` and
`interval` (as `tokio::time::…`, `time::…` or `ttime::…`) in `src/` and `mycelium-core/src/`, outside `#[cfg(test)]`
modules, `*_tests.rs` files and `sim_seam.rs` itself. It does not see a wait behind a re-export or a helper, and the
companion crates and `mycelium-wasm-host` are outside it (the latter's loops are in the seam baseline). What it finds:
- **the node's start, run and stop:** `agent/tasks.rs:108,118` (the listener's retry delay and restart backoff),
  `agent/tasks.rs:1209` (the listener's TLS handshake bound), `agent/lifecycle.rs:983-988` (the start-up wait for a first
  peer, the caller-context marker's 200 ms chain), `agent/lifecycle.rs:1617,1626` (the shutdown drains), `agent/mod.rs:3009` (identity rotation's propagation wait);
- **the mesh:** `mycelium-core/src/writer.rs:312,423` (reconnect backoff, connect bound), `connection.rs:502`
  (reconnect wait), `stall.rs:108`, `swim.rs:398,430` (probe acks), `mesh_handle.rs:139,169` (a request's deadline),
  `kv_handle.rs:620` (a log cursor's idle poll);
- **agreement and services:** `consensus.rs:3648,4165` (round deadlines), `agent/state_machine.rs:390,763`,
  `agent/journal.rs` `Journal::answer` (the ack timeout), `agent/replica_sync.rs:300` (its retry), `agent/kv_quorum_ext.rs:120`,
  `agent/lock_service.rs:116`, `agent/rpc.rs:464` (a call's deadline), `agent/a2a.rs:1381` (the `working` event delay);
- **the gateway:** `agent/http/listener.rs:157,178,254` (accept-error backoff, TLS accept bound, the HTTP/2 preface deadline),
  `agent/http/caps.rs:199` (a lease watchdog), `agent/http/overlay.rs:426,799,806,851` (the consistent-set and lock
  routes' settle waits — the §4 convergence sleeps);
- **outside a node's run:** `capability_config.rs:1639` (a unit's health probe loop), `declare.rs:655` (the CLI's
  heartbeat wait), `bin/skillrunner/main.rs:110` (the skill runner's refresh).

Each is a site of this kind when a seamed read follows it on a recorded node. None was seen ahead of a recorded read
in the runs the replay class and the corpus take.

**The corpus's own driver had one (#890's review).** `tests/schedule_replay.rs` ended its run when a 25 ms poll on
tokio's timer saw the gap decision. The tick that made that decision had just spawned the re-held schedule's
advertisement tasks, and whether their first tick came before `stop()` cancelled them depended on whether the poll
fell due in the same timer turn: a phase set by wall time at start-up. So a re-recording now and then lost its last
six choices (reproduced every time with the poll replaced by a yield). The driver now ends when the gap has run **and**
both advertisements have been rewritten since the work ran: three re-records are byte-identical.

**A second defect, seen while tracing it, closed 2026-12-27 (#891):** a named RNG stream's counter lived on `Seams`, which
`installed::with_seams` builds per read, so every draw on a stream under a kernel was the stream's first — the governor's jitter and the
health monitor's were both 56 ms in every recording, which is what put the two waits side by side. The counter is on
`Sources` now, per node and stream. A replay reads recorded values, so older recordings replay as before; a new recording
draws other values from a stream's second draw on. Neither checked-in corpus draws twice from one stream, so neither changed. It was built
once before and taken out again (ER33, R10-06, `ace5e286`): the co-op fixture's replay then diverged on timer order. The causes found
since (#887, ER45, #892, #913) are closed, and it replays: 6 of 6 runs. The membership governor's jitter has a stream of its own,
`membership/jitter`, so that its draw and the health monitor's do not depend on which of the two starts first.

### 3.1.5 A chain of seamed waits drifts in the recording and not in the replay (2026-12-06, #892)

A recorded wait is ordered by the arbiter of §3.1.2 only against choices that fall due **near** it on the paused
clock: a wait that is not next waits its turn while other choices move, and steps the clock 1 ms at a time when
nothing does, for at most `ARBITER_STALL_ROUNDS` — about 64 ms of paused time (ten minutes since #1107, `ARBITER_PATIENCE_MS`, so
that a drift alone no longer diverges; the grid stays, as it keeps a replay's waits near their place). A loop that calls `sleep_ms(stream,
step)` again after each wait ends counts each step from wherever the last one ended. On the replay's paused clock its
k-th step ends at exactly `k·step`; on the recording's wall it ends at `k·step` plus every earlier step's lateness (the
timer's millisecond round-up, the scheduler, a loaded runner), and each entry still reads `sleep(step)`. Once that
lateness adds up to more than the arbiter's patience against a neighbouring wait, the replay takes a step the
recording had not reached, or the reverse.

Found by `tests/faults_replay.rs` (1 in 75 runs on #890's head): `recorded: faults/settle sleep(2500ms)`, `replayed:
ae/tally-heartbeat-grace sleep(100ms)` at seq 66. The tally heartbeat's grace (`fleet_history::start_heartbeat`) chains
100 ms steps for up to 5 s while the node has no peer, and the replay class's node never has one; its 25th step and the
class's 2.5 s settle begin at one paused instant. This was **not** a tie the arbiter failed to break: at an exact tie the
arbiter orders the two as recorded. It was a whole step of drift, which no tie-break covers. Reproduced by holding the
thread 40 ms after each grace step, in both runs (a plant, never committed): 20 of 20 diverged on main, at seq 48 with
the same pair reversed; at 50 ms, 20 of 20. With the fix, 0 of 20 at 40 ms and 0 of 20 at 50 ms.

**Routed:** the grace now takes its steps on `sim_seam::SleepGrid` (`sleep_grid_ms`): each step waits to `anchor +
k·step`, the anchor fixed where the chain begins, as a `Burst` interval would, and records `sleep(step)` as before. A
late step no longer moves the next, so the recording's k-th step ends within one step's lateness of `k·step` and the
replay's at `k·step`; the step that meets the settle falls due at the settle's paused instant, where the arbiter orders
it as recorded. Pinned by `sim_seam::tests::a_chain_of_waits_on_a_grid_replays_whatever_its_recording_lost_to_lateness`
and its plant, `…counted_from_each_end_diverges_once_lateness_adds_up_to_a_step`.

**The other chains, enumerated 2026-12-06** with `grep -rnE 'sim_seam::sleep_ms\(' src mycelium-core/src
mycelium-*/src`, outside `sim_seam.rs` and test code, keeping the sites that re-arm a fixed step after the previous one
ended. A `Ticker` under `MissedTickBehavior::Burst` is not one: its replay keeps the recording's deadline grid (ER45).
Under `Skip` or `Delay` it is: the replay moves its next deadline by `next_deadline` from the replay's own paused `now`
(`sim_seam.rs` `Ticker::tick`), not the recording's, so a recording whose ticks ran late replays them on a grid the
recording never had. `Delay`: late by more than 5 ms. `Skip`: late by a whole period or more (below that its next
deadline is still `due + period`). Seen in review: 130 ms held per tick on a 25-step chain against a 2.5 s
wait diverged under `Skip` and `Delay` and passed under `Burst`. The production `Delay` tickers, `rate.rs` `rate/decide`
and `writer.rs`'s, are on no recorded path.
- **25 ms convergence polls with a step-counted 1 s budget:** `consensus_handle.rs` `elect/converge` and
  `lock/converge`, `fleet_history.rs` `ae/seat-converge`. They run only after a commit, and no recorded run takes them.
- **Periodic loops with work between steps:** `call_issuer.rs` `authority/collect`, `standing.rs` `standing/rest`,
  `agent/gateway_authority.rs` `authority/sweep` (its interval read each pass), `mcp_declared.rs`
  `mcp_bridge/probe`. Each runs only when configured, and the replay class's unit, the corpus and the decision-trace
  node configure none. These drift by the work's wall time as well. The form for them is a `SleepGrid` or a `Burst`
  `Ticker`, as the wiki's rule says; a `Ticker` also completes its first tick at once (tokio's interval contract), so
  the loop does its work at start rather than one step in.
- **Bounded by a recorded clock read:** `faults.rs` `faults/poll` (the harness's `until`, not in the replay class's
  run) and `lifecycle.rs` `shutdown-flush`, which **is** on a recorded path: it steps only while frames are unsent, and
  `tests/replay-corpus/y2-schedule-run/choices.trace:132` records `n1 timer shutdown-flush sleep(2ms)` on n1, a peerless
  node whose grace ran 18 steps until shutdown. Its 2 ms steps keep the drift small, and each step is followed by a
  recorded clock read.
- **Fixed-step chains in the WASM host and the gateway, on no recorded path:** `mycelium-wasm-host/src/activation_egress.rs:884`
  `activation_egress.tunnel_idle` (a tunnel's idle check, `idle_ms / 4` each pass), `activation_egress.rs:606`
  `activation_egress.accept` (a 50 ms retry after a failed accept) and `src/agent/http/mesh.rs:539` `rpc-serve/window`
  (a full window looked at again each second). Each re-arms a fixed step after the last; no recording runs a hosted
  activation's egress proxy or a served call's full window.

Not chained (one wait, or a step derived from a deadline each pass): the debounce windows, the jitters and defers, the
expiry sleeps, the cancel-forward and grant waits (`left`/`remaining` from a deadline), the doubling backoffs. **What the
grid does not remove:** the recording's own wall order near a tie. In #892's second symptom, one `y2-schedule-run`
re-record in three took one more grace step before `shutdown-flush`. Whether a step ends before shutdown is still a
wall-time race in the recording, now within one step's lateness rather than the chain's; on the replay side a grace
step could be inside `wait_turn` on the paused clock when shutdown fired, and the grace's `biased` select dropped a
step the recording kept. Both were #913 (split from #892), closed by §3.1.6. The grid also tolerates a step's lateness
only up to the arbiter's patience.

### 3.1.6 A loop's last wait raced its stop, unrecorded (2026-12-22, #913)

**What it was.** The tally heartbeat waited `select! { biased; shutdown, grace.step() }`. Whether it took one more
step before shutdown was decided by which was ready when it was polled, on the recording's wall, and only a step that
won left an entry. The replay ran the same race on the paused clock, a different timeline, and lost it three ways: a
step recorded at shutdown's first await was dropped by the replay's stop (trace not exhausted); a step recorded before
`shutdown-flush` was due more than the arbiter's patience after the replay's flush asked (a divergence at the flush);
a step recorded before the sweep met the sweep's strict wall reads (a divergence at once). With the recording's thread
held 150 ms and then given one unrecorded 5 ms wait just before shutdown (a plant, not committed), the replay class of
`mycelium test --faults` diverged 10 runs in 10 at `ae/tally-heartbeat-grace sleep(100ms)` against the sweep's
`wall now_ms()`.

**The rule now: a shutdown records its place among all the loops' waits** (2026-12-27, #1107; #913 had recorded the heartbeat's stop
alone, as a `stop(0ms)` on its own stream, and that check then failed on whatever other loop had a wait outstanding).
`shutdown_with_timeout` records two fences (`sim_seam::fence`): `shutdown/begin` before its first recorded choice, and
`shutdown/stop` with the shutdown signal sent right after. Nothing is registered: the order of the trace says what each loop did.
- **Recording, a fence is written with no await.** One would open the shutdown's synchronous section to every other task's overdue
  choice.
- **A replay's shutdown waits at each fence for its place.** Every wait recorded before it is taken first, however late it falls due on
  the paused clock: the arbiter waits up to ten minutes of paused time for a choice that does not come, where it gave up after 64 ms.
- **A replayed wait whose stream has no choice left is held.** The recording completed no further wait there: the loop was stopped, cut
  off or cancelled in it, and so is this one. If no choice is made for a minute of the machine's time it asks and diverges by name.
- **A loop looks at its stop first, `biased`,** so it takes no wait after the signal. `scripts/check-stop-races.py` (in `make check` and CI) reads
  every recorded wait in a `select!` and refuses another order; a wait that races no stop is listed with what it races in
  `scripts/stop-races-baseline.txt`. Thirteen loops were unbiased or had the wait first.
- **What a replay cannot refuse, it names.** A build with a loop more, or a wait more in a pass, is held there and stopped, and the trace is
  consumed all the same. `sim_seam::waits_not_recorded` lists the streams it held that the recording has nowhere; the node replay
  tests compare the list with the waits known to be longer than their run.

**What the recording says about a pass that began before the stop and ended after it:** its choices after the fence stand after
the fence in the trace. The replay's pass asks for them there, in their order among the shutdown's own, and the loop then finds the signal.
A loop started during the shutdown finds the signal at its first wait. A loop that had ended by itself has nothing left on its stream.
Pinned by `sim_seam::tests::a_shutdown_replays_whatever_a_loop_was_doing` (each of the four, with a flush, a strict read or nothing as the
shutdown's first choice) and its two `without_a_fence_*` plants; and in `tests/faults_replay.rs` on a whole node, one run for 5.6 s and
held for a second at the top of its shutdown, one shut down twice at once.

**A recording made before the fences** replays as far as its loops' stops happen to agree; a node with `gateway` and `tls` recorded since
#913 has a stop on the heartbeat's stream that nothing asks for. Record it again.

**Limits.** A wait inside a pass is not cut by the stop, in either run. The agent's `Drop` (no shutdown) sends the signal unrecorded. The
wasm host's binaries' own loops end with the process.

### 3.1.7 A bound on work, raced against the work's end (2026-12-27, #833)

**What it was.** "Wait for the work to end, at most 2 s" was `select! { ended, sleep_ms(stream, left) }` in a loop that computed `left`
again each time. A sleep is recorded only when it completes. So a sleep that the work's end cancelled left no entry, and an
unpaused replay asked for it on its first poll and diverged; a paused replay ran the race again. And `left` was a span of the
real clock, so a bound that did run out asked the replay for another number of milliseconds than it had recorded.

**The rule now: the bound is one wait with one length, and the trace says who won.** `sim_seam::deadline_ms(site, ms)` is made
once, before the loop, and `Deadline::unless(other)` waits. While recording, a bound that runs out writes `sleep(ms)`; one the
work beat writes nothing. A replay asks what its stream holds next: a wait, and it takes the bound, whatever the work does
meanwhile; nothing, and it waits for the work. Each `Deadline` has a stream of its own, `site#n`, `n` its number under this
kernel, because several cancels wait at once and a stream's next entry is all that says whose it is.

**`None` is the answer.** A loop that reads its state once more after the bound ran out can find the work ended, above all in a
replay, where work takes no time: another outcome than the recording's, and no divergence. So the loops answer on `None`. Outside a
replay this changes no answer but one: work that ends between the bound and the loop's next look, microseconds, is "ran out".

**A replay that has departed says so.** Work that the recording saw end and that does not come (another build, or a trace that stops
there) diverges by the bound's name after sixty seconds of the machine's time in which no choice was made; the message names a machine that
was held for as long as the other possible cause. A recording older than the
numbers is refused at once, by the stream's name.

**Several bounds at once** (`first_of`): the cancel-forward waits for its next attempt and for its receipt, each a `Deadline`; the first in
the trace is the next to run out. Outside a replay it is the one due first, and of those a late wake finds due
together the first in the list: the receipt, so that it says what the attempts met before one more is sent.

**On it:** every bounded wait on a cancel's path — `authority/cancel-confirm`, `…/cancel-answer-bound`, `…/cancel-forward-joined`,
`…/cancel-forward-retry`, `…/cancel-forward-receipt`, `…/cancel-forwarded`, `…/cancel-answer-joined`, `…/revoke-bound`,
`…/exact-repeat-joined`. Pinned in `sim_seam::tests` by `a_bounded_wait_replays_whoever_won_it` (who wins, how often the loop comes
round, both clocks) with its two `before_833_*` plants, `a_bound_replays_over_work_that_was_slow_on_the_wall`,
`bounds_of_one_site_that_wait_at_once_replay_their_own_outcomes`, `the_first_of_two_bounds_replays_in_order` and the three that
diverge by name; on a node by `a_recorded_answer_to_a_cancel_replays` and `a_recorded_forward_that_nobody_answers_replays`.

**A loop that must stop at a bound** (`within`): a log group's consumer (`clog/term`, `clog/lease`, `clog/renew`) queues nothing once its lease
has ended, though an entry is ready. In a replay the other side is polled until the bound's place has come, so its recorded waits and
readings replay; every wait of that loop is recorded for this (`clog/idle`, `clog/converge`, `clog/stand-by`). Pinned by
`a_loop_within_its_bounds_stops_at_the_first_and_replays` and `a_recorded_log_group_consumer_replays`. **Two consumers at one recorded
node** still diverge now and then: the one polls every 100 ms while the other proposes, and a proposal's messages between the tasks of a
node make readings that no replay holds back to their place behind a timer. The first wait of the caller-context marker, until a peer is
there, is recorded since this too (`caller-context-marker-grace`).

**Limits.** `n` is the order in which one site's bounds were made: two of one site made in the other order in the replay take each
other's outcomes, **and nothing says so**. A replay that takes a bound's running out does not poll the other side, so a `Deadline` or a
recorded reading inside that side, or a recorded reading in the loop round it, diverges though nothing departed.

**Not on it**, from `grep -rnE "sleep_ms\(" src mycelium-core/src mycelium-wasm-host/src` read site by site: no other wait takes its
length from what is left on the machine's clock. The expiry waits (`…/watch-expiry`, `…/opacity-expiry`, `emergent/own-age-out`,
`group/requires-expiry`, `grants/stream-expiry`, `agent/grant-wait`) and `rpc-request-room` compute theirs from a recorded reading, so a
replay asks for the same number; the others have a fixed length. All are still races whose loser leaves no entry, so only a paused
replay holds them. The waits raced against a *stop* are §3.1.6.

## 4. Sleeps whose duration is a correctness assumption

These are the sites where a fixed `sleep` stands in for a missing structural wait. The kernel's exploration mode
runs each at *0*, at the *exact* value, and at *longer than the thing it waits for*; the witness for each is the
assertion that would fail if the assumption were false.

| Site | The assumption | Witness |
|---|---|---|
| `consensus_handle.rs:447,494` and `http.rs:2395,2468,2702` — 1 s after a `Committed` before reading the converged lock value | the competing commit's KV update arrives within 1 s | two holders (the `#164` gate) — reproducible in the kernel by delaying the peer's commit frame past 1 s |
| `consensus_handle.rs:157,162,223,232` — opacity defer and suggested-leader defer | deferring yields to the suggested proposer | a ballot storm when both defer equally |
| `a2a.rs:387` — 100 ms before emitting `working` | cosmetic | none — excluded |
| `kv_handle.rs:385` — 100 ms poll in a wait loop | polling granularity only | none — excluded |

## 5. The choices trace and the failure bundle (D14: sufficient for exact reproduction from PR 2)

A bundle is what a failing run leaves behind and what a reviewer replays. Its minimum content, from PR 2:

> **The corpus, 2026-09-18 (item 6 PR 7).** The first checked-in bundle — scenario A, thirteen effects — lives at
> `mycelium-core/tests/replay-corpus/scenario-a-wal-snapshot/`, recorded by `record_scenario_a_into_the_corpus`
> (only under `MYCELIUM_RECORD_CORPUS=1`: re-recording is a deliberate act, reviewed as a diff of the text trace)
> and gated by `the_checked_in_scenario_a_bundle_replays_here_and_matches_a_fresh_recording`, in every
> `--features sim` run: the committed schedule must replay on the running machine without divergence, **and** a
> fresh recording there must ask for the same effects in the same order — so a change in what the code does fails
> the suite until the corpus is re-recorded on purpose. That second half is the claim this section makes and the
> one-process round trip of PR 4 could not test. `build.json` carries what is honestly known at compile time
> (`Build::current`: crate version, `GITHUB_SHA` under CI, arch-os; `unknown` for the compiler — no build script).
> Not built: the minimiser, a replay binary; scenarios B and C are pure sweeps with no kernel trace to record.

```text
bundle/
  build.json        # crate versions, git commit, features, target triple, rustc — build identity
  config.json       # every GossipConfig field per node (secrets replaced by placeholders, threat model §6)
  initial/          # disk images per node (wal.bin, snapshot.bin) or the fixture ids they were built from
  inputs/           # every external input, in arrival order, redacted (JWTs, JWKS, MCP/LLM/A2A responses)
  choices.trace     # the ordered choice log — the reproduction itself
  witness.json      # the assertion that failed, and the toggle (cfg(test)) that must make it fail again
```

**`choices.trace` — one line per kernel decision, in order:**

```text
seq  node  kind   stream/seam    request                                              result
1    n1    rng    nonce          draw(u64)                                            0x9f3a…
2    n1    wall   -              now_ms()                                             1789322039042
3    n2    mono   -              now()                                                +12ms
4    -     sched  select         conn/n1→n2#3 ready?                                  branch=recv
5    -     chan   gossip/shard2  try_send(len=88)                                     Err(Full)
6    n1    timer  ballot-jitter  deadline(+37ms)                                      fire
7    n1    fs     wal.bin        append d=sha256:4f1c… len=214 sync=true off=8192     Ok(214)
8    n1    fs     wal.bin        append d=sha256:9ab0… len=214 sync=true off=8410     Err(EIO) wrote=96
9    n1    fs     snapshot.bin   rename from=snapshot.tmp fsync_dir=false             Ok
10   n2    input  oidc/verify    token d=sha256:c31e…                                 principal=oidc:idp/alice
```

Rules: every entry names its **kind** (`rng`, `wall`, `mono`, `sched`, `chan`, `timer`, `fs`, `input`, `fault`),
its **stream or seam**, a **canonical request** and the **result** the production code received. *Request* is a
canonical digest of everything the effect depends on — for a write: the **content hash of the bytes**, the target
(file, offset), and the flags that change its meaning (`sync`, `create`, `truncate`) — never a length alone: two
WAL records of equal length are a different write, and a trace that recorded only `len=214` would accept changed
content as a faithful replay (entries 7 and 8 above are exactly that pair). *Result* is what came back: `Ok(n)`,
a typed error, or a **partial completion** (`wrote=96` — the short write the durability argument turns on).
Values are what the production code *received*, never what it did with them.

Exact replay feeds entries back in order and **checks each request against the recorded next entry** — a request
for `rng/jitter` when the trace says `rng/nonce`, an `fs` append whose content digest differs from the recorded
one, a different offset or a flipped `sync` flag is a divergence and stops the run with both sides printed. The
gate for this is a **same-length, different-content rejection test** (PR 2): record a run, replay it with one WAL
record's bytes changed at equal length, and require a divergence — a replay harness that passes that unchanged is
not detecting divergence, only re-seeding. Scenario replay keeps the causal workload (`input`, `fault`) and lets the kernel
re-derive `sched`/`timer`/`rng` under changed code. Boundary-event views and checkpoints (D14's deferred half)
extend the trace without changing an entry's shape.

**The storage model — three layers, kept apart.** The plan's five distinctions collapse if "volatile" is one
word, so the adapter models each layer and each fault names the layers it takes:

| Layer | Holds | Lost on process kill | Lost on power loss |
|---|---|---|---|
| **process memory** | the store, buffered writer state, anything not yet handed to the kernel | **yes** | yes |
| **OS page cache** | bytes accepted by `write` but not yet `fsync`/`fdatasync`ed | **no** — a completed write survives the process | **yes** |
| **durable storage** | bytes whose sync returned `Ok` | no | no |
| **directory metadata** | the entry a `rename` created, until the *directory* is fsynced | no | **yes**, independently of the file's own bytes |

So a **process kill** loses process memory only: a write that returned `Ok` is still in the page cache and a
restart reads it back. A **power loss** additionally drops unsynced page-cache bytes and unsynced directory
entries — which is why the snapshot's rename is fsynced at the directory *before* the WAL is truncated (v2.4.4),
and why `snapshot_install_syncs_the_directory` pins the wiring only: the property is unobservable without this
adapter. The harness must not manufacture loss a process kill cannot cause, nor certify durability that only a
sync establishes.

**Faults the kernel can inject** (each a `fault` entry): channel full · frame drop on a named connection ·
partition (a set of connections silent for a window) · **process kill** (process memory only) · **power loss**
(process memory + unsynced page cache + unsynced directory entries) · short write (`Ok(n)` with `n <` requested) ·
sync failure (`Err` after the bytes were accepted — the local-sync receipt's *durability not established*,
`contracts-receipts.md` §2) · clock jump (wall) · slow disk (storage effects delayed past a timer).

## 6. The static forbidden-call check (D12: PR 3, not PR 7)

On every path the coverage map assigns to the kernel, a direct `SystemTime::now`, `Instant::now`, `fastrand::`,
`tokio::time::*`, `tokio::fs`/`std::fs`/`rustix::fs` or unseeded `RandomState::new` call outside the seam modules is a build
error under the `sim` feature (a `#[cfg]`-gated `deny` lint or a `clippy.toml` `disallowed-methods` list scoped
to those modules). It lands *with* the adapters in PR 3 so the seams cannot erode while PR 4–7 are built. Test
modules and the seam implementations are exempt; a new site is admitted only by editing this inventory.

**Shipped 2026-09-17 as `scripts/check-sim-seams.sh`, and neither mechanism this record suggested.** Clippy's
`disallowed-methods` is real but **workspace-global** — it cannot be scoped to modules, so it would fire inside
the seam implementations and every test, which is exactly where these calls belong; and Rust has no `#[cfg]`-gated
lint for "do not call this function". The rule this record actually states — *a new site is admitted only by
editing this inventory* — is enforced instead by diffing per-file counts against a checked-in baseline
(`scripts/sim-seams-baseline.txt`), which fails on an increase and reports a decrease as progress. It runs in
`make check` and in CI's clippy job.

**The measured baseline: 190 sites across 45 files.** That is the debt PR 3's adapters and PR 4–7 draw down, and
the number is now visible rather than estimated.

*What it cannot see, stated rather than glossed:* it matches qualified call sites and the `use` imports that enable
unqualified ones, but it does not parse Rust — a call reached through an unknown re-export or a type alias is
invisible. **And a caution from building it:** the first version excluded *everything after the first
`#[cfg(test)]`*, so a live `Instant::now` appended below a test module passed. Fixing it to skip each test item
rather than the file's tail raised the count from 165 to 190 — twenty-five sites that a plausible-looking check had
been silently ignoring. It was found by planting a site and checking the checker failed, which is the only way
these are found. **A second one, 2026-09-18:** a file that imports the timer module (`use tokio::time;`, or
`time` inside a grouped `use tokio::{…}`) and calls `time::sleep(…)` was invisible — the `fs as <alias>` gap over
again, for the timer. Noticed because routing nine tickers moved the baseline for four files and not for the
three that go through the alias; closed by counting `<alias>::sleep|interval|timeout|Instant` in any file with
such an import, which admitted **19 pre-existing sites in eight files (166 → 185)**. The signal both times was
the same: *a baseline that moves when no site moved, or fails to move when one did.*

**A third, 2026-09-25, and this one over-counted rather than under-counted.** The test-module skip matched the
literal `#[cfg(test)]` only, so the nine modules written `#[cfg(all(test, feature = "…"))]` were counted as
**production** — their clock and filesystem calls sat in the baseline as if they were admitted debt. The EXEMPT
rule always said *a test that reads the real clock is doing its job*; the pattern just never implemented it for
that spelling. Noticed the way the header says these are noticed: a new test in `http.rs`'s
`#[cfg(all(test, tls, compliance))]` module failed the gate (+4) for `tokio::time` calls in its own setup — a
**false** failure, which is the mirror of the false pass that started this paragraph and no less corrosive, because
a gate that fires on correct code teaches people to update the baseline without reading it. The pattern now also
matches `#[cfg(all(test` followed by `,` or `)`, which cannot catch `feature = "test-util"`. One file moved:
`src/agent/http.rs` **38 → 15**, and the total **181 → 158**. No production site changed.

**A fourth, 2026-10-18 (#641's review, round 3):** the confinement walk in `activation_sandbox.rs` reads the
filesystem through `rustix::fs` (`openat`, `statat`, `readlinkat`, `fstat`). The pattern did not name it, so those
reads were admitted only in prose. `rustix::fs::` is now in the pattern, and the walk's sites are in the baseline in
the open. **Still unseen, stated (round 4):** a bare call under an import of the module's items, such as `statat(…)`
under `use rustix::fs::{statat, …}` or `read_to_string(…)` under `use std::fs::read_to_string`. The gate counts
the `use` line once, not each call beneath it, so a new call in a file that already has the import passes.

**A fifth, 2026-11-12:** a bare `fs` inside a grouped import — `use std::{fs, path::Path, sync::Arc};`, then `fs::read(…)` — was invisible, the `time` alias gap of 2026-09-18 over again for the filesystem: the pattern named `std::fs::` and `tokio::fs::`, and the alias handling knew only `fs as <alias>`. `mycelium-core/src/tls.rs` and `mycelium-core/src/config.rs` import this way, so their production I/O counted 0 and neither file was in the baseline. Closed by reading whole `use` statements, as `time`'s aliases are read: a top-level `fs` or `fs::{self, …}` of a `use std::{…}` / `use tokio::{…}` group, or `use std::fs;`, makes every bare `fs::` in the file a counted site; `self` may sit anywhere in an `fs::{…}` group, and `fs::{self as X}` makes `X::` counted (#765's review, F2 and F3). **25 pre-existing sites in two files (tls.rs 0 → 23, config.rs 0 → 2)**, no other file moved: start-time and CLI I/O, and an identity rotation's key write and CA read on a started node (§2.4 says why each is admissible). The same review recorded two `std::thread::sleep` polls in the wasm host the pattern does not name (§2.4) and the gate's design limits in its header.

**2026-10-12 (plan row P5):** `src/agent/http.rs` is now the directory `src/agent/http/`, split by route family
with no production site changed, so its one baseline row became four — `authz.rs` 2 (the AE preflight's two
`fastrand` draws), `caps.rs` 2 (the handle-id mint, the lease watchdog's `tokio::time::timeout`), `mod.rs` 2 (the
gateway certificate PEMs) and `overlay.rs` 8 (the lock and election draws and converge sleeps, the log-group
consumer's `Instant::now` and sleeps) — **14 in all, as the single file counted on the day of the split**; the
baseline's 15 for it was one site stale, lowered before this change and never regenerated. The `http.rs:NNNN` line
numbers in the rows above are those of the single file at the dates they were written; the sites are the same.
One caveat the split adds (#610's review): `check-sim-seams.sh` detects a `time`/`fs` alias **per file**, from that
file's own `use` lines, while every family file inherits `mod.rs`'s imports through `use super::*;` — so an alias
imported in `mod.rs` would hide a family's `<alias>::sleep(…)` from the gate. None exists today; import such a module
in the family file that calls it.

So the count in this section is the count *the checker can see*, and it has now been wrong in both directions.
That is the argument for the baseline rather than for a number: what it makes visible is **movement**, and a
movement nobody can explain is the finding.

## 7. What this record does not decide

The kernel's API (PR 2), the adapter traits' exact shapes (PR 3), the minimiser (PR 4+), and whether the
governors' harness (item 4) shares the kernel or wraps it (WP12) — each PR carries its five-part statement.
Papaya CAS interleavings stay with Loom by decision (D13); a future kernel that models threads would revisit that
in this record first.
