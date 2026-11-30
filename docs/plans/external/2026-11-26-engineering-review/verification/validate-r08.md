# Round 8 validation (9 tickets) against Mycelium HEAD 542df4ae and v2.40.0

Method: read-only. Nothing was built or run. Each claim was traced from the public call the
reproduction makes to the code. Files that carry the defects were compared with `git diff v2.40.0 HEAD`:
`mycelium-core/src/store.rs`, `kv_handle.rs`, `swim_membership.rs` and `mycelium-ts/src/sse.ts` are
byte-identical between the two; `agent.ts`, `state_machine.rs`, `overlay.rs`, `agentfacts/http.rs` changed
but not in the lines concerned. `gh issue list --search` for each topic returned nothing; no plan row,
what-is-proven entry or deprecation note acknowledges any of the nine.

Not verified by execution: the serde_json map-key refusal (ticket 04) rests on serde_json's known rule
("key must be a string" for newtype/struct variants) plus the reviewer's log; all timing claims (150 ms idle,
300 ms relay) rest on the reviewer's logs, though the code path that produces them is unambiguous.

---

## 01 Live log skips a replicated append — CONFIRMED

1. Verdict: CONFIRMED, cause accurate.
2. Evidence: `mycelium-core/src/kv_handle.rs:555-573`. `subscribe_log` scans `scan_log(stream, last_seen, MAX)`
   (:565) and sets `last_seen = entry.hlc + 1` (:566). `scan_log` (:521-537) orders by `(hlc, key)`, and `append`
   (:507-516) salts the key with the node id precisely because two nodes stamp the same `pack(ms,0)` — the
   comment there says so. A sibling at the same HLC that replicates after the first is delivered is below the next
   lower bound and is never sent.
3. Holds at HEAD and v2.40.0 (file unchanged).
4. Critique: priority fair (I say Medium-High). The setup (append on two unstarted nodes, then start) is contrived
   but the condition is the one the code's own comment calls reachable. The ticket understates the family: a
   remote append with a *lower* HLC than the cursor (a lagging writer, a slow link) is skipped the same way and
   is far more likely than an equal stamp. The acceptance criterion "in arrival order, exactly once" cannot be
   met by moving to an `(hlc, key)` cursor alone — a late row that sorts before the last one emitted is still
   lost; the reviewer flags this ("specify behaviour") but does not resolve it. It needs a delivered-set or an
   explicit "live order is arrival order" contract. No invariant conflict.
5. Known: the same defect was fixed for group consumers only — post-360 row E
   (`docs/wiki/dev/architecture/runtime-invariants.md:523`, "an HLC-only offset skipped a same-HLC sibling for
   ever"; `docs/wiki/dev/.log/2026-10-12-e-gateway.md:23`). The ordinary subscription was left. Not tracked.
6. Sibling: the gateway's ordinary SSE route has the identical advance — `src/agent/http/overlay.rs:683-709`
   (`.filter(|r| r.hlc >= last_seen)`, `last_seen = entry.hlc.saturating_add(1)` at :701), under a comment that
   claims row E's `(hlc, key)` order. Both SDKs' `subscribe_log`/`subscribeLog` go through it. The group cursor
   (`log_cursor::rows_after`) fixes equal stamps but not a late lower-sorting row.

## 02 Prefix discovery hides live keys — CONFIRMED

1. Verdict: CONFIRMED, cause accurate in every detail.
2. Evidence: `mycelium-core/src/store.rs:927-946`. `seg` is the prefix up to its first `/`, or the whole prefix
   when it has none (:928); if a bucket named `seg` exists the scan reads only that bucket (:931-939). Buckets
   hold only keys with a `/` (`prefix_seg`, :244-246; `prefix_index_insert` returns for a slash-less key, :250),
   keyed by the exact first segment. So `scan_prefix("ward")` with a `ward/…` bucket present omits `ward`,
   `warden`, `wardrobe/kit`. `prefix_index_remove` (:271-276) removes the key, never the bucket, so an emptied
   bucket still wins and the scan returns nothing. Entry: `KvHandle::scan_prefix` (`kv_handle.rs:385`) →
   `ops::kv_scan_prefix` (`ops.rs:284`) → `scan_kv_prefix` (`store.rs:920`).
3. Holds at HEAD and v2.40.0 (file unchanged).
4. Critique: Medium is fair. The doc comment ("all live key-value pairs whose key starts with `prefix`",
   `kv_handle.rs:383`; `store.rs:908`) is contradicted; nothing documents a trailing-slash requirement. Scope is
   narrower than the title suggests: only a prefix with no `/` that equals an existing first segment. Every
   internal caller I sampled passes a slash-terminated constant, so the library's own logic is unaffected; it
   bites application and SDK callers. Acceptance criteria are proportionate and keep the fast path.
5. Known: no.
6. Sibling: `GET /gateway/kv/keys?prefix=` (`src/agent/http/kv.rs:139`) and the gateway scan route behind
   Python's `scan_prefix` call the same function (the reviewer covered these through Python). TS SDK `keys`
   likewise.

## 03 Cancelled TypeScript worker receives a schedule run — CONFIRMED (two defects)

1. Verdict: CONFIRMED, cause accurate.
2. Evidence: `mycelium-ts/src/sse.ts:51` registers the abort listener with no `signal.aborted` check, so a
   signal aborted before the generator body runs is never seen and the fetch at :53 goes ahead. The drain loop
   (:83-85, `yield pending.shift()!`) has no cancellation check, so events parsed from one chunk are all yielded
   after an abort. `scheduleRuns` passes its signal straight through (`mycelium-ts/src/agent.ts:918-931`).
3. Holds at HEAD (SDK 0.2.10) and v2.40.0 (0.2.9); `sse.ts` unchanged.
4. Critique: Medium is slightly high; Low-Medium. The first case needs a caller who aborts and then still
   reads the iterator; the second (abort inside the loop body, then the next buffered event) is the realistic
   one. Harm is bounded by the schedule contract: an unanswered run is traced `unacknowledged` and its slot is
   re-decided (`agent.ts:894-897`). But the doc at `sse.ts:11` and `agent.ts:896` says the signal ends the
   stream, so it is a real contract miss, and with a pre-aborted signal the node is made a schedule candidate
   for a worker that has retired. Acceptance criteria are right-sized.
5. Known: no.
6. Sibling: every `sseStream` consumer (log subscribe, signal subscribe, mailbox and group streams) shares both
   flaws. Python SDK's stream cancellation was not checked.

## 04 Published state timeouts disagree with local configuration — CONFIRMED

1. Verdict: CONFIRMED, cause accurate (subject to the serde_json rule not being re-run here).
2. Evidence: `src/agent/state_machine.rs:120` `state_timeouts: HashMap<ExecutionState, Duration>` with a derived
   `Serialize` on an enum that has struct and newtype variants (:36-54). `write_policy_kv` (:813-817) returns
   silently on `Err`. Both callers accept the policy first: the constructor (:245) and `set_policy` (:254-257).
3. Holds at HEAD and v2.40.0 (the diff to this file adds an unrelated function).
4. Critique: the ticket understates one thing and overstates another. Understated: the *whole* policy fails to
   publish, not only the timeouts — `max_turns`, `tool_budget`, `allowed_tools`, `denied_tools` stay at the old
   value too, so a supervisor can read a looser tool policy than the one in force. Overstated: of the four
   failing variants only `Custom(..)` is a plausible timeout key; the lookup is an exact match (:364), so
   `Invoking{tool}` fires for one tool name only and `Failed{reason}` is terminal. The record is observational
   (`docs/guide/16-guardrails.md:72`, "a supervisor may *observe*"), nothing enforces from it. Low-Medium.
   "Surface a publication error" changes `set_policy`'s signature (returns `()` today) — an API change, not a
   patch.
5. Known: no. `src/lib.rs:131` lists the key as "readable by monitors/supervisors".
6. Sibling: `agent/{node}/policy` is the only writer of this type; the state key uses `to_kv_str` and is fine.

## 05 TypeScript shard lookup exceeds the request deadline — CONFIRMED

1. Verdict: CONFIRMED, cause accurate.
2. Evidence: `mycelium-ts/src/agent.ts:1262-1266` — `fetch(url, { headers: this.auth })`, no signal. `_get`
   (:316-318), `_post` (:343-348) and `_delete` (:355-358) all pass `AbortSignal.timeout(this.timeout)`; the
   constructor documents `timeout` as the default request timeout (:294).
3. Holds at HEAD and v2.40.0 (`git show v2.40.0:mycelium-ts/src/agent.ts` :1170-1174, same code).
4. Critique: real, one-line fix; Low-Medium rather than Medium (a hang needs a stalled gateway; the node
   answers this route locally). Reproduction is fair — a delaying relay, no fabricated answers.
5. Known: no.
6. Sibling (missed by the reviewer): the companion clients issue fetches with no signal at all —
   `mycelium-ts/src/blackboard.ts:64,75,91,103,114,125`, `tuple.ts:112,165,216,234,247`,
   `wiki.ts:74,85,96,111`. Python's `shard_for` goes through the shared client
   (`mycelium-py/src/mycelium/agent.py:1727-1733`) and is not affected by this shape.

## 06 A repeated deletion reports a new change — CONFIRMED

1. Verdict: CONFIRMED, cause accurate.
2. Evidence: `mycelium-core/src/store.rs:591-595` — `lww_wins` returns `true` for any equal-stamp incoming
   tombstone, including against an identical tombstone. `apply_and_notify_inner` then takes the winning branch
   (:703-707), `changed` is true (:726), the key and prefix watchers fire (:839-863) and `Applied` is returned
   (:905). The `AlreadyCurrent` test at :711 is reachable only from the losing branch. Contradicts
   `receipt.rs:154-157` ("the store already held exactly this operation's value at its stamp").
3. Holds at HEAD and v2.40.0 (file unchanged).
4. Critique: Medium-for-observers is about right; I say Low-Medium. No stored state, digest or live count is
   wrong, and `is_current()` treats both receipts alike (`receipt.rs:169-171`). The reviewer says they did not
   establish network incidence; reading the code does: the anti-entropy responder sends every entry of a
   divergent bucket, tombstones included (`connection.rs:771-782`), and those bypass the seen-set, so each
   round re-applies held tombstones as `Applied` and wakes every matching prefix watcher (each log subscriber
   then rescans its stream). The fix is confined to the comparison and does not teach Layer I any higher-layer
   law. An ack's meaning changes, so by the project's rule the `floor_*` pins must be checked and changed in the
   open.
5. Known: no.
6. Sibling: `apply_to_store` (`store.rs:604`, test-only) shares `lww_wins`. `counts_as_foreign_write`
   (`connection.rs:89-107`) keys on `Applied`, so a relayed duplicate tombstone of a self-owned `sys/` key from
   another sender is counted as a second violation.

## 07 One-update SWIM samples omit an older member — CONFIRMED (narrow)

1. Verdict: CONFIRMED, cause accurate.
2. Evidence: `mycelium-core/src/swim_membership.rs:203` `recent = n.div_ceil(2)` → 1 when `n == 1`; :212
   `want = n - recent` → 0. The doc at :185-191 assigns re-propagation of the stable roster to the random half.
   `SwimState::gossip` passes the configured value (`swim.rs:154`). `validate()` checks only the three timing
   fields (`config.rs:2706-2716`), so 0 and 1 are accepted.
3. Holds at HEAD and v2.40.0 (file unchanged).
4. Critique: over-prioritised; Low. Only `swim_gossip_updates = 1` (default 12, `config.rs:2289`); any n ≥ 2
   has a random share. The harness is two bare tables with synthetic time; in a fleet the omitted member
   announces itself in its own datagrams and TCP peer-exchange also carries it — the reviewer says so. The
   third acceptance option (reject or document the setting) is the proportionate one.
5. Known: no; the field doc (`config.rs:1301-1304`) states no minimum.
6. Sibling: `n = 0` is also accepted with the detector on and gossips only self.

## 08 AgentFacts board can outlive its oldest field in a cache — CONFIRMED (minor; partly stated contract)

1. Verdict: CONFIRMED as described; the staleness model is partly documented.
2. Evidence: `mycelium-agentfacts/src/http.rs:44-54` — `serve_domain` filters per field through
   `domain_facts(.., ttl_secs*1000)` (`crdt.rs:141-153`, drop when `now - issued_at_ms > ttl_ms`) and then
   writes `max-age={ttl_secs}` unconditionally (:49).
3. Holds at HEAD and v2.40.0 (only test code changed in `http.rs`).
4. Critique: over-prioritised; Low. Staleness is bounded at under 2×TTL and every field is signed with its own
   `issued_at_ms`, so a verifying puller can age fields itself — though the board body carries no `ttl`, so
   the header is the only place a client learns it. `docs/features/agentfacts.md` says "a document is a
   snapshot, re-pulled after `ttl_secs`" (about the single-node document) and makes no freshness guarantee
   ("No guarantee or rule id of its own"). The test uses the project's own test clock seam correctly (the step
   is an absolute offset, so "+61 s" is 21 s after the first read, as the ticket says). No external cache was
   run, as the reviewer states.
5. Known: no.
6. Sibling: none; the single-node document is issued at request time and its header is consistent.

## 09 Closing an idle log leaves its upstream watcher active — CONFIRMED

1. Verdict: CONFIRMED, cause accurate; contradicts the method's own doc.
2. Evidence: `mycelium-core/src/kv_handle.rs:563-570` — after draining, the task awaits only
   `watcher.changed()` (:569); a dropped receiver is noticed only by a failed `tx.send` (:567). The doc at
   :553-554 says the task "shuts down automatically when the returned receiver is dropped".
3. Holds at HEAD and v2.40.0 (file unchanged).
4. Critique: Low is right for the in-process API. The test reads `kv.core().kv_state.prefix_watchers`, an
   internal, read-only — acceptable instrumentation.
5. Known: the group subscription had the same fault and was fixed in row E ("now exits when idle with its
   receiver gone (it looped for ever)", `docs/wiki/dev/.log/2026-10-12-e-gateway.md`; `kv_handle.rs:642-644`).
   The ordinary one was not.
6. Sibling (missed, and worse than the ticket): the gateway SSE route has the same loop
   (`src/agent/http/overlay.rs:686-709`). A remote client that subscribes to a stream nobody appends to and
   disconnects leaves a task and a `prefix_watchers` entry for good; that map is walked on every KV apply
   (`store.rs:854-863`), so it is a slow per-write cost a gateway client can grow. Low-Medium there.
