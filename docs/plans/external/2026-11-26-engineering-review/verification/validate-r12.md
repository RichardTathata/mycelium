# Round 12 validation — read against `the repository` HEAD `542df4ae` and tag `v2.40.0`

Method: read-only. Every ticket was settled by reading the reviewer's test, then tracing the public call into
the source. Nothing was built or run; the reviewer's logs (`evidence/*.log`) were read and agree with what the
code predicts. `git diff v2.40.0 HEAD` shows no change to any of the lines cited below except line numbers in
`mycelium-wasm-host/src/runtime.rs` (the MCP bridge moved from an RPC to an in-process channel; the defects
survive the move). `policy.rs`, `resources.rs`, `src/agent/demand.rs` are byte-identical between the two
revisions; the `provisioner.rs` diff is tests only; the `state_machine.rs` diff only adds
`write_owned_kv_reporting`. `gh issue list --search` for each topic returned nothing (gh itself works: #837,
#833, #809 list).

---

## 01 · One request executes on two component builds — CONFIRMED (theirs High · mine High)

1. **Verdict:** CONFIRMED, a defect, and the reviewer's cause is exact.
2. **Evidence:** `mycelium-wasm-host/src/provisioner.rs:1009` — `started_caps` is a local `HashSet` created
   per call of `provision_round`. The persistent reservation is `self.hosted`, keyed by `ArtifactId`
   (`is_hosted`, `:712`; checked at `:1012` and `:750/:760`). On round 2, artifact A is `Installing` and is
   skipped at `:1012`; artifact B is not hosted, `started_caps` is empty, and `demand.providers` is still
   empty because the advertisement is made only after the install resolves (`:824`), so `unmet` is true
   (`:1065`) and B starts (`:1087`). Both installs call `rpc_rx(cap_invoke_kind(ns, name))`
   (`runtime.rs:647-648`), and `mycelium-core/src/signal.rs:392-425` (`deliver_to_handlers`) fans one signal
   out to every registered sender for the kind. `demand().providers` is a set of `NodeId`
   (`src/agent/demand.rs:43`), so discovery shows one provider. Nothing later removes the duplicate: the shed
   pass counts nodes, not installs, and applies only to `[[presence]]` bands with a ceiling.
3. **HEAD:** holds at both revisions; no later commit touches the loop.
4. **Critique:** priority is fair. The project's own comment at `provisioner.rs:1004-1008` names the hazard
   ("every invocation executes on both components (double side effects) (audit 2026-07-15 pass 5)") and
   `docs/analysis/ratings.md:67-70` records it as found and "Fixed: dedup by capability" — the fix covered one
   round only. The reproduction is realistic: catalogue lines are keyed
   `…/{ns}/{name}/{artifact-hex}` (`catalog.rs:362-368`), so two versions of one capability coexist during
   any upgrade; the stem ticks every 500 ms (`stem.rs:94`) and an install includes a Cranelift compile. The
   test calling `provision_round` twice back-to-back is just that interleaving made deterministic. The
   reviewer was honest that only two `Completed` records were measured, not an external side effect.
   Acceptance criteria are compatible with the project (a name reservation is node-local state, no fleet
   protocol).
5. **Already known:** the class yes (above), this cross-round case no. No issue, no plan row, no
   what-is-proven entry.
6. **Sibling surface:** (a) the presence pass is protected across rounds (`:1141`, "one install per floor"),
   but a presence-started install pending for `ns/name` does not stop the *demand* pass starting a sibling
   next round — same hole, mixed path; (b) two `tool/{name}` builds also both call
   `register_mcp_tool_unstoppable` (`runtime.rs:686`) under one tool name — not traced what the second
   registration does; (c) the shadow lane dedups per artifact only (`:1038`).

## 02 · Provisioning installs an incompatible edition — CONFIRMED (theirs Medium · mine Medium-Low)

1. **Verdict:** CONFIRMED. Behaviour and cause as stated.
2. **Evidence:** `provisioner.rs:1031-1033` builds `CapFilter::new(ns, name)` (no attributes) from the
   *entry* and asks `demand()`. `src/agent/demand.rs:24-41` counts demanders by `(namespace, name)` only, on
   purpose ("We don't deep-compare filter contents"). So the first catalogue line for the name sees unmet
   demand and starts; the second is deferred by `started_caps` (`:1025`). Once the basic build advertises, the
   name-only filter has a provider and every later round records `provider_present` (`:1066-1071`). The
   consumer's attribute filter never matches.
3. **HEAD:** both revisions.
4. **Critique:** real, but it is a missing capability rather than a broken promise: nothing in
   `docs/features/demand-provisioning.md` says selection honours a requirement's attributes, and its "Not
   built" list says "placement by anything but eligibility and the roll". It is, however, not listed there as
   a limit either, and the failure is silent (the consumer stays unsatisfied forever with a compatible entry in
   the catalogue). Medium is slightly high for a single-node, two-editions-one-name setup. One point the
   reviewer did not draw out: `cap_invoke_kind` is name-only, so one node cannot serve both editions of one
   name without ticket 01's double dispatch — the fix must *choose* the matching entry, not add a second
   install. The reviewer's criteria ("single-consumer case", keep the name-based demand metric) stay inside
   that.
5. **Already known:** no.
6. **Sibling surface:** the presence path is already attribute-aware (`provisioner.rs:1122`,
   `policy.filter.matches(&e.provides)`, and `:1100` counts providers with the full filter) — the two paths
   disagree, which supports calling the demand path the defect.

## 03 · Completed task status reverts after recovery — CONFIRMED, narrower than stated (theirs Medium · mine Low-Medium)

1. **Verdict:** CONFIRMED for the mechanism; PARTIAL on consequence.
2. **Evidence:** `src/agent/state_machine.rs:737-748` (`write_kv_and_signal`), `:792-803`
   (`write_counter_kv`) and `:813-827` (`write_policy_kv`) each call `apply_and_notify` and gossip, with no
   `wal.append*`. The neighbouring `write_owned_kv` (`:952-956`) does append, and its comment says why
   ("the request must survive this node's restart — #673's review, finding 4"). The doc at `:276` calls
   `agent/{node}/state` "the durable, mesh-visible copy"; `docs/plans/adopter-surface.md:346-347` says the
   machine "has a checkpointed state". The wiki's list of write sites that honour apply-then-persist
   (`docs/wiki/dev/architecture/runtime-invariants.md` §Persistence, invariant 1) names `write_owned_kv` and
   does not name the state or counter writers — so the wiki is accurate and the doc comment over-claims.
3. **HEAD:** both revisions.
4. **Critique:** the crash image (copy `snapshot.bin` + `wal.bin` after a `set_requiring_sync` receipt) is a
   fair crash simulation. Two things lower the weight. (a) Single node only: in a fleet the peers hold `Done`
   at a higher HLC and anti-entropy returns it to the recovered node; the test has no peer. (b) The KV state is
   stale across *any* restart: `AgentStateMachine::new` (`:234-247`) starts at `Idle` in memory and writes
   only the policy, so after the reviewer's own orderly restart KV says `Done`/`Planning` while the live
   machine is `Idle` (their test asserts `Planning` on the reopened node before any transition). Putting the
   writes on the WAL fixes the crash/snapshot gap but not that mismatch; the acceptance criteria do not see
   it. The fix itself (`append_try` after apply) fits the persistence invariant.
5. **Already known:** not tracked. The #673 finding fixed the same pattern for the grant request only.
6. **Sibling surface:** all three writers above, plus `force_failed_transition` (`:773-790`) which uses them;
   other direct `apply_and_notify` callers without a WAL hand-off were not audited (the file list includes
   `capability_ops.rs`, `emergent*.rs`, `opacity.rs`, `mcp.rs`, `a2a.rs`) — most are re-asserted soft state,
   but nobody has enumerated them.

## 04 · MCP returns an error for a successful guest reply — CONFIRMED (theirs Medium · mine Low)

1. **Verdict:** CONFIRMED; cause exact.
2. **Evidence:** `mycelium-wasm-host/src/runtime.rs:321-332` — `Served::call` knows the outcome but turns a
   failure into bytes prefixed `component-error: ` / `host-error: `; `BridgedCall.reply` is
   `oneshot::Sender<Vec<u8>>` (`:371-374`), so the outcome is dropped at `:473-474`; the MCP handler then
   classifies by prefix at `:703-705`. At `v2.40.0` the same test is at `runtime.rs:566` (then over an RPC).
3. **HEAD:** both. HEAD's in-process bridge makes the fix smaller (change the channel's item type).
4. **Critique:** over-rated. Only a guest that returns *raw text* beginning with one of two exact prefixes is
   affected; a JSON reply cannot begin that way, and tool results are normally JSON. The direction is
   fail-closed (a success read as an error), not an error read as success. The wider point the reviewer
   touched but did not press: the in-band prefix is the *only* error signal on the direct
   `cap.invoke/{ns}/{name}` path too, so a mesh caller has the same ambiguity and no fix is offered for it
   ("keep the existing direct capability reply compatible"). The convention is documented nowhere in `docs/`
   — the only other mention is `examples/coop/src/bin/provisioning.rs:265`, which tests replies by prefix.
5. **Already known:** no.
6. **Sibling surface:** the direct RPC path (above) and any caller copying the coop example's prefix test.

## 05 · The last budgeted planning turn cannot use its tool — CONFIRMED as off-by-one against the docs (theirs Medium · mine Low-Medium)

1. **Verdict:** CONFIRMED; whether the code or the wording is wrong is a maintainer decision.
2. **Evidence:** `src/agent/state_machine.rs:436` increments `turn_count` on entering `Planning`; the guards at
   `:425-427` (commit) and `:463-465` (fast-fail) refuse `→ Invoking` when `turn_count >= max`. With
   `max_turns = 1` the first `Planning` sets the count to 1 and the tool is refused. The docs say "Maximum
   number of LLM turns (Planning→…→Reflecting cycles) per task. Blocks any `→ Invoking` transition once
   exceeded" (`:102-103`) and "at most {n} LLM turns per task" (`mycelium-guardrails/src/policy.rs:116`,
   `:207`). "Once exceeded" is `>`, the code is `>=`. `tool_budget` uses the same comparison correctly because
   its counter moves at `Invoking`, not before.
3. **HEAD:** both.
4. **Critique:** the strongest argument is one the reviewer did not make: `max_turns(0)` and `max_turns(1)`
   behave identically (no tool call ever). Against it: there is a coherent reading in which turn N must be
   the final answer (`docs/guide/06-tool-discovery.md:225-226`: the loop runs "until the LLM emits a final
   answer (no more tool calls)"), and the guard never limits `Planning` itself, only `Invoking`. The limit is
   self-imposed (Tier B) and errs strict, so there is no safety exposure. No test pins either meaning — a
   grep finds no state-machine test of `max_turns` at all. Changing `>=` to `>` changes behaviour for every
   adopter (`examples/llm_agent.rs:1858` gets 10 tool cycles instead of 9) and would need a
   `deprecations.md` entry; the ticket does not say so.
5. **Already known:** no.
6. **Sibling surface:** `commit_invoking_granted` (`:530-545`) goes through the same `try_commit`, so the
   grant door has the same count.

## 06 · A component-source read occupies the Tokio worker — CONFIRMED, artificial magnitude (theirs Medium · mine Low)

1. **Verdict:** CONFIRMED by reading.
2. **Evidence:** `runtime.rs:595-598` — `source.fetch(..)` and `verify_artifact(..)` (SHA-256) run inline in
   the `async fn install`; `spawn_blocking` begins at `:617` for compile, instantiate and `describe`. Same
   shape at `v2.40.0:478-480`.
3. **HEAD:** both.
4. **Critique:** the 500 ms stall is the fixture's own (`WaitingLibrary::fetch` blocks on `recv_timeout`); the
   README says so. Of the shipped sources only `FsLibrarySource::fetch` does I/O (`artifact.rs:315`, one
   `std::fs::read` of a component "well under the mesh frame cap", `runtime.rs:591`); the mesh and HTTP
   sources answer from a prefetched in-memory cache (`mesh_source.rs:302-304`, `http_source.rs:133-135`). So
   on shipped code this is a millisecond file read plus a hash. It matters for a third-party
   `ArtifactSource` — the trait (`artifact.rs:179-181`) is synchronous and says nothing about blocking. It
   does not contradict a stated claim: row D (`docs/plans/post-360-hardening.md:204-206`) and
   what-is-proven line 75 promise *guest code* and "install's compile, instantiation and `describe`" off the
   workers, not the fetch. The fix is cheap and consistent with `BlobRuntime`, which already pulls on the
   blocking pool (`runtime.rs:951-960`).
5. **Already known:** no.
6. **Sibling surface:** `BlobRuntime::install` runs `create_dir_all` (`:911`), `rename` (`:961`) and the
   plain `with_activation` hook (`:964-966`, "trigger a model load") inline on the worker — the last can be
   genuinely slow, and only the `entry_activate` variant is on `spawn_blocking` (`:972`).

## 07 · A new relative placement path loses its disk estimate — CONFIRMED (theirs Medium · mine Low, but wider than stated)

1. **Verdict:** CONFIRMED; cause exact; not macOS-specific.
2. **Evidence:** `mycelium-wasm-host/src/resources.rs:53-57` — the walk
   `while !existing.exists() { existing = existing.parent()?; }` reaches `Path::new("")` for a relative path
   whose first component does not exist; `"".exists()` is false and `"".parent()` is `None`, so the function
   returns `None` before `canonicalize` (`:58`). The trait contract at `:24-26` says implementations "should
   measure the nearest existing ancestor".
3. **HEAD:** both (file unchanged).
4. **Critique:** the reviewer under-sold the reach and over-sold the harm. Reach: the stem's **default**
   placement root is the relative `"artifacts"` (`stem.rs:429`, also `:209`), so an unconfigured blob stem
   hits this, not only a deployment that chose a relative path. Harm: `None` is documented as permissive
   (`resources.rs:15-18`), so the provisioner's headroom check (`provisioner.rs:630-642`) is skipped — but
   only until the directory exists, and `BlobRuntime::install` creates it first thing (`runtime.rs:911`),
   before its own absolute fail-fast check (`:919-933`), which therefore still works. The exposure is the
   headroom *policy* for the first install attempt on a fresh node. Low. I did not check whether a stem's
   staging directory under the root is created at start (that would close the window for mesh/object-store
   stems).
5. **Already known:** no. The crate's own test (`resources.rs:78-84`) covers only an absolute ghost path.
6. **Sibling surface:** `activation_sandbox.rs:595` already uses `std::path::absolute(placement_root)` — the
   one-line pattern the fix needs.

## 08 · Install progress reports the catalogue estimate — CONFIRMED (theirs Low · mine Low)

1. **Verdict:** CONFIRMED; cause exact.
2. **Evidence:** `runtime.rs:637` — `progress(entry.size_bytes, entry.size_bytes)` after the bytes are in
   hand; `size_bytes` defaults to 0 (`catalog.rs:109`) and is a ranking hint (`catalog.rs:49`). `ProgressFn`
   is documented `(bytes_fetched, bytes_total)`, "`bytes_total = 0` means unknown" (`runtime.rs:94-97`).
3. **HEAD:** both (`v2.40.0:519`).
4. **Critique:** fair and fairly rated. The practical effect inside the project: the provisioner's loading
   tier returns early on `total == 0` (`provisioner.rs:798-800`), so an entry with no hint never advertises
   `{ns}/loading` at all — harmless for a sub-second install. The blob runtime's whole-bytes path already
   does what the ticket asks (`runtime.rs:884-885`, `progress(len, len)`).
5. **Already known:** no.
6. **Sibling surface:** `BlobRuntime`'s already-placed branch reports the hint too (`runtime.rs:939`).

## 09 · Guardrail reports omit planning constraints — CONFIRMED (theirs Low · mine Low)

1. **Verdict:** CONFIRMED.
2. **Evidence:** `mycelium-guardrails/src/policy.rs:224-234` — the clause detail is built from
   `format!("{}/{}", f.namespace, f.name)` only.
3. **HEAD:** both (file unchanged).
4. **Critique:** fair; a legibility gap in the one API whose stated purpose is "honest disclosure"
   (`policy.rs:166-168`). No invariant at stake. Note the enforcement side also names only `ns/name` in its
   error: `PolicyViolation::RequiredCapabilityMissing(format!("{}/{}", …))`
   (`src/agent/state_machine.rs:454-456`) — the reviewer did not mention it and it is the message an operator
   actually sees when planning is held.
5. **Already known:** no.
6. **Sibling surface:** the `RequiredCapabilityMissing` message above.

---

## Not verified

- Nothing was executed, so the measured numbers (two `Completed` records, 52,266 bytes, the coverage
  percentages, 840/840 Quint agreement) are taken from the reviewer's logs, not reproduced. Each is what the
  code predicts.
- Ticket 01: what a second `register_mcp_tool_unstoppable` under the same tool name does was not traced.
- Ticket 07: whether a stem creates `<placement_root>/stage` at start (which would make the root exist) was
  not traced.
- Ticket 03: the claim that anti-entropy repairs the state in a multi-node fleet is from the LWW design, not
  from a test.
- The Quint model and the coverage tooling were not reviewed.
