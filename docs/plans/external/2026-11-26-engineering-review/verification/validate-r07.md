# Round 7 validation — against the repository at HEAD 542df4ae and tag v2.40.0

Method: read-only. Every ticket was traced from the public call the reviewer's test makes to the code that
produces the behaviour. Nothing was built or run; the reviewer's logs (`evidence/*.log`) were read as data and are
consistent with what the code does. `git diff v2.40.0 HEAD` shows **no change** to `src/agent/mailbox.rs`,
`src/wire_check.rs`, `src/capability.rs`, `src/knowledge/`, `mycelium-reason/src/knowledge.rs`; `src/closure.rs`
changed (N3, `--format json`) but not the two code paths at issue; `mycelium-core/src/hlc.rs` changed only in
`observe`/drift reporting and tests, not `tick`/`pack`. So every finding below holds at both revisions.
`gh issue list --search` for each topic (mailbox collision, tombstone WAL, explain attempt_id, preserve_order,
condensation expiry, presence unhostable) returned nothing: none is tracked as an issue.

---

## 01 · Mailbox messages collide across senders — CONFIRMED (defect)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** `ServiceHandle::deliver_event` (`src/agent/service_handle.rs:298`) → `deliver_event_ctx`
   (`src/agent/mailbox.rs:302-323`). Key is `mailbox/{target}/{kind}/{ts:016x}` with `ts = ctx.hlc.tick()`
   (`mailbox.rs:309-312`) — the *sender's* HLC, packed `(phys_ms << 16) | logical`
   (`mycelium-core/src/hlc.rs:130`, `tick` at `:243`); nothing of the sender is in the key (the sender is only in
   the value, `encode_value` `:163`). Two idle senders ticking in one wall millisecond both produce
   `pack(now_ms, 0)`, write the same key, and LWW keeps one. `deliver_event` returns `true` for both. The comment
   at `mailbox.rs:223` ("keys are unique HLC timestamps") states the false assumption.
   **Strongest corroboration:** the project already found and fixed this exact bug in the sibling log route —
   `src/agent/http/overlay.rs:579-582`: "Salt with the node id so two nodes appending in the same wall-ms don't
   collide on one key and silently drop an entry via LWW (audit 2026-07-15)". The mailbox was not given the same
   salt. `grants.rs:647` and `a2a.rs:545` also salt an HLC id (node id / random).
3. **HEAD:** yes, file unchanged since v2.40.0.
4. **Critique:** High is fair (silent loss after a `true` return, before any consumer exists). The reproduction
   is slightly favourable to collision — both nodes are in one process sharing one wall clock and the calls are
   back to back — but the precondition in production is only "two senders, same target and kind, same wall ms,
   both at logical 0", which a fan-in triggered by one fleet event produces naturally. The reviewer says the
   count is not a production rate; correct. Acceptance criteria are sound and do not cut across an invariant
   (the fix is in the key Layer II builds, not a Layer I guard). Their compatibility caution is real:
   `drain_prefix` parses the whole key suffix as hex (`mailbox.rs:232-233`, `unwrap_or(0)`), so a salted suffix
   needs the parse changed or `hlc_ts` reads 0.
5. **Known?** Not for the mailbox. `docs/features/mailbox.md` "Not built" lists unauthenticated sender,
   exactly-once, expiry — not cross-sender collision; what-is-proven has no mailbox row.
6. **Sibling:** the gateway door `POST /gateway/mailbox/deliver` (`src/agent/http/mesh.rs:689`) and
   `deliver_event_in` (`src/agent/door.rs:342`) call the same function. `src/agent/state_machine.rs:602` mints a
   grant request id as a bare `{hlc.tick():016x}` — worth checking whether that id is unique per node only
   (not verified here).

## 02 · Run reports mix separate attempts — PARTIALLY (code/doc mismatch real; scenario narrow)

1. **Verdict:** PARTIALLY CONFIRMED. The join is exactly as described and contradicts the module's own wording;
   the reproduction needs two conditions production records do not normally meet together.
2. **Evidence:** `Corpus::chain` (`src/closure.rs:258`) → `chain_rows` (`:232-248`): collects `operation_id`s
   of records carrying the correlation (`:236`), then marks *every* record with one of those operation ids and no
   correlation as `reconstructed` (`:240-242`). `attempt_id` is parsed into `Record` (`:80`, `:767`) and never
   consulted. The module doc says *reconstructed* means "joined it by `operation_id` to a record **of the same
   attempt**" (`:17-19`); `docs/guide/20-authorising-actions.md:892` repeats it. So the stated cause is accurate.
3. **HEAD:** yes; N3 (#767) refactored this into `chain_rows` and added `chain_json` (`:289`), which shares the
   flaw — the JSON view now also prints `attempt_id` per row (`:481`) beside a wrong-attempt row.
4. **Critique:** "High for evidence review" is over. (a) `AeEvidence::as_execution`
   (`src/agent/action_evaluator.rs:1329-1331`) is `..self.clone()`, so a production execution record carries its
   decision's correlation and is *captured*, never reconstructed; the reviewer had to build the execution from a
   second, correlation-less decision. Reconstruction applies to pre-X4 records or a writer that omits the field.
   (b) It also needs one `operation_id` under two different correlations. (c) The extra rows are labelled
   `reconstructed`, the tool's weaker word, and on-disk records are right. The reviewer states (a) honestly
   ("does not establish how often…"). Still a real defect in an evidence reader: it shows another attempt's
   failure in a run's chain when the data to exclude it is on the record. Medium. The acceptance criteria are
   proportionate; the second bullet (rows with no attempt id, several attempts) is a genuine design question.
5. **Known?** No. The code already counts `other_correlation` rows (`:243`), so the author considered one
   operation under two correlations but only for *labelled* rows.
6. **Sibling:** `chain_json` (same function). `closure`/`visit` follow `parent` hashes, not operation ids, so
   they are unaffected.

## 03 · Consumed mailbox events return after process exit — CONFIRMED (defect; breaks a hot invariant)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** insertion is WAL-appended — `deliver_event_ctx`, `mailbox.rs:315-318` (`wal.append_try`). The
   deletion is not — `tombstone` (`mailbox.rs:183-195`) does `apply_and_notify` + gossip and never touches
   `ctx.wal`. Compare the ordinary delete, `kv_delete` (`mycelium-core/src/ops.rs:557-565`), which appends. After
   an exit with no snapshot, WAL replay restores the insertion and nothing on disk says it was deleted; the
   reopened watcher's first drain (`mailbox_task`, `:280`) redelivers. A graceful shutdown snapshots the live
   tombstone, which is why the control passes. This contradicts CLAUDE.md's "Apply to the store, then hand the
   record to the WAL", the module doc "tombstones each entry so it is not redelivered after restart"
   (`mailbox.rs:8`, `:19-21`) and `docs/features/mailbox.md` ("so it is not delivered again after a restart").
3. **HEAD:** yes, unchanged.
4. **Critique:** Medium is fair. Mitigations the ticket does not state: the mailbox is documented at-least-once;
   the window closes at the next snapshot (`snapshot_interval_secs`/WAL threshold); in a multi-node fleet a peer
   holds the gossiped tombstone and anti-entropy returns it — but the watcher drains on open, so redelivery can
   win that race. The single-node, `SyncMode::Flush`, exit-without-shutdown setup is realistic (a crash). The
   later `OnDisk` barrier write is a fair control: it shows the WAL was flushed past the point of consumption.
   Acceptance criteria are consistent with the ack-rung contract (they ask to *document* when consumption is
   durable, not to promise exactly-once). Note the insert uses `append_try`, which can drop under WAL
   backpressure; a fix should say which rung the tombstone reaches.
5. **Known?** No. Deprecations §(row E, `docs/guide/deprecations.md:1130-1135`) covers when the gateway deletes,
   not whether the delete is durable.
6. **Sibling:** `MailboxAck::ack` (`mailbox.rs:130`, the gateway stream) uses the same `tombstone`; the
   malformed-entry eviction (`:229`) too. The same shape — `apply_and_notify` + gossip with no WAL hand-off —
   is in the log routes (`src/agent/http/overlay.rs:588` append, `:652` compact: a log entry is never in the WAL
   at all, so an appended entry is lost and a compacted one can return via a snapshot), `state_machine.rs:748,
   803, 827`, and `mcp.rs:219, 474` (tombstones). A grep of non-test `apply_and_notify(` sites in `src/` with no
   WAL call within five lines lists about forty; many are soft state by design, but each durable one needs a look.

## 04 · A retired mailbox watcher takes new work — CONFIRMED (defect, lower impact than stated)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** `mailbox_task` runs the first `drain_prefix` to completion *before* entering the `select!`
   that watches `cancel_rx` (`mailbox.rs:280`, `:283-284`); inside the loop each drain is also awaited to
   completion (`:289`). `drain_prefix` (`:215-261`) blocks on `tx.send(event).await` (`:237`) and then re-scans
   the prefix in its outer `loop` (`:216`), so it picks up entries written after the handle was dropped; it
   returns only when the prefix is empty or the receiver is dropped. Docs promise otherwise:
   `service_handle.rs:316-317` ("The `MailboxHandle` cancels the watcher on drop"), `mailbox.rs:157-158`,
   `docs/features/mailbox.md` ("dropping the handle stops the watcher").
3. **HEAD:** yes, unchanged.
4. **Critique:** Medium is slightly over; Low–Medium. The loss only occurs when the owner drops the *handle* and
   keeps the *receiver* open and reading. Dropping both (the usual hand-off) makes `tx.send` fail and the
   watcher exit at once, leaving the backlog for the replacement (minus what was already in the channel, which
   is the documented at-most-once of the in-process receiver). Nothing is lost outright in the reproduction —
   the old receiver gets the events — it is misrouting to a retired owner. But "drop the handle, drain what is
   buffered, then hand over" is precisely the pattern the docs imply is safe, so the defect is real. Acceptance
   criteria are sound (select on cancel around the send and before each re-scan; keep send-before-tombstone).
5. **Known?** No.
6. **Sibling:** the same blocked drain does not observe `shutdown_rx` either (`:285-287` is only reached between
   drains), so a watcher blocked on a full channel outlives node shutdown until its receiver is dropped. The
   acked sink (`open_mailbox_acked`, `:355`) shares the loop; there the handle and receiver are dropped together
   by the stream, so it is benign.

## 05 · Deployment check overcounts potential providers — CONFIRMED (checker follows plan D17; D17 is optimistic)

1. **Verdict:** CONFIRMED. Cause as stated; line reference accurate.
2. **Evidence:** `check`, presence section, `src/wire_check.rs:723-755`: `hosting` is every unit whose `[hosts]`
   could take a matching artifact (`:735-739`, via `hosts_for` `:447-453`), with no test of whether that unit
   declares the band. The runtime registers supervision only from the stem's own file
   (`mycelium-wasm-host/src/stem.rs:479-485`). The feature page is explicit: "the band is not published to the
   fleet, so a host that does not declare it does not fill it" and "Not built: … a fleet-wide band — each host
   fills only the bands it declares" (`docs/features/presence-bands.md`, "What it is" and "What it guarantees";
   the second sentence is also in v2.40.0's page).
3. **HEAD:** yes, unchanged.
4. **Critique:** Medium is fair for a design-time gate, arguably Low–Medium: it is a false *pass* of an advisory
   checker, not a runtime fault. The checker does what plan decision D17 says — "hostable by at least
   `min_providers` distinct units' `[hosts]`" (`docs/plans/design-time-tooling.md:502-505`, table row `:234`) —
   so this is a design decision that the later "not fleet-wide" statement overtook, not a coding slip. The
   reviewer's oracle (`deployed + subscribing >= min`) deliberately has no `[[requirement]]`; with a requirement
   present, demand provisioning can install on a non-declaring host, so a fix must not simply exclude them in
   every configuration — the acceptance criteria allow for that ("no applicable supervision or demand").
5. **Known?** Not as a gap. D17 documents the rule as built; what-is-proven's wire-check rows do not mention it.
6. **Sibling:** `hosts_for` also ignores `trusted_publishers`/eligibility and shared budget (one host counted
   for several bands or artifacts), so the same count is optimistic in other ways — not checked further.

## 06 · A valid provisionable provider fails the deployment check — CONFIRMED (one false error, one false warning)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** `Resolver::resolve`, `src/wire_check.rs:457`. The type-cross check (`:471-493`) compares the
   constraint's type against `same_name` *offers* only (`:460-464`) and pushes `Severity::Error` with the text
   "every offer carries it as … — the comparison can never match", before artifacts are considered
   (`:495-542`). The artifact then satisfies the filter and is returned as the provider, but the Error stands
   and the exit code is 1. Separately the ranking diagnostic (`:567-582`) looks only at `self.offers`, so an
   artifact that carries the ranking attribute still draws "unranked ranking … which no matching offer carries"
   — visible in the reviewer's baseline too (`evidence/checkout-wiring.log`).
3. **HEAD:** yes, unchanged.
4. **Critique:** Medium is fair, Low–Medium for the same reason as 05 (advisory tool) — but this one is a false
   *failure*, which blocks a CI gate on a satisfiable rollout. One reservation on the first acceptance bullet: a
   deployed provider under the same `ns/name` whose attribute has a different type is a real wiring smell
   (during the rollout the consumer cannot bind the legacy provider, and a requirement with a legacy and a new
   provider is the "rollout-window" case the checker elsewhere flags). Downgrading to a warning when another
   provider satisfies the requirement is reasonable; silence is not obviously right.
5. **Known?** No.
6. **Sibling:** `resolve` is also called for `group requires` (`:711`), same behaviour. The "single provider"
   warning (`:583-590`) already excludes artifacts deliberately, so that asymmetry was a choice there.

## 07 · Resolver and deployment check disagree on inequality — CONFIRMED (defect against the type's own doc)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** `CapConstraint::matches`, `src/capability.rs:337-353`: `Ne(expected) => value != expected`
   (`:341`) — derived `PartialEq` on `CapValue`, so two different variants are unequal and `ne` matches. The
   type's doc says "Type-cross constraints (e.g. comparing `Integer` against `Text`) always fail to match"
   (`:36-39`). `wire_check` uses the same predicate to list the provider (`:458-459`) and then reports
   `type-cross constraint` as an Error for every operator (`:471-493`), so its own report lists a provider and
   says the comparison "can never match".
3. **HEAD:** yes, unchanged.
4. **Critique:** Medium is fair, perhaps Low–Medium: a cross-type `ne` is unusual in a real declaration. The
   acceptance criteria take the documented rule (no match) as the contract, which is the fail-closed reading and
   consistent with the other four ordered operators (`partial_cmp_cap` returns `None`, `:323-332`). It is a
   behaviour change for the live resolver, so it needs a deprecations note. The 150-case matrix is a good,
   realistic test through the public API.
5. **Known?** No.
6. **Sibling:** `Float(NaN)`: `NaN != NaN` is true, so `ne = nan` matches a NaN attribute and `eq` never does;
   `partial_cmp_cap`'s doc treats NaN as incomparable (`:321-322`), so `Ne` is inconsistent there too. Any other
   caller of `CapFilter::matches` (group filters, presence filters, the stem's eligibility) inherits it.

## 08 · Evidence references point to the wrong source position — CONFIRMED (defect)

1. **Verdict:** CONFIRMED. Cause as stated.
2. **Evidence:** `Record::index` is documented "Its position in that file, from 0" (`src/closure.rs:69-70`).
   `add_trace` (`:137-152`) and `add_journal` (`:155-167`) pass `n` to `record_of` and advance `n` only when
   `push` accepted the record (`:146`, `:161`); a duplicate increments `duplicates` instead. So after a skipped
   duplicate every later record's index is low by the number skipped. `index` is printed by `record_json`
   (`:473`), i.e. in `mycelium explain --format json`.
3. **HEAD:** yes; and N3 (unreleased, #767) is what exposes `index` in a machine-readable document, so this is
   more visible at HEAD than at v2.40.0.
4. **Critique:** "Medium for evidence consumers" is fair to slightly over — Low–Medium: hashes and bytes are
   right, ordering is unaffected (`order_key` `:580-586` only needs monotonicity within a file), and the
   overlapping-snapshot input is the case the dedup was built for. Acceptance criteria are precise.
5. **Known?** No. The in-tree test `a_copied_journal_is_counted_as_duplicates…` (`:1060`) checks counts only.
6. **Sibling the reviewer missed:** `n` is also not advanced for an **unparsed** line/frame or a blank trace
   line (`:140-148`, `:158-163`), so a single file with one unparsable line mis-indexes everything after it —
   no overlap needed. `find_in_trace` (`:628`) counts the same way (`records` excludes unparsed, `:675-693`).

## 09 · Trace imports depend on JSON member order — CONFIRMED-BUT-DOCUMENTED (known limitation; reviewer says so)

1. **Verdict:** CONFIRMED-BUT-BY-DESIGN/DOCUMENTED. The reviewer labels it an integration limitation, correctly.
2. **Evidence:** `mycelium_reason::observation` → `body` (`mycelium-reason/src/knowledge.rs:70-77`):
   `serde_json::to_vec(&json!({hlc, kind, detail}))`. The module doc (`:29-36`): "`serde_json::Value::Object` is
   a `BTreeMap` in this workspace — no crate enables `preserve_order` — so `to_vec` is key-sorted. Cargo unions
   features across the graph, so a dependency enabling it later would silently break this; the test that pins it
   exists for that reason." The pin is `the_record_id_does_not_depend_on_key_insertion_order` (`:184-198`).
3. **HEAD:** yes, unchanged.
4. **Critique:** The README table says "Integration limitation"; the ticket header says "Medium for embedding
   applications" — inconsistent. Low is right, but the doc understates one thing: the pin test runs only in this
   workspace's build, so it cannot catch a *downstream* crate enabling the feature — which is the only way it
   happens. And the reviewer's own data shows the sharper consequence: the *same bytes* get a different record
   id in the two builds (`…d572e474…` vs `…a3956924…`), because the outer `json!` object is also reordered — so
   two nodes built differently disagree on a record's id, not merely one node on a reimport. The acceptance
   criteria (canonical serialisation, keep default-build ids) are reasonable and cheap: the repo already has an
   RFC 8785 canonicaliser (wave 1a I3). Nothing conflicts with an invariant.
5. **Known?** Yes — in the source doc quoted above. Not on what-is-proven, not in a plan.
6. **Sibling:** any id or digest taken over `serde_json::to_vec(&Value)` has the same dependency. Not swept
   here; the knowledge record's own canonical bytes and the pre-I3 arguments digest are the places to look.

## 10 · A signed summary expires before its current source — CONFIRMED (doc overstates; behaviour is fail-safe)

1. **Verdict:** CONFIRMED as a documentation/contract gap; the reviewer frames it as a question, correctly.
2. **Evidence:** `usable_time` (`src/knowledge/selection.rs:661-665`) accepts any `at_ms` inside the window and
   not past `now + drift`; it does not compare against the sources' `at_ms`. At read, `standing_of` (`:578-582`)
   first applies `standing(...)` to the condensation's **own** `at_ms` and returns `Expired` before the ancestry
   walk (`:583-598`) is reached. So a condensation dated before its source expires first. The module doc claims
   "a condensation's class is then its sources' class at **every later read**" (`:42-44`), repeated at
   `docs/features/context-selection.md:65` and on `CondenseRefusal::SubjectMismatch` (`:440-441`). The
   `UnusableTime` doc (`:448-450`) shows the intent — "one dated past the window would be expired while they are
   not" — enforced only at write time.
3. **HEAD:** yes, unchanged.
4. **Critique:** Low / contract question is fair. The direction is safe (a summary never outlives its source,
   which is what Confirmation E's tests pin, `:1240`, `:1253`), the divergence equals the clock skew, and a
   derivation dated before its basis is itself an oddity a writer could refuse. The test uses a selector clock
   passed as a parameter — that is the public API (`Selector::new(scope, now, …)`), not a test-only seam. The
   acceptance criteria offer both resolutions and do not prejudge. Cheapest honest fix: narrow the sentence to
   "never fresher than its sources", or refuse `at_ms` earlier than the newest source.
5. **Known?** No.
6. **Sibling:** any `DerivedFrom` record (not only a condensation) dated before its basis behaves the same —
   `standing_of` is the one rule for all derivations.

---

## Not verified
- Nothing was executed. The collision counts (01), the 12/90 and 20/150 tallies (05, 07) and the record ids (09)
  are the reviewer's logs; the code paths make each outcome inevitable or (01) timing-dependent as described.
- 03: I did not read the WAL replay path end to end; the conclusion rests on `tombstone` having no WAL call and
  on the reviewer's graceful/abrupt pair of results agreeing with that.
- 01 sibling `state_machine.rs:602` and 09's sibling digests were not followed.
- Whether a `[[requirement]]` elsewhere makes a non-declaring host fill a band in practice (05) was not traced
  through `provisioner.rs`.
