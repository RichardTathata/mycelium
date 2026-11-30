# Round 9 validation (11 tickets) — read-only, by code reading

Sources: `the repository` at HEAD `542df4ae` (the reviewer's "supplied checkout", committed 2026-11-16) and tag `v2.40.0`.
Nothing was built or run; the reviewer's scripts were read, not executed.

**Revision note that matters.** The local checkout is 161 commits behind `origin/main` (`01bb75b2`, 2026-11-24). Of the files these
tickets touch, only `src/agent/a2a.rs` (+302/-50) and `mycelium-reason/src/route.rs` (+11, unrelated #802 work) differ on
`origin/main`. Between `v2.40.0` and `542df4ae` none of the defect sites changed (`a2a.rs` diff is test plumbing only; `route.rs` adds
`RouteError::Cancelled`; `govern.rs` adds `topology_overrides` to the snapshot). So all eleven hold at both reviewed revisions; ticket 01
is partly fixed on `origin/main`.

Line numbers below are at `542df4ae` unless marked `origin/main`.

---

## 01 · Acknowledged A2A cancellation is reversed — CONFIRMED (partly fixed on origin/main)

1. **Verdict:** CONFIRMED at v2.40.0 and 542df4ae. Cause as stated is accurate.
2. **Evidence:** `handle_tasks_cancel` answers `canceled` and removes the entry (`src/agent/a2a.rs:1045-1053`). The in-flight send still
   holds its `TaskReservation`; `TaskReservation::complete` does an unconditional `insert` (`a2a.rs:376-386`), called from the unary
   path (`a2a.rs:939-942`) and the stream path (`a2a.rs:1325-1328`, which then also emits `Step::Completed`). Note the asymmetry: the
   `Drop` path is conditional on the token precisely because "the entry may since be ... a cancel's removal" (`a2a.rs:392-396`);
   `complete` was not. The Quint replay drove the Python SDK's `send`, which is the pre-0.2 `tasks/send`
   (`mycelium-py/src/mycelium/a2a.py:293`, deprecated §46); the separate stream checks used 0.3 and 1.0, so the finding is not confined
   to the deprecated method.
3. **Still holds?** Yes at both reviewed revisions. **On `origin/main` the store half is fixed** by I4 PR 3a (`830fe52b`, 2026-11-16,
   #799, with #821's rounds): `complete` now writes only over its own reservation — "a cancelled task's entry is gone, and stays gone"
   (`origin/main:src/agent/a2a.rs:381-425`), and a cancel now revokes the call's term before removing the task
   (`origin/main:a2a.rs:1153-1240`). **The stream half remains on origin/main by stated design:** "An answer that arrives after the
   cancel removed the task reaches its sender only, as before" (`origin/main:a2a.rs:1169-1170`), and the stream still sends
   `Step::Completed` unconditionally after `reservation.complete` (`origin/main:a2a.rs:~1524-1527`). Whether the new call handle is
   minted in the reviewer's fixture configuration (no `tls`/authority) I did not trace; without it the cancel falls through to plain
   removal, which the conditional `complete` still covers.
4. **Critique:** High is over. The documented contract at the reviewed revisions is that cancel "ends a task's record and stops no
   work: a task runs inside its request and is done before a cancel can arrive" (`docs/reference/adapter-contract.md:15`,
   `mycelium-py/README.md:276,860`). So "work continued" is by design; what is a defect is that the record that was said to be ended
   came back as `completed` — and the doc's "done before a cancel can arrive" is simply false for a second connection, which is exactly
   what the reproduction uses. The reproduction is realistic (same principal, concurrent cancel; the file barrier only orders it).
   Medium: a misleading status, no authority or data crossing. The third acceptance bullet (distinguish stopping work from cancelling
   the visible task) is the distinction main now draws.
5. **Already known?** The area yes, the defect not by name: `docs/plans/identity-and-lifecycle.md:439,953` (I4: "tasks/cancel revokes
   before it removes"), `docs/guide/deprecations.md:4343` ("No door calls it yet ... the row's next PR"). No GitHub issue found.
6. **Sibling:** at 542df4ae, after the cancel removes the entry a *different* principal can reserve the same legacy id
   (`reserve_task`, `a2a.rs:413-429` sees `None`), and the first sender's unconditional `complete` then overwrites that principal's
   pending entry with a completed task owned by the first — closed by the same conditional write on main.

## 02 · Stream and poll report different task states — CONFIRMED (low)

1. **Verdict:** CONFIRMED, both halves; cause accurate.
2. **Evidence:** `reserve_task` inserts `submitted` (`a2a.rs:421-428`); the `working` event is only sent on the channel
   (`a2a.rs:1123`, `1193-1200`, also `1235`), never written to the store; `handle_tasks_get` renders the stored entry
   (`a2a.rs:1019-1021`). Unavailable skill: `Step::Failed` then `return` (`a2a.rs:1176-1181`), dropping the reservation, whose `Drop`
   removes the pending entry (`a2a.rs:389-397`) → `-32001 task not found`. Every other failed branch of the stream
   (`a2a.rs:1245-1281`, `1321-1340`) ends the same way.
3. **Still holds?** Yes at both, and on origin/main (`origin/main:a2a.rs:1306,1379`, the same `return` at ~1509).
4. **Critique:** Medium is over; Low. Half of it is documented: "a unary send answers at the end and `tasks/get` says `submitted`"
   (`docs/reference/adapter-contract.md:15`). The `working` event itself is a fixed 100 ms timer, not a provider signal
   (`a2a.rs:1184-1200`), so "stream is ahead of the store" is cosmetic. The failed-then-not-found half is the better point: a 0.3/1.0
   stream hands out a server-minted task id in a `Task` object and the id is unreadable a moment later; successful tasks are kept 300 s
   (`A2A_TASK_TTL`, `a2a.rs:519`). The reviewer's alternative (protocol error before exposing an id) fits the unary path, which already
   answers `-32602` for an unresolved skill (`a2a.rs:844-847`). I did not check the A2A specs' wording on terminal-task retention.
5. **Already known?** Only the `submitted` reading (adapter contract). Nothing on failed tasks. No issue.
6. **Sibling:** the unary send's failures leave no task either, but they return a JSON-RPC error and no id for 0.3/1.0, so only the
   legacy caller-chosen id is affected; `input-required` (`a2a.rs:1230`) is likewise stream-only.

## 03 · Nodes retain different tuning settings — CONFIRMED

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** the fleet intent is one key replaced whole (`publish_intent`, `src/agent/intent.rs:45-51`), but `apply_fleet` merges:
   `enabled` is written only when `Some` and only the params listed are touched (`src/agent/tuning_governor.rs:374-391`). `revert_fleet`
   (`:395-408`) runs only when no fresh applicable intent exists (`intent.rs:65-82`). So a replacing intent that omits `enabled` or a
   param leaves the superseded intent's values in force on every node that saw it, for as long as anything is republished.
3. **Still holds?** Yes at both and on origin/main (file unchanged).
4. **Critique:** Medium is fair, perhaps Low-Medium. The test copies KV bytes between two unconnected agents and steps the wall clock
   through the test seam — artificial, but it is the plain equivalent of a node that joined or restarted after the first intent was
   replaced. The "30 s past its TTL" framing is decoration: the divergence exists the moment the replacement lands; TTL only shows the
   stale values never expire. It contradicts the operator guide: "Nothing is ever permanently locked: a lock/ratchet is just the
   currently-winning intent, lifted by a newer one" (`docs/operations/tuning.md:129-131`), and the intent design's "management gone ⇒
   self-heal". The second acceptance bullet (independently leased settings) is a design option, broader than the defect; the minimal fix
   is revert-then-apply for unpinned fields. No invariant conflict (local pins stay sovereign).
5. **Already known?** No plan row, what-is-proven entry or issue found.
6. **Sibling:** the timing governor has the same shape — `apply` writes only in-range non-zero fields
   (`src/agent/timing_governor.rs:93-110`), so a replacement `TimingIntent` with a zero field leaves the earlier fleet value until the
   intent evaporates. The membership governor re-reads the intent every pass (`membership_governor.rs:216`) and is not affected.

## 04 · Inference routing drops one interval bound — CONFIRMED

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** `ModelQuery::constraints` is a `Vec<(String, CapConstraint)>` (`mycelium-reason/src/route.rs:296-298`);
   `eligible_with_fill` folds it with `CapFilter::with` (`route.rs:545-549`), which is a `BTreeMap::insert`
   (`src/capability.rs:75`, `:409-411`) — the last constraint per attribute wins, silently. `[Gte 8192, Lte 8192]` becomes `Lte 8192`
   and admits 4096.
3. **Still holds?** Yes at both and on origin/main.
4. **Critique:** Medium is slightly over; Low-Medium. A range on one attribute is a natural query and the public type invites it, but
   no shipped caller or test passes two constraints on one attribute (`mycelium-reason/tests/reason.rs:217,224` use one), and the docs
   show only single bounds. The consequence is a wrong candidate (an undersized context window), not an authority crossing — row R's
   locality/data-class decision goes through the evaluator, not this filter. Acceptance criteria are proportionate; note the real limit
   is in core's `CapFilter` (one constraint per attribute), so the fix is either evaluating the list in the reason crate or changing a
   serialised core type (`CapFilter` is gossiped in `req/` entries) — the former is the contained one.
5. **Already known?** No.
6. **Sibling:** `CapFilter::with` itself replaces silently for every Rust caller (doc: "Builder-style attribute addition",
   `capability.rs:408`); the declarative path `src/capability_config.rs:793` folds a map, which cannot repeat a key.

## 05 · Collection drops queued telemetry on a journal read error — CONFIRMED (low)

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** `SpanCollector::collect` drains the tap with `try_recv` and advances `seen_dropped`/`seen_tap_dropped`
   (`src/span_export.rs:342-350`), then reads the journal with `?` (`:354`); an `Err` discards `out`. The tap is the collector's only
   source for decisions ("never drains the ring", `:308-312`), so the spans and both drop deltas are gone for good though the sink
   still holds the records.
3. **Still holds?** Yes at both and on origin/main (file unchanged since the tag).
4. **Critique:** Medium is over; Low. A journal that does not exist reads as empty (`:338-339`), so the trigger is a genuine I/O error
   on an existing path (EISDIR in the test; permissions, a failing disk) — rare, and the test's directory-at-the-file-path is contrived
   though legitimate. It is telemetry, not evidence: the journal cursor is not advanced on error and the records remain readable by
   hash. The part worth fixing is the lost drop counts, because the module's stated property is that loss is counted, never silent
   (`a_full_sink_is_reported_not_silent`, `:720`). Acceptance criteria are proportionate; "document which behaviour" matters because
   `Collected` has no partial-result shape today (`#[non_exhaustive]`, so adding one is cheap).
5. **Already known?** No. The feature page lists other uncounted losses (`docs/features/span-export.md:77-78`) but not this.
6. **Sibling:** none found — `collect` is the only reader; `otlp::export` has no fallible step after a drain.

## 06 · A critical alert targets the wrong group — CONFIRMED

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** the flap tracker is keyed by (group, node) (`src/agent/emergent.rs:404-422`, fed at `:1008-1010`) but only the
   aggregate count is stored (`ctx.membership_flaps`, `:1010`, `FleetSnapshot.membership_flaps`, `:895,934`). `diagnose_fleet` escalates
   *every* conflicting governed group to `governed_group_thrash`/Critical when that aggregate is `> 0` (`:1146-1160`), with text that
   asserts a cause for the named group.
3. **Still holds?** Yes at both and on origin/main (file unchanged).
4. **Critique:** Medium is fair for an alerting surface, Low-Medium overall: it is advisory diagnosis, and the text does say
   "pair(s) fleet-wide". But the docs overstate what the code knows: `docs/operations/metrics.md:86` describes the gauge as "governed
   groups whose membership is *flapping*" when it counts any (group, node) pair, governed or not, and the shipped alert rule
   (`docs/operations/diagnostics.md:314-321`) pages on it. The reproduction is realistic — any ungoverned group churning within 60 s
   suffices; the paused Tokio clock only speeds the detector ticks. Acceptance criteria fit "detection, not prevention" (they ask for
   better attribution, no enforcement). The remark that a transition cannot establish *which controller* caused it is correct and goes
   beyond the defect.
5. **Already known?** Design recorded in `docs/plans/legible-emergence.md:223-224` as an aggregate rule; the misattribution is not
   acknowledged. Issue #56 is the pattern it was built for. No issue for this.
6. **Sibling:** the `/gateway` diagnosis and `/stats` (`src/agent/http/node.rs:203`) expose the same aggregate; with ticket 10 an
   inverted band is a permanent "conflict", so any flap anywhere makes that group a permanent Critical.

## 07 · An unavailable occupancy feed marks a warm model cold — CONFIRMED

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** `OllamaProbe::probe` calls `.send().await?.json()` on `/api/ps` with no status check
   (`mycelium-reason/src/ollama.rs:112-120`); a body without a `models` array leaves `OllamaModelState::default()` (cold, no VRAM,
   `:122-131`). `/api/show` *is* status-checked (`:140-145`). The refresher treats `Ok` as fresh and re-advertises (`:229-236`),
   against its own doc: "A failed probe is logged and the last-good ad stands" (`:213-216`).
3. **Still holds?** Yes at both and on origin/main (file unchanged).
4. **Critique:** Medium "for deployments using the refresher" is fair; Low-Medium overall. Only a non-2xx with a *JSON* body trips it
   (a proxy's HTML 503 is a parse error and keeps the last-good ad) — Ollama's own errors are JSON, so the fixture is realistic, though
   how often `/api/ps` itself answers 503 I cannot say from reading. Effect is soft state, self-correcting on the next good poll: a
   warm-only query loses a candidate. Acceptance criteria are exact and narrow.
5. **Already known?** No.
6. **Sibling:** a 200 whose body lacks `models` (schema drift, a proxy's JSON) is also read as cold by the same lines; the criteria's
   "unusable process-list response as an error" covers it. `src/agent/llm.rs:184` is the other `.json()` site — not checked in depth.

## 08 · Nonblocking sends wait for completion — CONFIRMED-BUT-BY-DESIGN (undeclared gap)

1. **Verdict:** behaviour real; a deliberate, stated model, but the unsupported option is neither refused nor documented.
2. **Evidence:** `SendRequest::current` reads `message`, `metadata`, `contextId` and never `params.configuration`
   (`src/agent/a2a.rs:266-332`); `dispatch_send` awaits the provider for up to 120 s before answering (`a2a.rs:853`, `905-910`,
   `939-942`). The design is stated in code: "Every task here is complete when its send returns" (`a2a.rs:271-273`, module doc
   `:33-34`, the `-32004` text at `:278`), and the adapter contract: "a task runs inside its request" (`docs/reference/adapter-contract.md:15`).
3. **Still holds?** Yes at both and on origin/main (no `configuration`/`blocking`/`returnImmediately` anywhere in `a2a.rs`).
4. **Critique:** Medium is over; Low. The caller gets a correct, completed task, later than asked; nothing is lost. Honouring the
   option is a feature (a detached dispatch and a task store that tracks running work), not a fix, and it interacts with tickets 01/02.
   The third acceptance bullet (say so beside the card) is the proportionate one: `docs/features/a2a.md` "Not built" lists push
   notifications but not nonblocking sends, and `docs/guide/08-a2a-interop.md` does not mention the option. Whether 0.3/1.0 make
   honouring it mandatory I could not verify by reading the repo. The 400 ms window is a fair observation method.
5. **Already known?** The model is documented; the ignored option is not. No issue. CI's `a2a-sdk` job evidently passes with a stock
   client, so default clients are unaffected.
6. **Sibling:** none — every send generation goes through `dispatch_send`.

## 09 · Exported spans name a parent in another trace — CONFIRMED (low)

1. **Verdict:** CONFIRMED; cause accurate; contradicts the feature page.
2. **Evidence:** `RecordSpan::parent_span_id` returns the parent hash's first 8 bytes whenever the *child* has a correlation
   (`src/span_export.rs:244-247`); `otlp::emit` builds the parent context from that id and the child's trace id (`:404-413`). The
   trace id is the hash of the record's own correlation (`:229-235`), so a parent in another run, or with no correlation, lives in a
   different trace. The feature page says otherwise: "A parent named across runs is an attribute, not a link"
   (`docs/features/span-export.md:82`); the code's own doc only promises the no-correlation case (`:242-243`), and the unit test covers
   only that (`:637-653`).
3. **Still holds?** Yes at both and on origin/main (file unchanged).
4. **Critique:** Medium is over; Low — a dangling parent in a trace viewer, with the full hash still in `mycelium.parent`. The
   reproduction is clean (real SDK exporter interface, 16 pairs; 9 = 6 different-run + 3 uncorrelated-parent). The first acceptance
   criterion asks for something a `RecordSpan` cannot know: it holds the parent's hash, not the parent's correlation, and the collector
   is stateless across batches. Delivering it means a lookup (the by-hash read exists) or a bounded seen-set — or correcting the page's
   sentence and using an OTel span *link* for cross-trace parents. The reviewer does flag "parent whose run is unknown or whose record
   has not arrived", which is that problem.
5. **Already known?** No; the page claims the opposite.
6. **Sibling:** evidence-journal spans take the same path (`from_evidence`, `:184-196`), so a cross-run `parent` on an evidence record
   exports the same dangling link.

## 10 · An impossible membership band replaces a valid one — CONFIRMED

1. **Verdict:** CONFIRMED; cause accurate, including the second entry point.
2. **Evidence:** `MembershipIntent::new` stores the limits (`src/agent/membership_governor.rs:52-54`); `publish_membership_intent`
   writes without a check (`:359-362`); the HTTP route parses `min`/`max` and publishes through its own path with no relation check
   (`src/agent/http/govern.rs:758-763`, `789-796`). Readers take the band as given: `detect_governed_group_conflicts` /
   `governed_group_statuses` (`src/agent/emergent.rs:124-128`, `:812-814`) and the governor's join/leave probabilities
   (`membership_governor.rs:~286-292`).
3. **Still holds?** Yes at both and on origin/main (both files unchanged at the defect sites).
4. **Critique:** Medium is slightly over; Low-Medium. It is an operator's own mistake accepted silently, and the route already refuses
   other malformed bodies (`govern.rs:757-762`), so refusing this is consistent. The reviewer is careful to say churn was not measured;
   from reading, with `min > max` every size is a conflict and the governor has a join pull below `min` and a leave pull above `max`,
   so oscillation damped by spacing is plausible — not verified. One caution on the criteria: validating at the two publishers does not
   conflict with "detection, not prevention" (these are agent-layer doors, not a Layer I write guard), but any admitted member can write
   `sys/govern/membership/{group}` directly, so the readers should also treat an inverted band as invalid; the ticket asks only for the
   publishers.
5. **Already known?** No.
6. **Sibling:** the readers above; `units/declare` and any declaration path that sets a band were not traced.

## 11 · Corrected profile types publish old values — CONFIRMED (low, as rated)

1. **Verdict:** CONFIRMED; cause accurate.
2. **Evidence:** `ModelProfile::set` routes a correctly typed `ctx_window`/`family` to the typed field and anything else to `extra`,
   clearing `extra` only in the fallback arm (`mycelium-reason/src/route.rs:150-159`); `meta_capability` writes the typed fields and
   then every `extra` entry over them (`:162-174`). So a mistyped-then-corrected value leaves the stale `extra` copy winning in the ad.
   The doc promises "A repeated key replaces the earlier value" (`:129-131`).
3. **Still holds?** Yes at both and on origin/main.
4. **Critique:** Low is right. It needs a caller to set a reserved key with the wrong type first; `OllamaModelState::apply` sets typed
   values. Realistic route: a profile built from loosely typed configuration.
5. **Already known?** No.
6. **Sibling:** the reverse order has the same flaw (typed value first, then a mistyped one: the field keeps the old value and the ad
   publishes the mistyped one); `extra` is a public field, so a caller can create the shadow directly.

---

## Not verified
- Nothing was executed; every verdict is from reading. The evidence logs agree with the code paths traced.
- The A2A 0.3/1.0 specification text (terminal-state finality, whether `blocking=false`/`returnImmediately` is mandatory, retention of
  failed tasks) was not consulted.
- On origin/main, whether the cancel's call handle exists in the reviewer's fixture configuration, and so which branch of the new
  `handle_tasks_cancel` their test would take.
- Membership churn under an inverted band (ticket 10) and how often Ollama's `/api/ps` returns a JSON 503 (ticket 07).
- `evidence/task_1.itf.json` and `specs/task_lifecycle.qnt` were not read; the Python driver and the logs were, and they state the
  cancel/complete ordering fully.
