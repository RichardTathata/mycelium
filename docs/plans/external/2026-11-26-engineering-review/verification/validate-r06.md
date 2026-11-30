# Round 6 validation — nine tickets against source

Checked by reading only, at HEAD `542df4ae` and against tag `v2.40.0`. Nothing was built or run.
The reviewer's logs (`evidence/checkout-*.log`) agree with every trace below, but I did not reproduce them.

**Tag vs HEAD.** `git diff --stat v2.40.0 HEAD` over `mycelium-wiki/`, `src/schedule.rs`, `src/schema_evolution.rs`,
`mycelium-core/src/schema_handle.rs`, `mycelium-reason/src/resume.rs`, `mycelium-core/src/kv_persist.rs` and
`src/agent/capability_handle.rs` shows no change to any implicated function. The only source change is three lines in
`advertise_capability` (the #794 caller-context marker), unrelated. So every finding holds identically at both targets,
and nothing since the tag has fixed any of them.

**Already known?** `gh issue list --search` (all states) for schedule period / sched last / FsStore / write_page /
coerce / rename migration / list_schemas / declare_requirement tombstone / await_ready returned nothing. No row in
`docs/operations/what-is-proven.md`, `docs/guide/deprecations.md` or the plans acknowledges any of the nine. Per-ticket
exceptions are noted below.

---

## 01 — Publish complete wiki page revisions (theirs: High)

1. **Verdict: CONFIRMED.** A defect against a stated contract.
2. **Evidence.** `apply_batch` (`mycelium-wiki/src/ingest.rs:104-114`) calls the default `write_pages`
   (`store.rs:122-128`), which loops `FsStore::write_page` (`fs.rs:324-349`). That force-writes each section
   (`fs.rs:332-334`) and then the manifest (`fs.rs:340`). The manifest holds only section ids and attributes
   (`model.rs:31-35`), not versions. `read` and `query` resolve each id to its highest version on disk
   (`fs.rs:263-267`, `294-296`, via `read_object`/`highest`, `fs.rs:110-143`). So a replacement of an existing id is
   visible the moment its hard link lands, before the manifest commits. The reviewer's cause is exact.
   On an error at section N, `?` at `fs.rs:333` returns with sections 0..N-1 replaced and the old manifest in place —
   the "manifest A, sections B, A" state, durable across reopen.
   Contracts contradicted: `fs.rs:15-17` ("entering via the manifest never observes a half-applied multi-section
   edit"), `store.rs:26-28`, `store.rs:104` ("Still torn-read-safe"), `store.rs:117` ("each page that did apply is a
   complete page"), `model.rs:27-29`.
   The manifest-last guarantee is true only for *new* section ids. The crate's own test covers only that case
   (`mycelium-wiki/src/fs/tests.rs:42`).
3. **HEAD:** yes, unchanged from the tag.
4. **Critique.** The concurrent-reader case needs no fault at all. The failed-write case uses `RLIMIT_FSIZE`, which is
   artificial but a fair stand-in for a full disk or a crash mid-page. `write_page` is documented as a "non-CAS
   convenience (page bootstrap / tests, one-shot imports)", but the curator's production ingest RPC uses it
   (`agent.rs:362`), so "test-only path" is not a defence. I would rate it **Medium**, High only if `FsStore` on a
   shared mount is a deployment you support for agent-read canon (`fs.rs:2-3` says it is the shape of one).
   The acceptance criteria imply a format change: the manifest must pin section versions, or the page must be staged.
   That is in tension with their third criterion and with the current design, where a curator body edit deliberately
   does not touch the manifest (`agent.rs:835-837`), and with `gc_below` deleting superseded versions immediately
   (`fs.rs:196`).
5. **Known?** No. `docs/features/wiki-substrate.md:59-61` lists `FsStore` not-built items (orphan GC) but not this.
6. **Sibling surface.** `query` (same resolution). The curator's own `apply_group` (`agent.rs:811-850`) writes each
   section by independent CAS, so a multi-section proposal round is also visible section by section; the blanket
   "never half-applied" sentence is false there too.

## 02 — Reset schedule progress when the period changes (theirs: High)

1. **Verdict: CONFIRMED**, and the ticket understates it.
2. **Evidence.** On success the loop reads only the slot from its own `sched/{id}/last/{node}` entry
   (`src/schedule.rs:711-712`), takes `max(old, new)` (`:713`) and writes it with the *new* period and phase (`:714`).
   `fleet_last` filters by period and phase (`:366`) and drops any entry more than 64 slots ahead (`:368-372`).
   After 1 s → 2 s the old slot (~1.79e9) is about twice the new one (~0.89e9): the entry is rewritten far ahead,
   ignored, `last` is `None`, and `decide` (`:259-299`) runs the due slot on time. The reviewer's cause is exact.
   **It is unbounded, not "three times".** Every success rewrites the same far-ahead value, so the due slot runs on
   every check interval (`check_interval_ms`, `:327-329`: a tenth of the period, 100 ms to 5 s) for as long as that
   node holds. The test stopped at three because it waited for three.
   The procedure is documented as supported: module doc `:36-39` and `docs/features/recurring-work.md:84-86` ("or stop
   it everywhere and start it again"). The module doc also promises "a restarted node's stale entry does not count
   against the fleet's" (`:30`).
3. **HEAD:** yes, unchanged.
4. **Critique.** High is fair. The reproduction is the documented rollout, on one healthy node, with real loops.
   Any lengthening triggers it (slot numbers scale with now/period, so even 1% is millions of slots). Shortening is
   safe because `max` picks the new slot, which matches their control. A phase-only change moves the slot by at most
   one and is benign. The acceptance criteria are consistent with the design ("never lowering it" within one
   declaration). They omit one thing: entries already poisoned on disk need handling, since no route clears a `last`
   entry (`:33-34`).
5. **Known?** No. The far-ahead test (`src/schedule_tests.rs:372`) covers a *foreign* node's entry only. The trace
   does say `ignored_last_far_ahead` once.
6. **Sibling surface.** Under `run_late`/`run_once` with other nodes' valid entries in view, the poisoned holder
   never advances its own entry, so it re-decides the gap each tick as well. The gateway run stream shares the loop
   (`spawn_schedule`, `:479`).

## 03 — Preserve a field when its rename is blocked (theirs: High)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `apply_rules` removes the source and discards `path_set`'s result
   (`src/schema_evolution.rs:141-144`). `path_set` returns `false` when an intermediate segment is not an object
   (`:94-106`, documented "a structural conflict — left unchanged"), but the source is already gone. `migrate_value`
   returns `Ok` (`:244-256`). The cause is as stated.
   It contradicts the module's governing rule, `:4-6` ("never silent best-effort coercion … detect, do not guess"),
   and `Coerce`'s "never a silent wrong value" (`:39-41`).
3. **HEAD:** yes, unchanged.
4. **Critique.** I would rate it **Medium**. It needs a payload whose destination parent is already a scalar, that
   is, input that does not fit the shape the migration author assumed. But silent loss with `Ok` is exactly what the
   module says it never does. The acceptance criteria offer "error or preserve"; an error needs a new `MigrationError`
   variant on a public enum, and `apply_rules` is public and returns `()`.
5. **Known?** No. `docs/plans/v2-wsf-schema-evolution.md` restates the rule and has no carve-out.
6. **Sibling surface.** `Rename` onto an existing destination overwrites it silently (`:106`). `Default` ignores the
   same `path_set` failure (`:146-149`), without loss.

## 04 — Preserve integer precision (theirs: Medium)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `coerce` to `"number"` parses every string through `f64` (`src/schema_evolution.rs:118`). So
   `"9007199254740993"` becomes `9007199254740992.0`, and `"42"` becomes `42.0`, which serde will not read as `u64`.
3. **HEAD:** yes, unchanged.
4. **Critique.** **Low to Medium.** The float result is pinned by the project's own test (`:359`,
   `assert_eq!(v["kg"], json!(12.0))`), so "12" → 12.0 is current intended behaviour, not an accident. The 2^53
   collision is a real silent wrong value but rare. The more practical half of the finding is the one the reviewer
   mentions in passing: any integer-typed consumer field fails to deserialize after this rule. That failure is at
   least loud (it surfaces downstream, which is the module's stated fallback). A fix changes a pinned test's output.
5. **Known?** Not as a gap; the pin at `:359` shows the float output was chosen.
6. **Sibling surface.** None found; `"string"` and `"bool"` are exact.

## 05 — Honor the late-work retry policy (theirs: Medium)

1. **Verdict: CONFIRMED.** A doc-versus-behaviour mismatch.
2. **Evidence.** The backlog is derived from the last *successful* slot (`fleet_last` → `decide`,
   `src/schedule.rs:646`, `:659`, `:274-294`). Only the success arm advances it (`:710-716`). The failure arm records
   and moves on (`:718-722`), writing the trace text "not retried: the runs after it go on" (`:720`). If nothing
   later in the tick succeeds, the next tick sees the same gap and runs the failed late slots again under the same
   keys. The contract is module doc `:53-54`. The reviewer's condition ("every remaining callback in the tick fails")
   is precise: one later success, late or on time, advances the marker past the failed slot.
3. **HEAD:** yes, unchanged.
4. **Critique.** **Low.** The work failed, and it is retried under the same idempotency key in a system that is
   at-least-once by design (`:15-19`). The harm is a trace line that says something untrue, plus repeated attempts of
   failing work with no backoff (stated as not built, `:56-57`). The existing test covers only the on-time-succeeds
   case (`src/schedule_tests.rs:439`). The honest fix may be to change the sentence, not the loop; their criteria
   assume the loop.
5. **Known?** No.
6. **Sibling surface.** An overrun or unacknowledged late run returns early (`:723-732`, `:733-752`) with the marker
   unchanged, so the whole backlog re-runs next tick by the same mechanism. `run_once`'s gap run likewise.

## 06 — Keep shared model demand visible (theirs: Medium)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `require_model` (`mycelium-reason/src/resume.rs:50-55`) calls `declare_requirement`
   (`src/agent/capability_handle.rs:263`), which spawns a persist task per call on the key
   `req/{node}/{ns}/{name}` (`:277-291`). `run_kv_persist_task` tombstones the key on exit
   (`mycelium-core/src/kv_persist.rs:133-144`); the surviving task rewrites it only at its next tick (`:107-129`).
   There is no reference count. `demand` reads the KV (`capability_handle.rs:536-538`). The cause is as stated.
3. **HEAD:** yes, unchanged.
4. **Critique.** Medium is fair, perhaps slightly high. The controlled Tokio clock is fine here; the result follows
   from the code with any clock. The window is up to one refresh interval, and only when this node is the sole
   demander. The provisioner does read `demanding_nodes.is_empty()` as "no demand"
   (`mycelium-wasm-host/src/provisioner.rs:1039`, `:1065-1068`), so a round in the window skips; the next round
   after the refresh picks it up. The criteria are sound and conflict with no invariant.
5. **Known?** No doc says "one handle per key".
6. **Sibling surface — wider than the ticket.** Every caller of `run_kv_persist_task` has it:
   `advertise_capability` (`capability_handle.rs:96-106`), the group form (`:423`), the gateway's client
   advertisement (`src/agent/http/caps.rs:139`, two SDK clients advertising one capability through one node), and
   `MeshHandle::advertise_persistent` (`mycelium-core/src/mesh_handle.rs:244`). A dropped duplicate *provider*
   handle withdraws a live capability for up to one interval, which matters more than the demand case.

## 07 — Enforce the model wait deadline (theirs: Medium)

1. **Verdict: CONFIRMED.**
2. **Evidence.** `await_ready` checks providers, then the deadline, then sleeps a fixed 250 ms
   (`mycelium-reason/src/resume.rs:89-100`). A timeout shorter than, or not a multiple of, 250 ms overshoots by up to
   250 ms, and a provider seen on the overshoot poll returns `Ok`.
3. **HEAD:** yes, unchanged.
4. **Critique.** **Low.** The doc says "~250 ms period" (`:86-88`), so the granularity is disclosed, though the cap on
   the last sleep is not. A 50 ms budget for a model install is a test-shaped input; real budgets are seconds to
   minutes. Returning a provider that is live now is not a wrong answer. The fix is one line (sleep the lesser of
   250 ms and the remainder).
5. **Known?** No.
6. **Sibling surface.** Not searched beyond this crate.

## 08 — Keep migrations out of the schema catalogue (theirs: Low)

1. **Verdict: CONFIRMED.** The colocation is deliberate; the leak is not acknowledged.
2. **Evidence.** Migrations are stored under `schemas/migrations/` (`src/schema_evolution.rs:24`, with the doc at
   `:21-23`: "Lives *under* the schema registry's `schemas/` prefix"). `list_schemas` scans `schemas/` with no
   exclusion (`mycelium-core/src/schema_handle.rs:163-175`), and `get_schema` reads any `schemas/{id}` (`:155-157`).
3. **HEAD:** yes, unchanged.
4. **Critique.** Low is fair. Their criterion "account for existing stored migration records" is the right caution:
   moving the prefix is a compatibility change across nodes.
5. **Known?** The prefix choice is documented; its effect on the catalogue is not.
6. **Sibling surface.** The reverse direction: `validate_schema_id` (`schema_handle.rs:214-238`) accepts
   `migrations/...`, so `publish_schema` can write into the migration namespace, and an object with
   `from`/`to`/`rules` would then be returned by `list_migrations` (`schema_evolution.rs:179-184`).

## 09 — Version effect of an identical wiki retry (theirs: contract question, Low)

1. **Verdict: CONFIRMED** as a real difference between stores; the question is a fair one.
2. **Evidence.** `FsStore::write_page` force-writes every section and the manifest (`fs.rs:332-340`); `force_write`
   always publishes head+1 (`fs.rs:202-211`, `183-198`) with no content comparison. `ingest.rs:13-15` says "an
   unchanged rewrite records nothing — already-applied pages are no-ops", which is true of `GitStore` only.
3. **HEAD:** yes, unchanged.
4. **Critique.** **Low, close to none in practice.** A `Conflict` means "re-read and re-apply" by contract
   (`store.rs:15-16`), and the curator's own path retries it up to eight times (`agent.rs:812-831`), so the token
   churn is absorbed. The fix is a sentence in `ingest.rs`, or a compare-before-write in `force_write`.
5. **Known?** No.
6. **Sibling surface.** The same sentence is repeated at `store.rs:117-118` and `ingest.rs:101-102`.
