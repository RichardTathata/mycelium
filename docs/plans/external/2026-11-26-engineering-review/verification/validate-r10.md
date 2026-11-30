# Round 10 validation (12 tickets) against the repository @ 542df4ae and tag v2.40.0

Method: read-only. Every ticket, its reproduction (tests/, replay/tests/, python/, examples/) and the relevant
Mycelium source were read; nothing was built or run. "Holds at both" below rests on
`git diff --stat v2.40.0 HEAD` over the files involved: of those, only `src/declare.rs`, `src/agent/llm_handle.rs`
(doc comment only), `src/agent/capability_handle.rs` (+3 lines, unrelated), `mycelium-core/src/sim_seam.rs`
(test-only wall pin) and `mycelium-core/src/connection.rs` changed; the defective lines are present in both.
`gh issue list --search` found no issue for any of the twelve. Line numbers are HEAD.

Not verified by reading (would need a run): the reviewer's exact counts (27/32 histories, 6/8 orders, 12 draws),
and whether `slice::sort_by` actually panics on the non-total comparator in ticket 11 at larger provider counts.

---

## 01 · Governed group dispatch uses old membership — CONFIRMED

1. Verdict: CONFIRMED, a defect. The stated cause is accurate.
2. Evidence:
   - `src/agent/emergent_groups.rs:209-210` removes governor-owned groups from `want_joined`, so the watcher never
     calls `spawn_group_membership` (the only writer of `gcap/{group}/...`, lines 268-287, 313-337) for a governed group.
   - `src/agent/emergent_groups.rs:253-254` excludes governor-owned groups from the leave sweep, so a `GroupProjection`
     already in `joined` (the node joined emergently before the intent was published — the reproduction's "south")
     is never dropped; its task keeps re-asserting `gcap/` every 60 s (line 396-399).
   - `src/agent/membership_governor.rs:345` — the governor's only actuation is `emit_membership` (`grp/` + local
     boundary, `emergent_groups.rs:448-467`). It never starts or cancels a projection.
   - `src/agent/wiring.rs:135-159` builds group providers purely from `gcap/`; it does not consult `grp/`. So the
     drained group stays `Wired` with the old contributor and the governed-joined group is `Unwired`.
   - `wiring.rs:40-43`: dispatch to a `Group` provider is `SignalScope::Group(name)`; with zero members nothing admits it.
3. Holds at HEAD and v2.40.0 (files unchanged).
4. Critique: priority fair for anyone combining `provides` with a membership intent; I'd call it High-for-that-combination /
   Medium overall — the feature page's own example (`elastic_intent`, `rush-pool`) does not appear to route by a
   group `provides` capability, so the mainstream governed path is unaffected. The reproduction is realistic
   (single node, public API, real governor; draining an emergent member is the canonical drain). Acceptance criteria
   are compatible with the invariants (governor keeps authority; nothing asked of Layer I).
5. Already known: no. `docs/features/governed-membership.md` "Not built" lists unchecked in-process joins and the
   band being a target; nothing about projections. `docs/guide/02-capabilities.md:366-378` says the library
   maintains `gcap/` projections for members, without a governed carve-out. Closed issue #56 is the inverse
   problem (auto-join overriding the governor), whose fix (the two exclusions above) introduced this.
6. Sibling surface: (a) `requires` opacity (`sys/load/{self}/group-req/...`, same task) is likewise never tracked for
   a governed joiner and never cleared for a governed leaver; (b) electorate groups are governor-owned "for good"
   (`emergent_groups.rs:147-149`) so an electorate group with `provides` never projects; (c) by reading, after an
   intent evaporates `joined` still holds the drained group, so line 219 skips the re-join `emit_membership` — the node
   projects `gcap/` but is not re-added to `grp/` (inference, not run).

## 02 · Removed skills remain at the gateway — CONFIRMED

1. Verdict: CONFIRMED, both paths; cause accurate.
2. Evidence (`src/declare.rs`):
   - Partial batch: `declared_skills` is a local (line 256); the PUT's `?` at line 264 returns before line 267 publishes
     it to `self.skills`, so an earlier successful PUT in the same tick is untracked. On retry, if that file was removed
     meanwhile, nothing ever DELETEs it.
   - Failed removal: line 267 replaces `self.skills` before the DELETE; line 270 is `let _ = self.send(... DELETE ...)`;
     line 273 sets `self.seen = now`, so the next tick is `Unchanged` (line 179-181) and the template is forgotten.
3. Holds at both (v2.40.0 lines 248-265 are the same code).
4. Critique: priority High-for-watched-deployments is a little high — I'd say Medium: a prompt template left served
   is stale configuration, not an authority bypass, and the trigger is a failed gateway call. But it contradicts a
   written contract: `docs/features/declare.md` — "a removed skill file's template is deleted. A retraction the gateway
   does not confirm is said — in the tick's warnings ... never counted retracted; it lapses with its lease." #767's
   review (M1) fixed exactly this for unit handles (`drop_handle`, lines 143-148, 213-217, 249-253) and missed the
   skill DELETE; and a prompt template has no lease to lapse with. The 503 is injected by a relay, a fair stand-in
   for any proxy or transient failure. Acceptance criteria are reasonable; "the operator must be able to tell when
   work is still pending" needs a new `Tick` shape or warning — additive.
5. Already known: no issue; the feature page claims the opposite.
6. Sibling surface: `Watch::retract` (lines 304-313) retracts unit handles only — Ctrl-C leaves every declared
   template in place; and `self.skills` is in-memory, so a restarted watch never deletes templates the previous
   process declared.

## 03 · Retiring a prompt disables its replacement — CONFIRMED

1. Verdict: CONFIRMED; cause accurate on both halves.
2. Evidence:
   - Both registrations advertise the same key: `src/agent/llm_handle.rs:75-76` -> `capability_handle.rs:96-98`
     (`cap/{node}/{ns}/{name}`), each with its own `run_kv_persist_task`.
   - `mycelium-core/src/kv_persist.rs:133-144`: on cancel the task tombstones the key unconditionally — no check that
     another live task owns it. The replacement's task re-writes only on its next 30 s tick, hence "no provider" until refresh.
   - Shared backend: `llm_handle.rs:88-92` removes the registry entry when `Arc::ptr_eq(current, &registered)`; with one
     `Arc` reused the old handle's cleanup removes the replacement's backend, and nothing re-inserts it -> `skill_not_found`
     (`src/agent/llm.rs:387`) for as long as the replacement lives.
3. Holds at both (only the doc comment changed since v2.40.0).
4. Critique: Medium is fair for the shared-backend half (permanent, silent, advertised-but-uncallable), Low for the
   30 s gap. The reproduction is legitimate: the code comment at `llm_handle.rs:79-82` states the intent — "if the skill
   was re-registered under the same id while this handle was alive, dropping the OLD handle must not delete the NEW
   backend" — so overlap-then-drop is a supported pattern, and the ptr_eq guard simply does not deliver it when the
   Arc is shared. Paused tokio clock and an un-started node are artificial but do not create the behaviour.
5. Already known: the same-key tombstone hazard is known in general — `src/declare.rs:202-204` ("one KV key per `ns/name`
   means the other order would tombstone the new advert") and the declare page — but worked around there, not fixed at
   the persist task; not acknowledged for `register_prompt_skill`.
6. Sibling surface: every `run_kv_persist_task` user advertised twice under one key — `advertise_capability` itself
   (re-advertising with new attributes, then dropping the old `CapabilityReg`), and by the same shape requirement,
   service and tool beacons (not each checked).

## 04 · Dispatch and lookup disagree on provider age — PARTIALLY (behaviour real; contract only names `resolve`)

1. Verdict: PARTIALLY. The disagreement is real; whether it is a defect depends on a contract the docs leave
   ambiguous, which the ticket itself says.
2. Evidence: `max_age` is applied in `capability_handle.rs:148-151` (`resolve`) and `capability_ops.rs:252-253`
   (`resolve_filter_at`, behind `shard_for`). `wiring_snapshot` (`src/agent/wiring.rs:118`, `:143`) and `demand_snapshot`
   (`src/agent/demand.rs:38,53,66`) check only `CapEntry::is_fresh`. `signal_wired_via` dispatches whatever
   `wiring_snapshot` returns (`wiring.rs:78-85`).
3. Holds at both.
4. Critique: Medium is over; Low. The field doc is explicit: `src/capability.rs:80-85` "If set, `resolve` skips
   capabilities whose KV entry has not been refreshed within this window"; only the builder (`:401-402`, "each matched
   capability") reads generically. Since #734 every reader already drops an ad after three refresh intervals, so
   `max_age` only matters when a caller wants a window tighter than 3x refresh. The reproduction uses the test-only wall
   step and hand-seeded KV entries — fine for showing the code path. One caution on the acceptance criteria: "reuse the
   same freshness calculation in ... demand counting" changes what `demand()` reports for a runtime-only field that is
   `#[serde(skip)]`; a stored requirement never carries it, so gossiped demand cannot honour it — the fix is local callers only.
5. Already known: not tracked; the doc scoping is the nearest acknowledgement.
6. Sibling surface: `watch_capabilities` (`capability_handle.rs:226-236`) also ignores `max_age` although its initial
   snapshot (`self.resolve`) honours it — the same watcher disagrees with itself; also `watch_wiring`, `watch_demand`,
   `resolve_wiring_with_locality`.

## 05 · A temporary gateway failure prevents deployment — CONFIRMED

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: `src/declare.rs:63-65` `refuses_the_watch` is true only for no answer, 401, or 403+insufficient scope.
   Any other status — 503 included — falls to lines 239-241: `self.seen = now; ... Tick::Rejected`, and line 179
   returns `Unchanged` until a file's mtime/size changes. No handle is held, so `heartbeat` (282-298) cannot notice either.
3. Holds at both (v2.40.0 lines 63, 229-232).
4. Critique: Medium is fair, perhaps slightly high: the failure is printed (`rejected: the gateway refused unit ...`)
   and exits 1 if it is the first tick (`:476`). "Not retried until a file changes" is deliberate (`Tick::Rejected` doc,
   `:47-49`, #667 D6) for content refusals; the defect is that 5xx/429 are classified as content. The node itself can
   answer 503 on some routes (`src/agent/http/grants.rs`, `node.rs:66` while starting); I did not find a 503 on
   `units/declare`, so in practice this needs a proxy or a starting/overloaded front — plausible. Acceptance is proportionate.
5. Already known: no.
6. Sibling surface: worse variant on an edit — the previous handle is DELETEd first (`:212-217`), the new declare gets a
   5xx, the put-back at `:231-235` is attempted once and its failure ignored, then `seen = now`: a previously healthy
   unit is left undeclared and not retried. Skill PUT failures take the other path (`?` -> `Err`, retried), so the two
   halves of one tick classify the same 503 differently.

## 06 · Simulated random draws repeat — CONFIRMED

1. Verdict: CONFIRMED; cause exactly as stated.
2. Evidence: the per-stream draw counter lives in `Seams` (`mycelium-sim/src/seams.rs:195` field `rng_seq`, `:232-234`),
   initialised empty by `Seams::new` (`:200-202`). The core adapter builds a fresh `Seams` per call
   (`mycelium-core/src/sim_seam.rs:481` in `installed::with_seams`; same at 332/371/404/...), so `Sources::rng(stream, 0)`
   (`seams.rs:98-108`) is evaluated every time: one constant per (seed, stream). `rng_u64_from`/`rng_f32`/`rng_usize_below`/
   `rng_shuffle` all go through it (`sim_seam.rs:826-940`).
3. Holds at both (v2.40.0 `sim_seam.rs:467`).
4. Critique: Medium "for simulation coverage" is fair and correctly scoped — `sim` is off in every shipped build, and
   replay fidelity is intact. But it is a real hole in what a recording explores: under a kernel every `nonce` is the
   same value, the governor's `govern` roll (`membership_governor.rs:296`) and the shed roll never vary within a run,
   and a shuffle is driven by one repeated draw. The existing test `recorded_draws_replay_as_themselves`
   (`sim_seam.rs:1866-1885`) asserts only recorded == replayed, which four identical values satisfy. Acceptance
   criteria are sound; note a fix changes every recorded value, so corpus bundles recorded from seeds would need
   re-recording (replay of existing traces is unaffected — the kernel supplies recorded results).
5. Already known: no (no ledger row, no issue, no comment).
6. Sibling surface: `SimContext` already carries cross-call state for file offsets (`offsets`, `sim_seam.rs:257-259`)
   precisely because `Seams` is per-call; the RNG counter is the one piece of per-`Seams` state that was not hoisted.

## 07 · Existing watchers miss provider expiry — CONFIRMED

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: `watch_capabilities` re-scans only on `prefix_rx.changed()` (`src/agent/capability_handle.rs:214-216`);
   `watch_wiring` only on `cap_rx`/`gcap_rx` changes (`:488-492`). Expiry is a read-time judgement
   (`CapEntry::is_fresh` against the wall clock, `:234`, `wiring.rs:118`) that produces no key change, so a quiet store
   never re-evaluates.
3. Holds at both.
4. Critique: Medium is fair. It contradicts the feature page: `docs/features/capability-discovery.md:8-9` — "discarded by
   every reader — `resolve`, the watch, the A2A card ..." and rule `kv.expiry`'s trigger list names "watch, wiring".
   Realism: with another live provider of the same `ns/name`, its refresh (same key suffix) wakes the watcher within
   one interval, so the gap self-heals; the case that never heals is the last provider crashing — exactly when
   `watch_wiring` should flip to `Unwired`. The reproduction (hand-seeded entry, real sleep) is fair. Acceptance asks for
   a timer at the next freshness boundary; that timer must go through `sim_seam` (the clock invariant), which the ticket
   does not mention.
5. Already known: no. The gap was created when #734 made expiry time-based at every reader without giving the
   push readers a clock.
6. Sibling surface: `watch_requirement` (`:317`), `watch_demand` (`:541`), the consolidated opacity watcher
   (`capability_ops.rs:464-467`, wakes on any `cap/` change or registry notify), and the group task's `requires`
   satisfaction (`emergent_groups.rs:402-403`) share the change-only wake.

## 08 · A new replay bundle inherits an old failure — CONFIRMED

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: `mycelium-sim/src/bundle.rs:144-173` — `create_dir_all`, overwrite `build.json`/`config.json`/`choices.trace`,
   write only the optional files the new bundle has; nothing removes a prior `witness.json`, attachment, `initial/*`
   or `inputs/NNNN-*`. `Bundle::read` (`:179-200`) takes any `witness.json` and any `KNOWN_ATTACHMENTS` file present,
   so `can_prove_its_failure()` (`:139-141`) is true for a run that had no witness.
3. Holds at both.
4. Critique: Medium "for replay evidence" is slightly high; Low-Medium. Directory reuse is not exotic — it is the
   project's own corpus workflow (`tests/schedule_replay.rs:206`, `tests/faults_recovery_replay.rs:68`,
   `mycelium-core/src/persistence.rs:2330` re-record into a fixed directory), but those live in git where a stale file
   shows in the diff, and I found no caller that alternates witnessed and unwitnessed bundles in one directory.
   Acceptance: "reject a non-empty destination" would break that re-record workflow; "publish a coherent replacement"
   is the compatible option. "A failed replacement must leave a coherent prior snapshot" asks for atomic replace —
   broader than the defect.
5. Already known: no.
6. Sibling surface: the write is also non-atomic (a failure mid-way leaves new `choices.trace` with old `config.json`);
   `inputs/` names are index-prefixed so a shorter list leaves a stale tail.

## 09 · Recorded text loses line breaks — CONFIRMED (latent for today's production callers)

1. Verdict: CONFIRMED at the `mycelium-sim` API; cause accurate.
2. Evidence: `mycelium-sim/src/trace.rs:113-125` `to_line` writes `result` raw; `to_text` (`:171-178`) joins with `\n`;
   `parse` (`:184-221`) uses `str::lines()`, skips blank lines (`:187-189`) and rejects a line that fails `Choice::parse`.
   So an interior LF/CRLF yields a second, malformed line (read error); a trailing LF yields a skipped blank line and
   a trailing CR becomes `\r\n` which `lines()` strips — both replay silently shortened. `Seams::input`
   (`seams.rs:339-344`) passes the producer's string straight through.
3. Holds at both.
4. Critique: Medium "for exact replay" is fair for the API, Low for shipped use today. The only production callers of
   the input seam are `src/effects/external.rs:994` and `:1103`, which pass compact single-line tags — although
   `encode_send` (`:820-832`) embeds a destination's error text in `failed {m}` / `unauthorised {leg} {reason}`, which can
   carry a newline. The module doc advertises the seam for "an LLM's completion" (`sim_seam.rs:854-862`), which is
   multiline by nature, so the hole is in the path the design points at. The silent-shortening half is the serious one:
   it is precisely "a trace that replays a different run while looking like the same one", which `trace.rs:196-213`
   says the parser exists to refuse. That comment also records the assumption ("Our recorder emits none of these") —
   an acknowledged limit on the read side, unguarded on the write side. The trace schema is declared fixed
   (`trace.rs:3-4`), so "versioned encoding with a reader for existing traces" is the right ask, and it is a format
   change; the cheaper criterion (refuse at write) is also offered.
5. Already known: partially — the CR case on parse (fuzz finding, 2026-09-22); not the write side, not LF.
6. Sibling surface: `request`, `stream` and `node` are written raw too; a tab or newline in `request` shifts fields or
   splits the line (`Choice::parse` gives only `result` the remainder). `FsOutcome::Err(e)` carries OS error text the same way.

## 10 · Persistent sender counts omit local delivery — CONFIRMED (narrower than stated)

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: local emit goes `emit_signal` -> `deliver_locally` (`mycelium-core/src/ops.rs:30-65`, call sites `:102`,
   `:139`, `:178`) -> `SignalHandlers::deliver`, which records the in-memory sender log (`signal.rs:1070`). The
   `sys/quorum/{kind}/{sender}` write exists only on the network receive path (`mycelium-core/src/connection.rs:942-960`).
   `quorum_persistent` (`kv_handle.rs:482-499`) and `last_signal_persistent` (`mesh_handle.rs:268-285`) read only those keys.
3. Holds at both (the connection.rs changes since v2.40.0 are elsewhere).
4. Critique: Medium is a little high; Low-Medium. For a Cluster/Group signal, any peer that subscribes to or queries
   the kind writes the emitter's evidence and gossips it back, so the emitter's own entry usually arrives. The gap is
   real where no other node writes it: a self-addressed signal (the reproduction), a single node, or — the realistic
   one — an observer that is itself one of the K nodes checking in while the others merely relay (since 2.32 a relay
   writes nothing, `docs/guide/deprecations.md` §30). Nothing documents own emissions as excluded; §30 describes
   evidence as written by a node "that admitted a signal", and local delivery is an admission. Acceptance criteria
   respect the pinning/rate limits. One design note the ticket omits: the receive path appends to the WAL
   (`connection.rs:952-954`, async) and the emit path is synchronous, so the fix must keep apply-then-WAL without blocking emit.
5. Already known: no.
6. Sibling surface: all three local-delivery sites in `ops.rs` (102, 139, 178); a `watch`'s persistent fallback reads
   the same keys.

## 11 · Unavailable latency disrupts provider ranking — CONFIRMED (and possibly under-rated)

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: `src/agent/wiring.rs:205-223` `cmp_optional_capvalues` maps `partial_cmp_cap(..) == None` to `Equal`
   (`:213`); `rank_node_matches` (`:175-181`) and `wiring_snapshot` (`:161-163`) sort with it. The comment at `:200-204`
   describes this as intended ("fall through to Equal so the surrounding stable sort preserves insertion order"), which
   contradicts the public type doc `src/capability.rs:57-60` ("or whose value is incomparable, e.g. `Float(NaN)`) sort to
   the end deterministically") and `wiring.rs:98`.
3. Holds at both.
4. Critique: Medium "for ranked selection" is fair; I would not lower it and there is an argument for raising it.
   NaN-equals-everything is not a total order, and neither is the cross-type case the ticket does not mention:
   `partial_cmp_cap` (`capability.rs:324-333`) returns `None` for `Integer` vs `Float`, so one provider advertising
   `latency = 7` and another `7.5` trips the same path with no NaN anywhere — a far likelier input, and any admitted
   member chooses its own attributes. Separately, `slice::sort_by` is documented as allowed to panic when the comparator
   is not a total order; with four providers it will not, at larger counts it may. I could not settle that by reading —
   it needs a run. The reproduction (typed attributes, hand-seeded KV) is fair. Acceptance is proportionate.
5. Already known: no; the code comment shows the behaviour was chosen, the type doc promises otherwise.
6. Sibling surface: `better_value` (`wiring.rs:185-198`) uses the same `unwrap_or(Equal)`, so a group's "best" value is
   whichever contributor was scanned first when values are incomparable — order-dependent group ranking.

## 12 · A valid prompt gets a misleading warning — CONFIRMED

1. Verdict: CONFIRMED; cause accurate.
2. Evidence: `src/declare.rs:259-261` tests `text.contains("{{input}}")`; the renderer trims the variable name
   (`src/agent/prompt.rs:88`) and substitutes `node_id`, `skill_name`, `timestamp` and context keys (`:89-103`).
3. Holds at both (v2.40.0 line 251).
4. Critique: Low is right. A warning only; the template is deployed and renders correctly.
5. Already known: no.
6. Sibling surface: the opposite miss — a template naming a context variable the caller never supplies renders as an
   error (`prompt.rs:98-101`) and the watcher says nothing; the check and the renderer share no code.

---

## Pattern in the reviewer's method

Strengths: every stated cause matched the code at the cited file, on both revisions; reproductions use public APIs
with passing controls beside each failure; scope limits are stated honestly (04 quotes the doc that narrows the
contract, 06 says it is simulation-only, 01 separates "dispatch decided" from "signal received"). Several findings are
contradictions between a written contract and the code (02, 07, 11) rather than opinions.

Weaknesses: priorities run about half a step high where the trigger is narrow (04, 08, 10) and "Medium" is used almost
uniformly; realism is not argued — hand-seeded KV entries, a test-only wall step, a relay-injected 503, a self-addressed
signal — so the reader has to work out which production situation maps to each (I did above). Sibling surfaces are
mostly not enumerated (02 misses `retract` and restart; 05 misses the edit path that takes down a healthy unit; 09
misses the other raw fields; 11 misses Integer-vs-Float and the comparator's total-order problem). A few acceptance
criteria reach past the defect (08's atomic replace and reject-non-empty, which would break the project's own corpus
re-record; 04's demand change for a non-serialised field; 07 omits that a new timer must go through the sim seam).
