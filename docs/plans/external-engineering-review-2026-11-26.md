# The third-party engineering review of 2026-11-26 — verification and the plan that answers it

**Status:** **rev 0.4, 2026-11-30 — tier 1, tier 2's four buckets and bucket W merged; released in v2.41.0 with buckets T and K.** Tier 1 (ER1–ER9,
ER6-T) #839–#847, with ER5 PR 2 #871 ([`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md));
ER10 #849; tier 2 (§8) D #851, C #852, B #853, A #854, with the follow-ups E1 #855 and E2 #857; rounds 23–28 (§9)
bucket W (ER39–ER42) #858; bucket T (ER46–ER48) #862; bucket K (ER43–ER45) #863. **The closures are in the rows**
(2026-12-05, rule 2, read at `main` `d8d1e3cf`, the follow-up the release owner's §5b decision asked for): tier 1's in
the urgent-fixes file, beside each row's design; ER10–ER33 under each row of §4 below; bucket W below its rows in §9;
buckets K and T, already in the rows, checked and given their files. Each row's *State now* line names what is *not
built*, and ER33 is only partly delivered (R10-06 was taken out of #854). §9's low batch delivered in #898 and #902, released in v2.42.0. ER26 (#950) and tier 3
(ER34–ER38: #967–#971, #975, #976) released in v2.43.0. Open: ER19, D4's reproduction (the blob-reuse gap, ER21). D1 decided 2026-12-15 (§5): not vendored. Earlier:
**rev 0.3, 2026-11-27 — decisions taken by delegation** (rev 0.3: the maintainer delegated §5's
decisions, to be taken as recommended where consistent with the architectural objectives and a Promise approach;
thirteen are taken, D1 is open, and the rows are *buildable* accordingly — **the triage and the designs are still
to be read by the maintainer**; rev 0.2, the same day: tier 1 was designed row by row in
[`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md), and the designs corrected this plan in
four places — a schedule's phase change is not safe (ER2), ER4 needs no new lock, ER6 cannot retire a fact by its
absence, and the tuple space has the blackboard's failover flaw, a new row ER6-T). Written for discussion with the maintainer. Each row's **State** line says whether it is *buildable*. The
triage (§1, §4) is this plan's, not the reviewer's, and §2 shows both side by side.

The review is a set of twenty-two rounds of testing by a third party, run on 26 and 27 November 2026, delivered as
one folder per round: a `README.md`, one ticket per finding, the reproduction (Rust tests, Python and TypeScript
drivers, Quint models and their traces) and the captured logs. It holds **127 ticket documents**. **The review is
not vendored** — whether its text is copied into `external/` is decision D1 — so this plan names each ticket by
round and number (`R7-01`) or, for rounds 19 to 22 whose tickets are named, by round and short name.

**The reviewer's method.** Every finding is reproduced through a public API or a shipped binary, with a passing
control beside it, on two revisions: the public `v2.40.0` (`d974fc76`) and a supplied checkout at `542df4ae`
(`main` as of 2026-11-16). From round 12 the rounds also report line coverage of the WASM-host library, and round
22 ran part of its suites against `01bb75b2`.

**This verification's method.** Every ticket was read against the code by a read-only agent that was given the
ticket, its reproduction and its logs, and no hypothesis; fourteen agents, one per round or small group of rounds.
Each traced the reproduction's entry point to the line that produces the behaviour, checked the reviewer's stated
cause, and looked for the same flaw at sibling entry points (verification policy, rule 1). Their notes are in
[`external/2026-11-26-engineering-review/verification/`](external/2026-11-26-engineering-review/verification/), one
file per group. **Nothing was built or run, and the reviewer's suites were not executed.** A verdict of *confirmed*
means *the code reads that way*; the reviewer's counts and timings are consistent with the code and were not
reproduced. **The author of this plan read the agents' notes, not every cited line** — §7 says what that leaves
open, and rule 2 of the policy asks for a second reader before any row closes.

**Revisions.** Rounds 1 to 17 were verified at `542df4ae` and compared with `v2.40.0`. `main` had moved 161
commits by then, so the candidate-urgent tickets and every ticket whose file had changed were read again at
`01bb75b2` ([`reverify-head.md`](external/2026-11-26-engineering-review/verification/reverify-head.md)). Rounds 18
to 22 were verified at `01bb75b2` directly. Line numbers in §2 are at `542df4ae` for rounds 1 to 17 and at
`01bb75b2` for rounds 18 to 22; the rows of §4 tier 1 give them at `01bb75b2`.

**The private companions.** Eight tickets (all of rounds 1 to 3, and R4-02 to R4-05) concern the private AE and RA
companions. They were verified the same way, and their detail is kept out of this repository: two are urgent, one
medium, four low, one a coverage request. They are tracked in the private repository and appear here only in the
counts.

## 1 · What the review found, and what the verification found

- **Nothing was refuted.** Of 127 tickets, every one describes behaviour the code has, and the reviewer's stated
  cause was accurate in every ticket traced — to the function, and usually to the line.
- **Six need no action.** They are documented design, or a contract the documents never made (§4, last list).
- **The priorities run high.** The reviewer rates what the fixture showed, not how reachable it is from a shipped
  path: *Medium* is the default for anything that is not cosmetic. This plan's triage, by ticket document:
  **11 urgent** (9 here, 2 private), **41 medium** (40 here, 1 private), **69 low** (65 here, 4 private),
  **6 no action** (5 here, 1 private).
- **Almost nothing was already tracked.** No GitHub issue, plan row or `what-is-proven.md` entry names any of them.
  The exceptions are in §3: one partly fixed on `main` since the checkout (A2A cancel), one hazard this
  repository recorded as fixed that was fixed for one round only (R12-01), and one that is the unfixed half of a
  family already fixed elsewhere (R8-01, R7-01).
- **Every candidate-urgent ticket is still present at `01bb75b2`**, except R9-01, which is partly fixed.

What the verification found that the review did not — the review does not enumerate sibling surfaces, and about a
third of the tickets have a wider one:

- **One mechanism is behind four tickets in three rounds.** Two registrations share one KV key, and the handle
  that is dropped tombstones it for both (`mycelium-core/src/kv_persist.rs:133-144`). It is reported as a shared
  model demand (R6-06), a retired prompt disabling its replacement (R10-03), two requirement filters on one `req/`
  key (R21) and a retired MCP tool removing its replacement (R22). Every `run_kv_persist_task` caller has it,
  including `advertise_capability`, and a plain drop-then-re-register under one name reaches it with no overlap.
- **R6-02 is unbounded.** The ticket reports the due slot running three times after a period is lengthened; the
  code re-runs it every check interval for as long as the node holds, and entries already written have no route
  that clears them.
- **A placed blob is reused without being re-hashed** (`mycelium-wasm-host/src/runtime.rs:937-939`, and the
  default probe at `:788` is `path.exists()`). Not filed by the reviewer; found beside the round 20 publish
  ticket. It is the one place in this set where damaged bytes could reach activation unverified. **Read, not
  reproduced** (D4).
- **R10-11 is wider than a NaN.** `partial_cmp_cap` returns `None` for `Integer` against `Float`
  (`src/capability.rs:324-333`), so a provider advertising `latency = 7` beside one advertising `7.5` takes the
  same path, and the comparator is not a total order.
- **R13-02 has a second door.** The object-store manifest source maps *not found* to an empty manifest the same
  way (`mycelium-wasm-host/src/object_store_source.rs:190`); the reviewer's control tested only an error.
- **R14-03 meets critique row CR7.** Entries are staged inline in the ticker and before provenance, so an admitted
  member can stall a stem's provisioning, health pass and stop with one unsigned catalogue line.
- **R8-01 has a likelier trigger than the one reported**: a late remote append with a lower HLC than the cursor is
  skipped the same way as an equal stamp, and the gateway's SSE log route has the same cursor
  (`src/agent/http/overlay.rs:683-709`).

## 2 · Finding by finding

One table per round. *Theirs* is the reviewer's proposed priority; *Ours* is this plan's; *Row* is the row of §4
that answers it. **U** urgent, **M** medium, **L** low, **—** no action. A verdict of *confirmed* is by reading.

### Rounds 1 to 5

Rounds 1 to 3 and R4-02 to R4-05 are the private companions (see the header).

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R4-01 | A transient tuple queue reuses effect ids after a restart | High | confirmed | U | `mycelium-effects/src/tuple_consumer.rs:86-88`; `mycelium-tuple-space/src/store.rs:171` | ER3 |
| R5-01 | LangGraph pending writes are not in task-path order | High | partly — the adapter side confirmed | M | `saver.py:543-546` (`:603` at `01bb75b2`); `task_path` stored, never read | ER28 |
| R5-02 | The Strands writer fences its own retry | Medium | confirmed | M | `strands-session-mycelium/…/store.py:463`, `:630-636`, `:379-381` | ER28 |
| R5-03 | A changed-content retry is last-write-wins | decision | confirmed, by design | — | documented at `saver.py:807-812` | — |

### Round 6

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R6-01 | A wiki read resolves a page to sections newer than its manifest | High | confirmed | M | `mycelium-wiki/src/fs.rs:263-267`, `:332-340` | ER30 |
| R6-02 | Lengthening a schedule's period re-runs the due slot | High | confirmed, understated | U | `src/schedule.rs:711-714`, `:366-372` | ER2 |
| R6-03 | A schema rename whose destination cannot be set drops the field | High | confirmed | M | `src/schema_evolution.rs:141-144` | ER30 |
| R6-04 | String-to-integer migration goes through `f64` | Medium | confirmed | L | `src/schema_evolution.rs:118` | ER30 |
| R6-05 | A late slot whose runs all fail is re-run; the trace says it is not | Medium | confirmed | L | `src/schedule.rs:710-720` | ER2 |
| R6-06 | Two declarers of one requirement share a writer key | Medium | confirmed | M | `src/agent/capability_handle.rs:277-291`; `kv_persist.rs:133-144` | ER10 |
| R6-07 | `await_ready` can return up to 250 ms past its deadline | Medium | confirmed | L | `mycelium-reason/src/resume.rs:89-100` | ER38 |
| R6-08 | `list_schemas` returns migration records | Low | confirmed | L | `mycelium-core/src/schema_handle.rs:163-175` | ER30 |
| R6-09 | An identical wiki rewrite publishes a new revision | Low | confirmed — a contract question | L | `mycelium-wiki/src/fs.rs:202-211` | ER30 |

### Round 7

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R7-01 | Two senders can write one mailbox key | High | confirmed | U | `src/agent/mailbox.rs:309-312` | ER1 |
| R7-02 | The causal chain joins on the operation, not the attempt | High | partly | M | `src/closure.rs:232-248` | ER32 |
| R7-03 | A mailbox tombstone never reaches the WAL | Medium | confirmed | M | `src/agent/mailbox.rs:183-195` | ER11 |
| R7-04 | A mailbox drain does not observe its cancel while blocked | Medium | confirmed | L | `src/agent/mailbox.rs:280-290`, `:237` | ER38 |
| R7-05 | wire-check's presence floor counts hosts that do not declare the band | Medium | confirmed — the checker follows plan D17 | L | `src/wire_check.rs:735-739` | ER34 |
| R7-06 | wire-check's type-cross error ignores a hostable artifact | Medium | confirmed | L | `src/wire_check.rs:471-493` | ER34 |
| R7-07 | `Ne` matches across value types | Medium | confirmed | L | `src/capability.rs:341` | ER14 |
| R7-08 | An evidence record's index is a count of accepted records | Medium | confirmed | L | `src/closure.rs:146`, `:161` | ER32 |
| R7-09 | Trace JSON key order depends on `preserve_order` | limitation | confirmed, documented | — | `mycelium-reason/src/knowledge.rs:29-36` | — |
| R7-10 | A summary expires on its own time, not its sources' | Low | confirmed — the doc overstates | L | `src/knowledge/selection.rs:578-582` | ER35 |

### Round 8

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R8-01 | A live log subscription skips a replicated append | High | confirmed | U | `mycelium-core/src/kv_handle.rs:565-566` | ER8 |
| R8-02 | A slash-less prefix equal to a first segment hides live keys | Medium | confirmed | M | `mycelium-core/src/store.rs:927-939` | ER16 |
| R8-03 | A cancelled TS worker still receives a schedule run | Medium | confirmed | L | `mycelium-ts/src/sse.ts:51`, `:83-85` | ER27 |
| R8-04 | A policy that cannot be serialised is silently not published | Medium | confirmed | L | `src/agent/state_machine.rs:813-817` | ER11 |
| R8-05 | TS `shardFor` ignores the caller's deadline | Medium | confirmed | L | `mycelium-ts/src/agent.ts:1262-1266` | ER27 |
| R8-06 | Re-applying an identical tombstone reports a new change | Medium | confirmed | M | `mycelium-core/src/store.rs:591-595` | ER17 |
| R8-07 | With one update per message, SWIM never samples at random | Medium | confirmed, narrow | L | `mycelium-core/src/swim_membership.rs:203`, `:212` | ER37 |
| R8-08 | AgentFacts `max-age` ignores the fields' ages | Medium | confirmed | L | `mycelium-agentfacts/src/http.rs:49` | ER35 |
| R8-09 | An idle log watcher is not reaped | Low | confirmed | L | `mycelium-core/src/kv_handle.rs:569` | ER8 |

### Round 9

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R9-01 | A cancelled A2A task is completed afterwards | High | confirmed; partly fixed on `main` | M | `src/agent/a2a.rs` — see §3 | ER26 |
| R9-02 | A stream says `working` while a poll says `submitted` | Medium | confirmed | L | `src/agent/a2a.rs:1193-1200` | ER26 |
| R9-03 | A narrower tuning intent leaves the old fields applied | Medium | confirmed | M | `src/agent/tuning_governor.rs:374-391` | ER31 |
| R9-04 | A range filter keeps only its last bound | Medium | confirmed | L | `mycelium-reason/src/route.rs:545-549` | ER38 |
| R9-05 | A failed span collection loses the drained batch | Medium | confirmed | L | `src/span_export.rs:342-354` | ER38 |
| R9-06 | One group's flaps escalate every conflicting group | Medium | confirmed | M | `src/agent/emergent.rs:1146-1160` | ER31 |
| R9-07 | An Ollama error body reads as an idle model | Medium | confirmed | L | `mycelium-reason/src/ollama.rs:112-120` | ER38 |
| R9-08 | A2A ignores the non-blocking send option | Medium | confirmed, by design | — | `src/agent/a2a.rs:271-273` | — |
| R9-09 | A span's parent is paired with the child's trace | Medium | confirmed | L | `src/span_export.rs:244-247` | ER35 |
| R9-10 | A membership intent with `min > max` is accepted | Medium | confirmed | L | `src/agent/membership_governor.rs:359-362` | ER31 |
| R9-11 | A corrected profile publishes the old values | Low | confirmed | L | `mycelium-reason/src/route.rs:150-174` | ER38 |

### Round 10

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R10-01 | Dispatch uses a governed group's old membership | High | confirmed | U | `src/agent/emergent_groups.rs:209-210`, `:253-254` | ER9 |
| R10-02 | Removed skills remain at the gateway | High | confirmed | M | `src/declare.rs:264-273` | ER13 |
| R10-03 | Retiring a prompt disables its replacement | Medium | confirmed | M | `kv_persist.rs:133-144`; `src/agent/llm_handle.rs:88-92` | ER10 |
| R10-04 | Wired dispatch and demand ignore the caller's `max_age` | Medium | partly — the field doc names `resolve` only | L | `src/agent/wiring.rs:118`, `:143`; `src/agent/demand.rs:38-66` | ER35 |
| R10-05 | One 5xx stops a unit from being declared | Medium | confirmed | M | `src/declare.rs:63-65`, `:239-241` | ER13 |
| R10-06 | A simulated random stream repeats one value | Medium | confirmed (simulation only) | M | `mycelium-core/src/sim_seam.rs:481`; `mycelium-sim/src/seams.rs:195` | ER33 |
| R10-07 | A standing watch does not learn of an expiry | Medium | confirmed | M | `src/agent/capability_handle.rs:214-216`, `:488-492` | ER15 |
| R10-08 | A reused bundle directory keeps the old witness | Medium | confirmed | L | `mycelium-sim/src/bundle.rs:144-173` | ER33 |
| R10-09 | Recorded text loses its line breaks | Medium | confirmed | L | `mycelium-sim/src/trace.rs:113-125`, `:184-221` | ER33 |
| R10-10 | The persistent sender count omits a local delivery | Medium | confirmed | L | `mycelium-core/src/ops.rs:102`; `connection.rs:942-960` | ER38 |
| R10-11 | An incomparable latency scrambles provider ranking | Medium | confirmed, wider than reported | M | `src/agent/wiring.rs:213`; `src/capability.rs:324-333` | ER14 |
| R10-12 | A valid template draws a misleading warning | Low | confirmed | L | `src/declare.rs:259` | ER13 |

### Round 11

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R11-01 | A completed fact returns after failover | High | confirmed | U | `mycelium-blackboard/src/lib.rs:673-695` | ER6 |
| R11-02 | `eq` and `present` on one key: the later replaces the earlier | High | confirmed | M | `mycelium-blackboard/src/lib.rs:100-109`; `http.rs:67-76` | ER29 |
| R11-03 | Two keyed outputs share one slot; the depth leaks | High | confirmed | U | `mycelium-tuple-space/src/store.rs:436-438` | ER7 |
| R11-04 | A promoted board reuses a completed fact's id | Medium | confirmed | M | `mycelium-blackboard/src/store.rs:170-171` | ER6 |
| R11-05 | A recovered worker keeps its old locality | High | confirmed, narrow trigger | L | `src/agent/lifecycle.rs:1185-1186`, `:1407-1409` | ER38 |
| R11-06 | An identical consensus retry reports `Superseded` | Medium | confirmed | M | `src/consensus.rs:1967-1969`, `:1999-2005` | ER29 |
| R11-07 | A queued lock starts after its wait | Medium | confirmed, by design | — | `src/agent/lock_service.rs:102-117` | — |
| R11-08 | A cross-group timeout misstates the quorum | Medium | confirmed | L | `src/consensus.rs:3736` | ER36 |
| R11-09 | A failed connection is listed as connected | Medium | confirmed | L | `src/agent/topology.rs:26-28` | ER36 |
| R11-10 | A direct hand-off is counted twice | Medium | confirmed | L | `mycelium-tuple-space/src/store.rs:252-255`, `:346`, `:477` | ER7 |
| R11-11 | Depth omits keyed waiters | Medium | confirmed, by design | — | `mycelium-tuple-space/src/lib.rs:260` | — |
| R11-12 | An example loses its completion marker | Medium | confirmed | L | `examples/fluid_pipeline/worker/worker.py:133-136` | ER38 |
| R11-13 | An example's second run reports complete early | Medium | confirmed | L | `examples/fluid_pipeline/…/coordinator.py:163`, `:181` | ER38 |

### Round 12

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R12-01 | One request executes on two builds of a capability | High | confirmed | U | `mycelium-wasm-host/src/provisioner.rs:1009`, `:712` | ER4 |
| R12-02 | The demand pass installs an edition that does not match | Medium | confirmed | M | `provisioner.rs:1031-1033` | ER20 |
| R12-03 | A completed task's state reverts after an abrupt restart | Medium | confirmed, narrower | L | `src/agent/state_machine.rs:737-748`, `:792-803` | ER11 |
| R12-04 | A successful guest reply that starts with an error prefix is an MCP error | Medium | confirmed | L | `mycelium-wasm-host/src/runtime.rs:703-705` | ER23 |
| R12-05 | The last budgeted turn cannot use its tool | Medium | confirmed against the docs | L | `src/agent/state_machine.rs:425-427`, `:436`, `:463-465` | ER38 (D5) |
| R12-06 | A component-source read runs on the executor | Medium | confirmed, artificial magnitude | L | `runtime.rs:595-598`, `:617` | ER25 |
| R12-07 | A new relative placement path has no disk estimate | Medium | confirmed, wider reach | L | `mycelium-wasm-host/src/resources.rs:53-57` | ER38 |
| R12-08 | Install progress reports the catalogue estimate | Low | confirmed | L | `runtime.rs:637` | ER36 |
| R12-09 | The guardrail report omits planning constraints | Low | confirmed | L | `mycelium-guardrails/src/policy.rs:224-234` | ER36 |

### Round 13

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R13-01 | The mirror reads one manifest, reconciliation another | High | confirmed | M | `mycelium-wasm-host/src/bin/mycelium-stem.rs:199-222` | ER18 |
| R13-02 | A missing manifest tombstones the publisher's catalogue | Medium | confirmed | M | `mycelium-wasm-host/src/catalog.rs:449`; `librarian.rs:112-121` | ER18 |
| R13-03 | A cancelled stage leaves its `.part` file | Medium | confirmed | M | `http_source.rs:444-450`, `:482`, `:488` | ER18 |
| R13-04 | The mesh source reports a transport error as *not held* | Medium | partly — largely by design | L | `mesh_source.rs:161-163` | ER35 |
| R13-05 | A repeated manifest key republishes every pass | Medium | confirmed | L | `catalog.rs:506-511` | ER18 |
| R13-06 | The mesh source cannot fetch an empty artifact | Low | confirmed | L | `mesh_source.rs:100`, `:224` | ER38 |
| R13-07 | Dropping the mesh serving handle does not stop serving | Low | confirmed | L | `mesh_source.rs:86-87` | ER5 |
| R13-08 | A zero-length range returns `Some(empty)` unchecked | Low | confirmed against the trait doc | L | `http_source.rs:313-315`; `mesh_source.rs:196-198` | ER35 |

### Rounds 14 to 17

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R14-01 | A retired component handles a request after its replacement | High | confirmed | U | `mycelium-wasm-host/src/stem.rs:538`; `runtime.rs:723-743` | ER5 |
| R14-02 | Queued readiness commands start after shutdown | Medium | confirmed | L | `activation.rs:475`; `stem.rs:686` | ER5 |
| R14-03 | An unrelated transfer stalls a ready install | Medium | confirmed, understated | M | `stem.rs:513-519`, `:529` | ER19 |
| R14-04 | Withdrawing one model removes another's live skill | Medium | confirmed | L | `serve.rs:28-33`; `src/agent/llm_handle.rs:59-60` | ER24 |
| R14-05 | A placement-path placeholder is expanded twice | Low | confirmed | L | `activation.rs:65-81` | ER38 |
| R14-06 | `.rendered` files survive an uninstall | Low | confirmed | L | `activation.rs:184`; `runtime.rs:996-998` | ER38 |
| R14-07 | A process exit is recorded as a host timeout | Low | confirmed | L | `activation.rs:262`, `:148` | ER36 |
| R14-08 | The loader accepts `while_live` qualifiers the stem ignores | Low | confirmed | L | `src/capability_config.rs:302`; `serve.rs:14-17` | ER37 |
| R15-01 | The gateway answers `503 not written` for an applied publication | Medium | confirmed | M | `mycelium-wasm-host/src/gateway.rs:94-95` | ER12 |
| R15-02, R16 | Seatbelt status says `enforced` where no profile can be applied | Medium | confirmed (diagnostic only) | L | `activation_sandbox.rs:140-154` | ER36 |
| R17-01 | Two capability names for one content address: only the first is served | Medium | confirmed | M | `provisioner.rs:203`, `:712`, `:1141-1146` | ER20 |

### Rounds 18 to 22

| Ticket | Finding | Theirs | Verdict | Ours | Where | Row |
|---|---|---|---|---|---|---|
| R18-01 | A departure is counted by one supervisor and not another | Low | confirmed | L | `provisioner.rs:1363`, `:1378-1389`; `docs/operations/metrics.md:187` | ER35 |
| R19 delayed markers | A departure warning blames a crash when the marker was late | Low | confirmed, within the documented bound | L | `provisioner.rs:1341-1359`, `:1213-1219` | ER36 |
| R19 description verification | `verify` reads the oldest row for a capability | Medium | confirmed | M | `mycelium-wasm-host/src/tools.rs:305` | ER21 |
| R19 list attribute keys | `list` writes an attribute key unquoted | Low | confirmed | L | `tools.rs:220` | ER21 |
| R19 publish retry | Re-running a publish removes the proposal's review | Medium | confirmed | M | `tools.rs:112-120`, `:166-183`; `catalog.rs:486-493` | ER21 |
| R19 r13-08 extension | The object-store source has R13-08's early return | Low | confirmed; adds nothing new | L | `object_store_source.rs:260-262` | ER35 |
| R19 store backends | The advertised HTTPS and Azure stores are not built | Medium | confirmed | M | `mycelium-wasm-host/Cargo.toml:75` | ER22 |
| R20 host instantiation counter | A failed instantiation is counted | Low | confirmed | L | `mycelium-wasm-host/src/host.rs:451` | ER36 |
| R20 damaged blob | A republish succeeds over a damaged blob | Medium | confirmed | M | `artifact.rs:270`; `tools.rs:169` | ER21 |
| R20 missing completion | A refusal, or no choice, becomes an empty answer | Medium | confirmed | M | `src/agent/llm.rs:187-190` | ER24 |
| R21 activation callback | The path-only activation hook runs on the executor | Medium | confirmed | M | `runtime.rs:965-967` | ER25 |
| R21 blob retry progress | Blob reuse reports the catalogue estimate | Low | confirmed; a second site of R12-08 | L | `runtime.rs:939` | ER36 |
| R21 checkpoint cursor | Checkpoint paging skips across namespaces | Medium | confirmed | L | `saver.py:747`, `:779`, `:807` | ER28 |
| R21 Strands read | A read of an unused id reserves the session | Medium | confirmed | M | `strands-session-mycelium/…/store.py:353-368`, `:480` | ER28 |
| R21 two editions | Two requirement filters share one `req/` key | Medium | confirmed | M | `src/agent/capability_handle.rs:277-282` | ER10 |
| R22 MCP discovery schema | A WASM tool's argument schema is nested one level too deep | Medium | confirmed | M | `runtime.rs:673-686`; `src/agent/http/mcp_bridge.rs:72` | ER23 |
| R22 MCP replacement | Retiring an old MCP tool removes its replacement | Medium | confirmed | M | `src/agent/mcp_handle.rs:153-164`; `src/agent/mcp.rs:213-227` | ER10 |
| R22 Eve partial unit | An interrupted Eve deployment loses its unit handle | Medium | confirmed | M | `mycelium-ts/src/eve.ts:757-773` | ER27 |
| R22 Eve void result | A void Eve tool yields a text block with no `text` | Medium | confirmed | M | `mycelium-ts/src/eve.ts:706`, `:644` | ER27 |
| R22 omitted provenance | Replay calls a divergence attributable when an input was dropped | Medium | confirmed, latent | L | `mycelium-core/src/decision.rs:672-674` | ER32 |
| R22 deleted prompt | A deleted prompt is advertised past the documented interval | Low | confirmed — the doc is wrong | L | `src/agent/llm_handle.rs:194-203` | ER35 |
| R22 field equality | Distinct trigger and target fields compare equal | Low | confirmed | L | `mycelium-core/src/decision.rs:664-666`, `:713` | ER32 |

## 3 · Already decided, already done, in progress

- **R9-01, A2A cancel.** I4's PR 3a (#799) and #821 landed after the reviewed checkout. Fixed: a completion writes
  only over its own reservation, so a cancelled task stays cancelled; an answer that arrives during a cancel is
  parked and decided. **Not fixed:** the sender's stream still emits `completed` after the cancel answered
  `canceled` (`src/agent/a2a.rs:1518-1521`, and the unary path at `:1042-1045`), so one task has three readings;
  and `docs/reference/adapter-contract.md:15` still says a task "is done before a cancel can arrive".
- **R12-01, two builds of one capability.** The hazard class is recorded as fixed (`docs/analysis/ratings.md:67-70`;
  the comment at `provisioner.rs:1004-1008`). The fix holds within one provisioning round; `started_caps` is rebuilt
  each round, and the stem ticks every 500 ms.
- **R8-01 and R7-01, unfixed halves of fixed families.** Post-360 row E fixed the log skip for group consumers
  (`docs/wiki/dev/architecture/runtime-invariants.md`, the row-E paragraph, near `:559` at `01bb75b2`), not
  `subscribe_log` — and the group consumer's own cursor still skips a row that arrives late with a lower stamp
  (`mycelium-core/src/log_cursor.rs:55`), which the design of ER8 found. The log route's key was salted
  with the node id in the audit of 2026-07-15 (`src/agent/http/overlay.rs:579-582`); the mailbox key was not.
- **R14-03 and critique row CR7** ([`external-critique-2026-11-12.md`](external-critique-2026-11-12.md)) are the
  same loop: CR7 has provenance checked before staging, this ticket has staging off the ticker. One row should
  carry both (ER19).
- **R17-01 and #738.** #738 fixed the untrusted form (an untrusted row for a hosted digest blocks a name); the
  trusted form remains.
- **R10-02 and #767.** #767's M1 fixed the watcher's unit handles and left skills.
- **R14-08 and #636.** #636 refused unknown keys for activations; `ServeDecl` and `CapDecl` still accept them.
- **R7-05 and plan D17** (`design-time-tooling.md:502-505`). The checker implements D17 as written, so the ticket
  asks for a decision to be revisited (D11), not a slip to be fixed.
- **R15-01 and the receipts ADR** (`docs/design/contracts-receipts.md:21`). The ADR already records `KvHandle::set`'s
  `false` as including *applied locally, gossip queue full*; the core gateway's KV route uses the receipt path, the
  WASM-host gateway does not.

## 4 · The rows

Each row is one PR in its own worktree unless it says otherwise, every fix written fail-first, an independent
adversarial review before merge, and the feature page updated where the feature changes (rule 5). The reviewer's
reproduction for a ticket is the natural starting point for the fail-first test, **read before it is run** — the
bundle is third-party code. Sizes: **S** up to a day, **M** a few days, **L** a week or more.

Three standing requirements. A row that adds a timer or reads a clock goes through `mycelium_core::sim_seam` (ER2,
ER8, ER15). A row that adds a `Mutex` or `RwLock` field adds its row to the lock-order table (ER10; ER4 and ER5 were designed
to hold their state under the existing lock, so row 21's text changes and no row is added). A row
that changes what an ack means changes a `floor_*` pin in the open (ER11, ER12, ER17).

### Tier 1 · Urgent: a wrong result, lost work or duplicated work on a path a deployment takes

**Each row of this tier is designed in full in
[`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md)** — the code as it is, the entry points,
the change, the tests, the order and the decisions each row waits on. The paragraphs below are the summary; where
the two differ, that file is the later one.

#### ER1 · A mailbox key names its sender *(R7-01)*

Two senders whose `hlc.tick()` agree write one key, `mailbox/{target}/{kind}/{hlc}`
(`src/agent/mailbox.rs:309-311`), and one message replaces the other. The gateway's `mailbox/deliver` route and
`deliver_event_in` share the function. The fix is the one the log route took: salt the key with the sender's node
id. `drain_prefix` parses the whole key suffix as hex (`:232-233`), so the parse changes with it, and a fleet of
mixed versions must drain both shapes. **Size S–M. State: buildable (D9).** **State now: delivered (#840), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §3 (2026-12-05).** *Not built:* refusing a `/` in a mailbox kind at deliver (D9′'s follow-up); two in-process `open_mailbox` calls on one kind both deliver; a restarted target can redeliver before a peer's tombstone arrives (pre-existing, stated in #840).

#### ER2 · A schedule's period can be lengthened *(R6-02; with R6-05)*

On success the marker is written as `max(old, new)` under the new period (`src/schedule.rs:711-714`), and
`fleet_last` then ignores it as too far ahead (`:356-375`), so the due slot runs again every check interval, with
no bound. Lengthening a period is the documented rollout (`:36-39`, `docs/features/recurring-work.md:84-86`);
shortening is safe. **A phase change is not** (rev 0.2): after a phase increase the writer can record `slot + 1`
under the new phase and that slot is never run; and a wall clock stepped back by more than 64 slots re-runs every
due slot with no period change at all. One rule fixes all three — the writer never keeps an entry the reader would
leave out — and with it an entry already written is replaced by the next run, so no route is needed to clear one. R6-05 rides with it: a late slot whose runs all fail is retried, and the trace line at `:720`
says it is not; correct the line. **Size M. State: buildable (D14).** **State now: delivered (#844), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §4 (2026-12-05).** *Not built:* the clock-step-back re-run (D14b amended; ER2-F1 a stated limit).

#### ER3 · A transient tuple space does not recycle effect ids *(R4-01)*

`operation_id` is `tuple/{ns}/{stage}/{id}` (`mycelium-effects/src/tuple_consumer.rs:86-88`) and a transient
space's `next_id` restarts at 0 (`mycelium-tuple-space/src/store.rs:171`); `persist: false` is the default. After a
restart, new work carries an old id and the destination acks it `Replayed` — a receipt for a commit that never
happened, against the ack-rung rule. The same holds with `persist: true` and a deleted or changed `wal_path`.
The destination does compare content: a reused id with a changed payload is a `Conflict` left in flight for good,
and only a reused id with the same bytes is acked `Replayed`. The designed shape (rev 0.2): a fresh id space starts
at `wall_ms << 10`, never at zero, in the tuple space and the blackboard, with the clock assumption named; a
lineage in the operation id is exact and a week or more. **Size S–M. State: buildable (D3a of the implementation plan).** **State now: delivered (#842; its id base changed by ER3-F1, E2 #857), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §5 (2026-12-05).**

#### ER4 · One capability, one running build *(R12-01)*

`started_caps` is a per-round local (`mycelium-wasm-host/src/provisioner.rs:1009`) and the lasting reservation is
keyed by artifact (`:712`), so a sibling build of the same name starts on the next tick and
`deliver_to_handlers` fans the call out to both (`mycelium-core/src/signal.rs:392`). Two versions of one name
coexist in a catalogue during any upgrade. Sibling: an install started by the presence pass does not stop the
demand pass starting another on the next round. ER20's fix (choose the matching entry) must not add a second
install, or it recreates this. **Size M. State: buildable; do before ER20.** **State now: delivered (#846), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §6 (2026-12-05).** *Not built:* the retire-then-replace PR (D4a); aliasing one placed file under two names (D4b, a later decision).

#### ER5 · A replaced or dropped stem stops what it started *(R14-01; with R14-02, R13-07)*

A replaced provisioner is dropped with no `uninstall` (`mycelium-wasm-host/src/stem.rs:538`), the serve loop's
`JoinHandle` detaches, and the retired component keeps its `cap.invoke` receiver (`runtime.rs:724`, `:740`). The
same belief — that dropping a handle stops its task — is in `Drop for Stem` (`stem.rs:694-703`, which aborts only
the ticker), in the re-probe round's detached tasks (`activation.rs:475`), and in the mesh source's doc
(`mesh_source.rs:86-87`). One row: every task a stem or provisioner spawns is stopped when its owner goes.
**Size M. State: buildable.** **State now: delivered (PR 1 #843, PR 2 #871), released in v2.41.0; both PRs closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §7.** *Not built:* install tasks are not aborted (D5a), so a late blob install on a stopped stem still runs its activation command; a kill path for a probe already in `spawn_blocking`.

#### ER6 · A promoted blackboard does not bring back, or reuse, what was completed *(R11-01, R11-04)*

`sync_from` adds snapshot facts and never retires a WAL-restored fact the snapshot lacks
(`mycelium-blackboard/src/lib.rs:673-695`); the snapshot carries live facts only, and `post_with_id` fences past
live ids only (`store.rs:170`), where a single store fences past acked ids too. Siblings: a lost fire-and-forget
`replicate` ack leaves the same fact on a live mirror with no restart; and `MirrorIndex::admit` (`lib.rs:278-280`)
would refuse a new fact that carries a reused id a third node saw acked. The feature page says exactly-once
processing is not built (`docs/features/blackboard.md:52`); that covers a re-queued claim, not an acked fact
returning. **The fix is not *retire what the snapshot lacks*** (rev 0.2): absence is not proof of an ack, and that
rule destroys an unacked fact in three cases. The primary keeps a bounded memory of acked ids and sends it with the
snapshot. **Size M–L, two PRs. State: buildable (D6a–D6d of the implementation plan).** **State now: delivered (PR A and B, #847), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §8 (2026-12-05).** *Not built:* a replication sequence on the wire (replaced by the probe's consecutive-mismatch rule, §14 of that file); ER6-F1's cost under a mixed post/ack load.

#### ER6-T · The tuple space's failover twin *(found by ER6's design, 2026-11-27; by reading, not reproduced)*

Three forms of ER6's flaw in `mycelium-tuple-space`: compaction drops `Ack` records (`store.rs:1409-1426`), so a
mirror that was away for an ack is never told; a transient primary's `state_chunk` is live `Put`s only
(`:789-833`); and a restarted mirror's index is unseeded (`lib.rs:338`), so a replicated `Ack` for a restored item
is not applied and a backfilled `Put` for a restored id is pushed twice. Its id fence is sound. **Size M. State:
reproduce first (D6e), then rank.** **State now: delivered (the fence half only, inside ER6's PR #847), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §8 (2026-12-05).** *Not built:* the rest of the row — the three forms above and a fourth, a lost ack with no restart — still to be reproduced before it is ranked (D6e).

#### ER7 · Keyed outputs do not share a slot *(R11-03; with R11-10)*

`dispatch_keyed` overwrites `keyed_entries[key]` and still increments depth
(`mycelium-tuple-space/src/store.rs:405`, `:431-438`): one output is lost and the depth leaks until restart. R11-10
rides with it: a direct hand-off is counted by the producer and again by the woken taker (`:252-255`, `:346`,
`:477`; `put_with_id` at `:615-618` the same), and the in-crate identity test never parks a successful taker. Two
more paths overwrite a keyed slot (rev 0.2): a lease-expiry requeue (`:678`) and WAL replay (`:201`); and the keyed
waiters have the same one-slot fault. The designed rule is a queue per key, for entries and for waiters.
**Size S–M. State: buildable (D7a of the implementation plan).** **State now: delivered (#845), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §9 (2026-12-05).**

#### ER8 · A live log subscription misses nothing it should deliver *(R8-01; with R8-09)*

`subscribe_log` advances an HLC-only cursor (`mycelium-core/src/kv_handle.rs:565-566`) while the scan orders by
`(hlc, key)`, so an append with an equal stamp, or a late remote append with a lower one, is skipped. The gateway's
SSE log route has the same cursor (`src/agent/http/overlay.rs:692`, `:701`). R8-09 rides with it: both loops await
only a change, so a disconnected client on a quiet stream leaves a task and a prefix watcher. The ticket's
criterion, *arrival order, exactly once*, cannot be met by an `(hlc, key)` cursor. **Size M. State: buildable (D10)** **State now: delivered (#839), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §10 (2026-12-05).** *Not built,* by decision D10b: an SSE `id`, a cap on the delivered set, evicting a closed sender.
(which contract the subscription promises).

#### ER9 · A governed group's `gcap/` follows its membership *(R10-01)*

The watcher excludes governed groups from both join and leave (`src/agent/emergent_groups.rs:209-210`, `:254`), the
governor writes only `grp/` (`membership_governor.rs:345`), and wiring reads only `gcap/` (`wiring.rs:135`). After
a drain and a join, dispatch selects the old, empty group and reports a send. Siblings in the same task: the
`requires` opacity tracking is skipped the same way, and electorate groups never project `provides`.
**Size M. State: buildable.** **State now: delivered (#841), released in v2.41.0; closed on evidence in [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §11 (2026-12-05).** *Not built:* the second PR (D9b), the readers' check of a `gcap/` contributor against `grp/`; ER9-F1's three other readers of "governed". The row's `capability-discovery.md` change was not made.

### Tier 2 · Medium: real defects, contained or with a narrow trigger

#### ER10 · Two registrations of one name do not withdraw each other *(R6-06, R10-03, R21 two editions, R22 MCP replacement)*

The persist task tombstones its key when cancelled, whoever else is writing it
(`mycelium-core/src/kv_persist.rs:133-143`). Callers: `advertise_capability`, `declare_requirement` and the group
form (`src/agent/capability_handle.rs:105`, `:289`, `:423`), the gateway's client advertisement
(`src/agent/http/caps.rs:139`), `advertise_persistent`, the prompt handle (`llm_handle.rs:89`), MCP tools
(`src/agent/mcp.rs:213-227`) and bridged MCP servers (`:538-550`). The guard belongs at the node — a per-name
generation or count — not at Layer I and not on a KV read. R21's variant also needs a `req/` key that tells two
filters apart, or a refusal at load as `[[activation]]` has (`src/capability_config.rs:1306`).
**Size M–L, two PRs. State: buildable; tier 1 by D3, after ER4 and ER5.** **State now: delivered (#849), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* a second ER10 PR (its follow-ups landed in E1 #855, E2 #857, ER11 #854 and ER13 #853); ER10-F2's remainder — `cap-group/{g}` across nodes, the `422` for two editions across unit files and doors, `wire-check` flagging two editions. Also: §14's compare-and-tombstone-by-HLC fix, rejected by design; the moment of replacement is a stated limit (a call may be served by the outgoing registration or by neither).

**ER10, closed on evidence (2026-12-05; PR #849, merged `9ea5a6d1`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

The row's text names the mechanism and its callers; #849's "The fix", "Compatibility" and "Not built" state the design built; §14 of `engineering-review-urgent-fixes.md` adds the "smallest fix" suggestion, the review round and ER10-F1/F2. Follow-ups that changed ER10's code: E1 #855 (ER10-F3, `a286088c`), E2 #857 (ER10-F1 gate half, `c7c0f760`), ER11 #854 (ER10-F1 WAL half, `31c3c76d`), ER13 #853 (ER10-F2's `declare.rs` order), #850 (the `schedule_replay` re-record ER10 forced).

| Promise | Delivered by |
|---|---|
| *The guard belongs at the node — a per-name generation or count — not at Layer I and not on a KV read.* | `mycelium-core/src/kv_persist.rs:98` `Registrations<V>`: per key, this node's live registrations, newest last; `register` `:133`, `update` `:143`, `holds` `:158`, `withdraw` `:169` → `Withdrawal::{NotHolder, Successor, Last}` `:116`. Node-local, no KV read; #849 does not touch `store.rs`/`apply_and_notify`. Deviation, stated in #849: a newest-last list rather than a generation or count (a count "cannot say which value the key should carry"). |
| §14 "smallest fix": `register_tool` keeps its write's HLC; `run_mcp_tool_task` tombstones at exit only if the key still carries that stamp. | *Not built, by design* — #849 rejects compare-and-tombstone by HLC: "it misses the drop order where the newest handle goes first". The `Registrations` table covers the same stem path (next row). |
| The key carries the newest registration's value; an older one stands by; withdrawing writes nothing under a newer one, the next newest's value at once if it held the key, a tombstone only when last. | `kv_persist.rs:320` `HeldKey::take_withdrawal` (maps `Withdrawal` to nothing / successor value / tombstone); `:342` `withdraw`, `:375` `Drop`. Tests `the_newest_holds_and_only_the_last_withdraws_the_key` (`kv_persist.rs:532`), `keys_are_independent` (`:552`). |
| Every decision is stamped under the table's lock, so LWW agrees with the table; apply, sign and send after release. | `kv_persist.rs:234-236` (`register_written` stamps in `then`), `:312` (`refresh`), `:326` (`take_withdrawal`); apply/WAL/send after: `:363` `apply_withdrawal`, `:342`, `:375`. Lock-order row 83 (`docs/wiki/dev/concurrency/lock-order.md:98`) states it. |
| `HeldKey` withdraws on `Drop`, including an aborted task or a future never polled; `run_kv_persist_task` is an eager `fn` that registers when called. | `kv_persist.rs:375` `impl Drop for HeldKey`; `:398` `run_kv_persist_task` calls `HeldKey::register` (`:208`) before returning the future. Test `a_refresher_dropped_unpolled_hands_the_key_back` (`src/agent/registration_tests.rs:144`): count 2 when built, 1 after the unpolled future drops. |
| A standby refresher writes nothing and runs no `on_tick`. | `kv_persist.rs:437-452` `persist_loop` (`held.holds()` gates `on_tick`; `held.refresh` returns `None` for a non-holder). |
| Caller: `advertise_capability` (R6-06's sibling, `cap/`). | `src/agent/capability_handle.rs:106` (in `advertise_capability`, `:69`) through `run_kv_persist_task`. Test `a_capability_advertised_twice_is_withdrawn_by_its_last_handle` (`registration_tests.rs:125`). |
| Caller: `declare_requirement` (R6-06). | `capability_handle.rs:302` (in `declare_requirement`, `:276`). Test `a_remaining_requirement_keeps_its_name_declared_until_it_drops` (`registration_tests.rs:49`); opacity: `a_remaining_requirement_stays_opaque_until_it_drops` (`:82`). |
| Caller: the group form (`cap-group/`). | `capability_handle.rs:456` (in `define_capability_group`, `:432`). No dedicated test found; covered only through the shared `run_kv_persist_task`. Within one node only (ER10-F2, below). |
| Caller: the gateway's client advertisement. | `src/agent/http/caps.rs:139` (`run_kv_persist_task`). No dedicated test of two registrations through this door found. |
| Caller: `advertise_persistent` (`svc/`). | `mycelium-core/src/mesh_handle.rs:244` (in `advertise_persistent`, `:220`). No dedicated test found; shared mechanism. |
| Caller: the prompt handle (R10-03) — the backend follows its registrations; the `Arc::ptr_eq` removal is gone. | `src/agent/llm_handle.rs:62` registers in `TaskCtx::llm_skill_holders` (`src/agent/mod.rs:1009`); `:93` withdraws via `Withdrawal` (successor's backend re-inserted, last removes). Tests `a_replacement_prompt_skill_survives_the_older_registrations_drop` (`registration_tests.rs:274`), `dropping_the_newest_prompt_registration_restores_the_older_backend` (`:304`). |
| Caller: native MCP tools (R22); only the newest registration's loop serves the name. | `src/agent/mcp_handle.rs:167` `HeldKey::register_written` in `register_tool` (`:142`); `src/agent/mcp.rs:163` skips a request unless `held.holds()`. Tests `a_replacement_mcp_tool_survives_the_older_ones_retirement` (`registration_tests.rs:193`), `dropping_the_replacement_restores_the_original_tool` (`:221`). |
| Caller: bridged MCP servers. | `mcp_handle.rs:267` (`register_written` per tool in `connect_mcp_server`, `:194`); `mcp.rs:485` serves only a name whose `HeldKey` holds. No dedicated two-registration test of a bridged tool found. |
| §14: ER5-F1's stem path — a late install's retirement no longer tombstones the new stem's `tools/{name}/{node}`. | Test `a_second_install_of_a_tool_survives_the_first_ones_retirement` (`mycelium-wasm-host/src/runtime.rs:1368`); `a_late_install_retiring_leaves_the_live_tool_discoverable` (`registration_tests.rs:242`). |
| The opacity watcher tracks the newest live entry per key (the filter the `req/` record carries) and keeps tracking a live one when another of the name drops. | `src/agent/capability_ops.rs:529` `adopt_newest`; `:593` successor hand-over in the scan of `run_consolidated_opacity_watcher` (`:506`). Test `opacity_follows_the_filter_the_record_carries` (`registration_tests.rs:335`). |
| A write refused for size registers nothing, so the old registration keeps serving (review round 1). | `kv_persist.rs:227-231` (id 0, `withdrawn: true`). Test `an_unwritable_replacement_does_not_take_the_name` (`registration_tests.rs:367`). |
| R21: *a `req/` key that tells two filters apart, or a refusal at load as `[[activation]]` has.* | Refusal chosen: `src/capability_config.rs:1186` `requirement_filters_conflict`; refused at `mycelium-wasm-host/src/stem.rs:313` (`Stem::start`) and `src/agent/http/caps.rs:259` (422 `requirement declared twice`). Deviation, stated in #849: refused at the declaring doors, **not at load** — the loader and `wire-check` still read the file. Tests `two_editions_of_one_requirement_are_named_for_the_declaring_doors` (`capability_config.rs:1783`), `two_editions_of_one_requirement_are_refused_by_a_stem` (`stem.rs:1113`), the 422 in `test_gateway_units_declare_one_handle_for_a_whole_unit` (`src/agent/http/http_tests.rs:416`, asserts at `:470-479`). Opacity for R21's newest-filter case: row above. |
| Nothing added to `apply_and_notify`; a peer's write to the key is not looked at. | #849's diff has no change to `mycelium-core/src/store.rs`; `kv_persist.rs:91-92` doc. |
| **Two PRs** (row size line). | *Not built as a second ER10 PR.* #849 is the only ER10 PR. The follow-ups were carried elsewhere: ER10-F1 gate half by E2 #857 (`register_written`, `kv_persist.rs:226-256`, inside `soft_state_gate.write`; test `an_mcp_tool_registered_after_the_gate_closes_writes_nothing`, `registration_tests.rs:389`); ER10-F1 WAL half by ER11 #854 (`kv_persist.rs:363` `apply_withdrawal` appends a successor or tombstone to the WAL; test `a_tools_withdrawals_reach_the_wal`, `src/agent/mcp.rs:1066`); ER10-F3 by E1 #855 (`capability_config.rs:1208` `serve_settings_conflict`, `stem.rs:318`; tests `two_serve_sections_of_one_name_with_different_settings_are_named`, `two_serve_sections_of_one_name_with_different_settings_are_refused_by_a_stem` at `stem.rs:1135`); ER10-F2's `declare.rs` order by ER13 #853; ER10-F2's `gcap/` by E2 (ER9-F2, `src/agent/emergent_groups.rs:401-404`). |
| ER10-F2 remainder: `cap-group/{g}` across nodes; the two-editions 422 across unit files and doors; `wire-check` flagging two editions. | *Not built* (stated in #849 and #857's "Not built"; `docs/guide/deprecations.md` §137 "What did not change"; `docs/reference/unit-file.md:108-114`). |
| The moment of replacement: a call may be served by the outgoing registration or by neither. | *Not built*, a stated limit: `docs/features/mcp-tools.md:59-61`; §137. |
| Review: 8×200 register/drop stress test, 12-way opacity churn, shutdown at 20 ms refresh. | Reviewer's probes, not committed: no such test in `registration_tests.rs` or `kv_persist.rs` at main. |
| Documents: feature pages `capability-discovery`, `mcp-tools`, `llm-prompt-skills`, `declare`, `stem`, `unit-files-and-wire-check`. | `docs/features/capability-discovery.md:51`, `mcp-tools.md:32-35`, `llm-prompt-skills.md:24-29`, `declare.md:78-80`, `stem.md:109-112`, `unit-files-and-wire-check.md:76-78`. Registry unchanged (no new ids), as #849 states. |
| Documents: `docs/reference/unit-file.md`; the `semantic_coordination/agent-b.toml` comment. | `docs/reference/unit-file.md:108`; `examples/units/semantic_coordination/agent-b.toml:4-5`. |
| Documents: lock-order rows 21, 22, 83; `runtime-invariants.md`; wiki log. | `lock-order.md:36` (row 21), `:37` (row 22), `:98` (row 83); `docs/wiki/dev/architecture/runtime-invariants.md:569` "A handle withdraws only its own registration of a name"; `docs/wiki/dev/.log/2026-11-28-er10-two-registrations.md`. |
| Compatibility: `deprecations.md` §137; `CoreCtx` gains `soft_state_holders`; `run_kv_persist_task` registers when called; new public `Registrations`, `HeldKey`, `Withdrawal`. | `docs/guide/deprecations.md:91` (table row) and `:6223` (§137); `mycelium-core/src/context.rs:247`; `kv_persist.rs:398`, `:98`, `:198`, `:116`. CHANGELOG 2.41.0 entry `CHANGELOG.md:1593-1606` (the entry beginning "Two registrations of one name on a node no longer withdraw each other"). |
| §14: `schedule_replay` broken by ER10's earlier first tick, re-recorded in the open. | #850 (`fix-schedule-replay-er10`, merge `83c74919`). |

#### ER11 · The agent's own records go to the WAL *(R7-03; with R12-03, R8-04)*

`tombstone` applies and gossips and never hands the delete to the WAL (`src/agent/mailbox.rs:183-195`), so an
acked message returns after an abrupt restart, against the *apply, then WAL* invariant. The state machine's state,
counter and policy writers have the same shape (`state_machine.rs:744`, `:799`, `:820`; `write_owned_kv` at
`:959-963` does append). About forty non-test sites in `src/` apply and gossip with no WAL call, many of them soft
state by design, so the row starts with the enumeration (rule 1) and says which are meant. R8-04 rides with it: a
policy whose map keys cannot be serialised is silently not published (`:823`). **Size M. State: buildable.** **State now: delivered (tier 2 bucket A, #854; ER10-F1's gate half in E2 #857), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* F1's peer path; F2 (by decision); the state key read back after a restart (the field starts `Idle`); §9's check of `state_machine.rs`'s doc line, which still calls the key durable. A requirement mark is not refreshed by its watcher, so peers age it out after twice the health-check interval (pre-existing, stated in #854).

**ER11, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; follow-ups E2 PR #857, merged `9eba8464`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The row starts with the enumeration (rule 1) and says which are meant* (the "about forty" apply-and-gossip sites) | The enumeration is in `docs/wiki/dev/.log/2026-11-28-er11-own-records-wal.md` (and commit `31c3c76d`): grep `apply_and_notify\(_reporting\)\?(` with no WAL call within twelve lines, 20 sites in `src/`, 9 in `mycelium-core/src/`; the plan's "forty" also counted the 25 `local_kv_wire_msg`/`make_kv_wire_msg` sites, each inside one of those functions. Each site is classed *should persist* (WAL'd), *soft state* (left, with reason) or *not a gap*. Only in a `.log/` entry; no wiki page carries the table. |
| *R7-03: `tombstone` applies and gossips and never hands the delete to the WAL* (`mailbox.rs:183-195`) | Delivered earlier by ER1 (PR #840, commit `54d89f01`), not redone here: `src/agent/mailbox.rs:226` `tombstone`, `append_try` at `:232`; test `a_consumed_event_does_not_return_after_an_abrupt_exit` (`src/agent/mailbox.rs:774`). |
| *The state machine's state, counter and policy writers have the same shape* (R12-03: a completed task's state reverts after an abrupt restart) | `src/agent/state_machine.rs:778` `write_own` (apply, `append_try` at `:784-785`, then gossip), called by `write_kv_and_signal` (`:796`), `write_counter_kv` (`:836`) and `write_policy_kv` (`:847`). Test `the_state_machines_records_survive_an_abrupt_exit` (`state_machine.rs:1278`): after a copied-disk restart the state, both counters and the policy replay. At main `write_own` also returns early on a store refusal (`:781`), added later by ER43. |
| *R8-04: a policy whose map keys cannot be serialised is silently not published* | `state_machine.rs:97` `mod state_timeout_keys` (each key written as `ExecutionState::to_kv_str`, read back by `from_kv_str`), applied by `#[serde(with = "state_timeout_keys")]` at `:141`; an encode failure that remains is logged at `:852` (`tracing::warn!`, key and error) and the previous value is kept. Test `a_policy_with_a_timeout_on_a_data_state_is_published_and_reads_back` (`state_machine.rs:1251`): `Invoking`, `Custom` and `Planning` keys publish and round-trip, deny list included; a unit state's key is spelt as before. |
| Enumeration's other *should persist* sites: the gateway's overlay doors (`overlay/log/append`, `overlay/log/compact`, `overlay/consistent/set`) | `src/agent/http/overlay.rs:553` `write_and_persist` (apply, `append_try`, gossip), called at `:251` (`gw_overlay_consistent_set`, `:220`), `:594` (`gw_overlay_log_append`, `:572`) and `:647` (`gw_overlay_log_compact`, `:635`). Test `the_log_doors_writes_survive_an_abrupt_exit` (`src/agent/http/log_read_tests.rs:460`) covers append and compact. **The consistent-set door has no test of its WAL hand-off**; it shares `write_and_persist`. |
| Enumeration's other *should persist* site: a registration's withdrawal (`HeldKey::withdraw` / `Drop`, a successor's value or the tombstone; ER10-F1's WAL half) | `mycelium-core/src/kv_persist.rs:363` `apply_withdrawal` (apply, then `append_try` at `:369-370`), called by `withdraw` (`:342`, `:346`) and `Drop` (`:375`, `:380`). Test `a_tools_withdrawals_reach_the_wal` (`src/agent/mcp.rs:1066`). |
| ER10-F1's gate half, *ships from E2; bucket A drops its copy* (urgent plan §14) | Delivered by E2 (#857, commit `c7c0f760`): `HeldKey::register_written` (`kv_persist.rs:226`) writes inside `ctx.soft_state_gate.write` (`:233`). Not in #854's diff, as decided. |
| The sites classed soft state are left, by design (opacity marks, `gcap/` re-asserts, emergent `grp/`, the persist loop's tick) | Stated in the enumeration and on `docs/features/persistence.md:54-57` (*Soft state refreshed on a timer and aged at read … is not appended by design*). `HeldKey::reassert` and `clear` say they write nothing to the WAL (`kv_persist.rs:274-275`, `:293-294`; E2's doc lines). |
| Bucket A's **F1** (urgent plan §14): *a node clears its own opacity marks at start and its watcher re-derives them — it states only what it observes now (another node's marks are never touched)* | `src/agent/opacity.rs:243` `clear_own_replayed_marks` (tombstones every live `sys/load/{self}/…`), called at `src/agent/lifecycle.rs:598` after replay and before the startup snapshot (inside the `[persistence]` branch). Test `a_restarted_node_does_not_inherit_its_own_opacity_marks` (`opacity.rs:750`), control: another node's mark survives. The requirement watcher reconciles every pass, `match (want, live)` at `src/agent/capability_ops.rs:620`, woken by changes under `sys/load/{self}/req/` (`:522`); test `a_requirement_declared_before_start_keeps_its_mark` (`opacity.rs:717`). **Re-derivation by the opacity governor and by group requirements after the clear: *unverified*** — no test restarts either; the claim rests on their writers deriving from current observation. |
| F1's peer path (a mark no watcher on this node holds, repaired back by anti-entropy) | ***Not built*** (stated in #854 and on `docs/features/opacity.md:53-56`): needs one reconciler over every own-mark writer. |
| F3 (found by the enumeration; the snapshot carried its own raised `sys/load/{self}/persistence`) | `mycelium-core/src/persistence.rs:1860` (`snapshot_body` filters `own_mark` out of the scan). Test `a_snapshot_does_not_carry_its_own_raised_mark` (`persistence.rs:3235`). |
| F2 (a stale emergent `grp/{g}/{self}` can replay) | ***Not built*** by decision (bounded waste: admission is local); recorded in the `…-er11-findings-fixed.md` log only. |
| Standing requirement (§4): *a row that changes what an ack means changes a `floor_*` pin in the open (ER11, …)* | No pin moved for ER11: the writers it changed return no receipt (`write_own`, `write_and_persist`, `apply_withdrawal` return `()`/`bool`), and the rung given is the buffered one (`append_try`) that every ordinary write gives. Neither the PR nor `CHANGELOG.md` says so explicitly; it is a reading, not a stated decision. |
| §9: *R27's agent-lifecycle ticket is fixed by ER11 — check its `state_machine.rs` doc line no longer calls the state key "durable"* | ***Not done.*** `src/agent/state_machine.rs:298-299` at main still reads *"The KV key `agent/{node}/state` is the durable, mesh-visible copy; this field is always in sync with it after a successful `transition`."* #854 did not touch it (the line dates from `b0728e1f`). The key reaches the WAL at the buffered rung only, and after a restart the field starts at `Idle` (`:260`) while the key holds the pre-crash state (#854's own *Not built*), so both halves overstate. |
| A requirement mark's refresh | ***Not built*** (pre-existing, stated in #854): a requirement mark is not refreshed by its watcher, so peers age it out after twice the health-check interval. |
| Restart behaviour of the state key (R12-03, the mirror record) | ***Not built*** (stated in #854): a restarted node advertises its pre-crash `agent/{id}/state` until its machine next writes. |
| Documents (rule 5) | `docs/features/persistence.md:54-64` (what reaches the WAL, F3, F1), `docs/features/log-overlay.md:56-58`, `docs/features/mcp-tools.md:61`, `docs/features/opacity.md:48-56` (F1 and its *Not built*). |
| Compatibility | `docs/guide/deprecations.md` §151 (`:6625`); `CHANGELOG.md` 2.41.0 at `:1417-1428` (ER11), `:1376` (F1), `:1385` (F3), index line `:156`. No signature change. |

#### ER12 · The WASM-host gateway's publish answer names its rung *(R15-01)*

`gateway.rs:94-95` reports `kv.set`'s `false` as *not written*; `false` includes *applied locally, queue full*
(`mycelium-core/src/kv_handle.rs:64-73`). Use the receipt path the core gateway's KV route uses
(`src/agent/http/kv.rs:84-97`). **Size S. State: buildable.** **State now: delivered (tier 2 bucket C, #852; the full-store answer changed to `507 store_full` by ER43, #863), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built as worded:* §4's `floor_*` pin — no `floor_*` test covers this route and none moved; the route's own tests pin its answers.

**ER12, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *`gateway.rs:94-95` reports `kv.set`'s `false` as not written*: stop reading the bool | `mycelium-wasm-host/src/gateway.rs:69` `gw_publish` no longer calls `kv.set`; the write is `set_with_receipt` at `:101`. |
| *Use the receipt path the core gateway's KV route uses (`src/agent/http/kv.rs:84-97`)* | `gateway.rs:99-101`: `OperationId::generate` + `KvHandle::set_with_receipt`, as `POST /gateway/kv`. |
| The answer names the rung the write reached, and nothing above it (row title; PR) | `gateway.rs:120-133`: a `200` carries `operation_id`, `application` (`applied`/`already_current`), `local_durability` (+ `local_durability_error`) and `queued_for_gossip`. Test `an_applied_line_is_answered_with_its_receipt_not_as_unwritten` (`gateway.rs:154`): three applied writes on a stopped node answer `200` with `queued_for_gossip: false`; seen failing first (`503 not written`), plant made deterministic in `31d5fc70`. |
| Added in review round 1: a line a newer value holds is `409 superseded`, not `503` | `gateway.rs:111-113`; test `a_line_a_newer_value_holds_is_answered_superseded` (`gateway.rs:189`), seen failing first. |
| PR: `503 not written` kept for a write rejected before anything was applied, or the store at its entry cap | Partly superseded at main. Rejected before apply: `gateway.rs:105` (`503 not written`). The store at its cap is **`507 store_full`** since ER43 (bucket K, #863): `gateway.rs:104` (`ReceiptError::StoreFull`) and `:115-117` (`LocalApplication::Refused`); test `a_line_the_full_store_refuses_is_answered_store_full` (`gateway.rs:212`). |
| A row that changes what an ack means changes a `floor_*` pin in the open (§4 standing requirement; ER12 named) | *Not built as worded.* No `floor_*` test covers this route (`git grep "fn floor_"` finds only `src/lib_tests.rs` and `mycelium-reason/src/classify.rs`); none changed. The route's new answer is pinned by the three tests above instead. The PR does not state the deviation. |
| SDKs (rule 5, review round 2): document the receipt and the new refusals | `mycelium-ts/src/artifacts.ts:12-35` (`PublishReceipt` fields, optional since `6576cf41`); `mycelium-py/src/mycelium/artifacts.py:10-21`, `:86-87`. Tests (stubbed): `mycelium-ts/tests/artifacts.test.ts:35-59`, `mycelium-py/tests/test_artifacts.py:81`. Neither names `507 store_full` (see Findings). |
| Documents: feature page | `docs/features/artifact-library.md:33-39` (receipt, `503`, `409 superseded`); its `503`-for-the-cap clause is stale at main (Findings). |
| Compatibility: `deprecations.md` §141 | `docs/guide/deprecations.md:95` (table) and `:6371` (§141, *Check:* the first test). §141's cap clause is superseded by §175 (`:7322-7323`). |
| CHANGELOG | `CHANGELOG.md:1320` (ER12 entry); `:1133` (ER43 entry, which extends it). |
| Wiki ingest | `docs/wiki/dev/.log/2026-11-28-er12-publish-receipt.md`. |

#### ER13 · The declare watcher keeps track of what it declared *(R10-02, R10-05; with R10-12)*

A PUT error returns before the skill is recorded, a DELETE's result is discarded, and `seen` is set regardless
(`src/declare.rs:256-273`); a 5xx is classed `Rejected` and never retried (`:63`, `:239-241`). Worse paths the
tickets miss: an edit deletes the old handle first, so a 5xx on the new declare leaves a healthy unit undeclared;
`Watch::retract` handles units only, so Ctrl-C leaves every template; and a restarted watch does not know what its
predecessor declared. R10-12 rides with it (the `{{ input }}` warning, `:259`). **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* a restarted watch knowing what its predecessor declared. Also *not built* (stated in #853): the first tick still exits 1 on a transient failure; no backoff while a DELETE keeps failing; a unit declare answered `504` that did land has no recorded handle (pre-existing).

**ER13, closed on evidence (2026-12-05; PR #853, merged `8fb854b4`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| R10-02: *a PUT error returns before the skill is recorded* | `src/declare.rs:362-373` (in `Watch::tick`, `:250`): a skill PUT that succeeds is recorded in `skills` (`:117`) whatever the rest of the tick does; a failure is collected in `pending`, not returned early. Test `a_skill_written_in_a_failed_tick_is_still_tracked` (`src/declare.rs`, `llm` feature). |
| R10-02: *a DELETE's result is discarded* | `declare.rs:376-385`: a template is removed from `skills` only on a confirmed DELETE; a failure goes to `pending`. Test `a_skill_delete_the_gateway_fails_is_retried`. |
| R10-02: *`seen` is set regardless* | `declare.rs:389-395`: with anything pending the tick returns `Err` before `self.seen = now`, so the next tick retries with no file changed. Covered by the two tests above. Deviation by design: a unit handle whose retraction failed does not hold the tree unseen; it goes to `retiring` (`:122`) and is retried every tick by `retry_retiring` (`:180`) (review round 2). Test `a_persistent_delete_failure_does_not_churn`. |
| R10-05: *a 5xx is classed `Rejected` and never retried* | `GatewayError::is_transient` (`declare.rs:80`: 5xx, 408, 429); `:332` returns `Err` for it, nothing marked seen. Test `a_5xx_on_a_unit_declare_is_retried_at_the_next_tick`. |
| *An edit deletes the old handle first, so a 5xx on the new declare leaves a healthy unit undeclared* | `declare.rs:313-321`: declare first, then `retire_handle` the previous handle (safe since ER10). Test `an_edit_the_gateway_fails_leaves_the_previous_declaration_standing`. |
| *`Watch::retract` handles units only, so Ctrl-C leaves every template* | `Watch::retract` (`declare.rs:438`) deletes every recorded template (`:454-460`) and the `retiring` handles (`:448`); `Retraction` gains `skills_deleted`, `skills_failed` (`:478-480`); `run_with` exits 1 unless `all_confirmed` (`:662`, `:465`). Test `retract_deletes_the_skill_templates_too`; JSON shape in `every_event_has_a_json_line_and_the_text_is_unchanged` and the goldens `tests/fixtures/cli/declare-watch-retracted.json`, `declare-watch-retract-failed.json` (read by `tests/cli_json.rs:386`, `:496`). |
| *A restarted watch does not know what its predecessor declared* | ***Not built.*** Stated in the PR's *Not built*, the module doc (`declare.rs:15-19`), §147 *The limit* and `docs/features/declare.md`: the predecessor's units lapse with their lease (or at node restart when declared once); a template whose file was removed while no watch ran stays at the gateway. |
| R10-12: *the `{{ input }}` warning* (`:259`) | `placeholder_warning` (`declare.rs:87`) trims the placeholder name as `render_template` does, and words the context-variables-only case separately; called at `:357`. Test `the_placeholder_warning_reads_the_template_as_the_renderer_does`. |
| Review round 1: a refused unit does not hold back the rest of the tree | `declare.rs:335-338` records the first rejection and continues; `Tick::Rejected` is returned only after the rest (`:396-397`). Test `a_rejected_unit_does_not_hold_back_the_rest_of_the_tree`. |
| Review round 1: a failed retraction of a gone or superseded handle is kept and retried; 404 counts as done | `retire_handle` (`declare.rs:216`), `retiring` (`:122`), `retry_retiring` (`:180`, run at the top of every tick, `:257`). Tests `a_gone_units_failed_retraction_is_tried_again`, `a_persistent_delete_failure_does_not_churn`. |
| Review round 1: a heartbeat forgets a handle only on a 404 | `Watch::heartbeat` (`declare.rs:406`; 404 at `:417`, any other failure kept). Tests `a_503_heartbeat_keeps_the_live_handle`; the 404 path `a_lost_handle_is_declared_again_at_the_next_tick` (`:811`). |
| Review round 1: `Tick::Rejected` carries `not_enforced` and `warnings` | `declare.rs:61`, filled at `:397`; JSON at `:531`. The event's key set is pinned by `every_event_has_a_json_line_and_the_text_is_unchanged` (empty vectors only). That a rejected tick carries the tick's actual values is by reading: no test asserts non-empty values. |
| Review round 1: a skill PUT answered 502/504 is recorded as possibly landed | `declare.rs:367-371`. ***Unverified by test:*** no test exercises a 502 or 504 (grep for `502`/`504` in the tests finds none). |
| Compatibility | `deprecations.md` §147 (table row `:101`, which states the source break for a pattern naming every field of `declare::Tick::Rejected`; entry `:6500`); CHANGELOG 2.41.0 `:1249`. Stated *not built* (PR body): the first tick still exits 1 on a transient failure (`declare.rs:648`); no backoff while a DELETE keeps failing; a unit declare answered 504 that did land has no recorded handle (pre-existing). |
| Documents (rule 5) | `docs/features/declare.md` (behaviour, the limit, the new tests), `docs/reference/cli-json.md:105-122`, `docs/guide/00-concepts.md` (declaration-watch row). They agree with the code. |

#### ER14 · Provider ranking is a total order *(R10-11; with R7-07)*

`cmp_optional_capvalues` maps *incomparable* to `Equal` (`src/agent/wiring.rs:205-223`), against the type's doc
that such values sort to the end (`src/capability.rs:57-60`), and `Integer` against `Float` is incomparable
(`:324`). R7-07 rides with it: `Ne` matches across types (`:340`), against "type-cross constraints always fail".
**Size S–M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* a constraint still treats `Integer` and `Float` as different types; only the ranking compares them by value (§146).

**ER14, closed on evidence (2026-12-05; PR #853, merged `8fb854b4`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *`cmp_optional_capvalues` maps incomparable to `Equal`* (R10-11): the ranking becomes a total order | `src/agent/wiring.rs:262` `cmp_optional_capvalues` now calls `rank_cmp` (`:242`), which orders by `rank_class` (`:202`) then `cmp_within_class` (`:229`); no pair reads as `Equal` unless it is a tie. Test `the_ranking_comparator_is_a_total_order_on_a_wide_mix` (`src/agent/wiring.rs:573`) checks antisymmetry and transitivity over a 14-value mix in both directions. |
| Keep the type's doc: *such values sort to the end* (`src/capability.rs:57-60`) | NaN is its own class after every comparable value, a missing attribute after that (`wiring.rs:202-211`, `:269-271`). Test `a_nan_sorts_after_every_comparable_value_in_either_order` (`wiring.rs:549`). The doc on `CapRanking` (`src/capability.rs:57-65`) is rewritten to the total order. |
| *`Integer` against `Float` is incomparable* (`:324`): the wider case | `cmp_int_float` (`wiring.rs:214`) compares an `i64` with an `f64` exactly, not through a cast. Tests `an_integer_and_a_float_rank_by_value` (`:538`, includes 2^53+1 against the float 2^53) and `the_ranking_order_holds_at_the_numeric_extremes` (`:649`, review round 1: ±0, NaN of either sign, subnormals, 2^53±1, i64::MIN/MAX against ±2^63, ±inf). |
| Values of other types rank in a fixed order (design note in the commit) | `rank_class`: numbers, versions, text, booleans, NaN; the direction reverses within a class only (`wiring.rs:242-252`). Test `mixed_types_rank_by_a_fixed_type_order_and_missing_is_last` (`:557`). |
| Every reader of the comparator (commit's enumeration: `rank_node_matches`, `wiring_snapshot`'s sort, the per-group `better_value`) | `rank_node_matches` (`wiring.rs:175`) sorts by `cmp_optional_capvalues`; `better_value` (`:187`) uses `rank_cmp`, called from the group scan at `:151`. Test `a_group_s_best_value_is_not_held_by_a_nan` (`:636`). |
| §7's open question: *whether `sort_by` panics on R10-11's comparator* | Answered by test `a_large_mixed_ranking_comes_back_sorted` (`wiring.rs:609`): 400 mixed values, both directions, no panic, sorted; on the old comparator it failed on order, not on a panic (commit `662bea73`). |
| R7-07: *`Ne` matches across types* (`:340`), against "type-cross constraints always fail" | `src/capability.rs:348-349`, `CapConstraint::matches`: `Ne` requires the same variant. Test `a_ne_across_types_fails_like_every_type_cross_constraint` (`src/capability.rs:702`), including the `CapFilter` door. |
| Rule catalogue | `cap.match` is revision 4 (`src/rules.rs:66`, summary at `:73`); `docs/reference/rule-catalogue.md:12` and `.json` (`"revision": 4`) agree. |
| Compatibility | `docs/guide/deprecations.md` §146 (table row `:100`, entry `:6468`); CHANGELOG 2.41.0 `:1261`. Stated *not built*: a constraint still treats `Integer` and `Float` as different types; only the ranking compares them by value (§146, PR body). |
| Documents (rule 5) | `docs/features/capability-discovery.md` gains a **Ranking** bullet citing both tests; `docs/reference/unit-file.md` `attrs`/`ranking` rows. Both agree with the code. |

#### ER15 · A standing watch learns of an expiry *(R10-07)*

The watch loops wake only on a key change (`src/agent/capability_handle.rs:214-216`, `:488-492`) and expiry is a
judgement made at read, so a watcher hears of it only when another provider writes. The feature page says the
watch discards stale advertisements (`docs/features/capability-discovery.md:8-9`). The fix needs a timer, through
`sim_seam`. **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* `max_age` in `watch_capabilities`, `watch_wiring`, `watch_demand` and a group's `requires` (moved to ER35, R10-04, by #853).

**ER15, closed on evidence (2026-12-05; PR #853, merged `8fb854b4`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The watch loops wake only on a key change* (`capability_handle.rs:214-216`, `:488-492`): each loop also wakes when an entry it reads changes freshness | `watch_capabilities` (`src/agent/capability_handle.rs:194`, timer `:238`), `watch_requirement` (`:330`, `:371`), `watch_wiring` (`:508`, `:536`), `watch_demand` (`:598`, `:633`); each recomputes `wake_at` after every re-read (`:265`, `:387`, `:555`, `:650`). Boundary: `freshness_change_ms` (`src/agent/capability_ops.rs:114`) and `next_freshness_change_ms` (`:137`). Test `a_quiet_replica_publishes_provider_expiry_to_existing_watchers` (`src/agent/watch_expiry_tests.rs:48`): all four watches report the expiry with nothing written. |
| A refresh moves the boundary (nothing reported for a provider that keeps refreshing) | Same recompute. Test `a_refresh_moves_the_expiry_boundary_and_a_quiet_one_expires` (`watch_expiry_tests.rs:83`), covering `watch_demand`'s `req/` side too. |
| The boundary agrees with `is_fresh`, including an entry stamped ahead | Tests `the_freshness_boundary_agrees_with_is_fresh` (`:130`) and `the_freshness_boundary_agrees_with_is_fresh_on_a_grid` (`:228`). The future-stamp case is pinned at the helper only, not end to end. |
| *The fix needs a timer, through `sim_seam`* (and §4's standing requirement) | Every wake is `mycelium_core::sim_seam::sleep_ms` on streams `capabilities/`, `requirement/`, `wiring/`, `demand/watch-expiry`, `requirement/opacity-expiry` (`capability_ops.rs:583`), `group/requires-expiry` (`emergent_groups.rs:523`); `now_ms` is `sim_seam::wall_now_ms` (`capability_ops.rs:643-645`). Bounded 10 ms to one day by `expiry_sleep_ms` (`:166`), pinned in `the_freshness_boundary_agrees_with_is_fresh`. The PR's gates name `check-sim-seams.sh` OK; no new baseline entry. |
| A timer wake publishes only a change | `send_if_modified` on a timer wake (`capability_handle.rs:384`, `:553`, `:648`); `watch_capabilities` emits a diff. The *no further event* assertion in `a_quiet_replica_publishes_provider_expiry_to_existing_watchers`. |
| Review round 1: the wake also comes at the filter's `max_age` where the loop applies it | `max_age_change_ms` (`capability_ops.rs:127`); passed by `watch_requirement` (`capability_handle.rs:351-353`) and the requirement opacity watcher (`capability_ops.rs:568-573`). Tests `a_requirement_watch_follows_its_filters_max_age` (`:197`), `a_requirements_opacity_follows_its_filters_max_age` (`:213`). `watch_capabilities`, `watch_wiring`, `watch_demand` and a group's `requires` do not apply `max_age` at all; stated as ER35 (R10-04) in the PR's *Not built*. |
| Sibling (found in the PR): a requirement's and a group's opacity turn opaque when the last provider expires | `run_consolidated_opacity_watcher` (`capability_ops.rs:506`, wake `:568-583`); the group requirement loop (`emergent_groups.rs:499-548`). Tests `a_requirements_opacity_follows_its_last_providers_expiry` (`:155`), `a_groups_requirement_opacity_follows_its_providers_expiry` (`:171`). |
| The feature page's claim (`capability-discovery.md:8-9`) becomes true | `docs/features/capability-discovery.md` lines 7-10 (the watch discards a stale advertisement) now hold; the new ER15 bullet cites the tests. |
| Compatibility | `deprecations.md` §148 (table row `:102`, entry `:6545`); CHANGELOG 2.41.0 `:1239`. `RequirementStatus` gains `PartialEq` (`src/capability.rs:180`). |
| Lock-order table | No `Mutex`/`RwLock` added (grep of the PR's diff). |

#### ER16 · A prefix scan sees every key under its prefix *(R8-02)*

A slash-less prefix that equals a first segment reads only that bucket (`mycelium-core/src/store.rs:927-939`).
Internal callers pass slash-terminated prefixes; application callers and `GET /gateway/kv/keys` do not have to.
**Size S. State: buildable.** **State now: delivered (tier 2 bucket A, #854), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER16, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *A slash-less prefix that equals a first segment reads only that bucket* (`store.rs:927-939`): a prefix scan sees every key under its prefix | `mycelium-core/src/store.rs:264` `indexed_segment` (`Some(first segment)` only when the prefix has a `/`, else `None`); `scan_kv_prefix_unordered` (`:1150`, `:1153`) reads the bucket only for `Some`, otherwise walks the store. Test `a_slashless_prefix_scan_sees_every_key_under_it` (`store.rs:1245`): `"grp"` sees `grp`, `grp/a`, `grpx/b`, `grpz`; `"grp/"`, `""` and `"/"` controls. |
| *Application callers and `GET /gateway/kv/keys` do not have to* pass a slash-terminated prefix | The door goes through `scan_kv_prefix`. Test `kv_keys_with_a_slashless_prefix_lists_every_key_under_it` (`src/agent/http/kv_read_tests.rs:196`): `prefix=orders` lists `orders`, `orders/42`, `ordersx/1`. |
| Enumeration (rule 1): every reader of the prefix index | Stated in `…-er16-slashless-prefix-scan.md` (`grep -rn "prefix_index" src mycelium-core/src`). Re-grepped at main: the second caller-prefix scan, `src/agent/capability_ops.rs:229` `scan_prefix_kv_with_ts_unordered`, uses `indexed_segment` (`:233`) — fixed, no direct test; the remaining readers use constant `/`-bearing prefixes (`src/agent/opacity.rs:189`, `:277`, `:302` on `sys/load/`; `src/agent/tasks.rs:407` on `grp/`; `mycelium-core/src/mesh_handle.rs:345` on `sys/quorum/`) and are correct. |
| Documents (rule 5) | `docs/features/gossip-kv.md:65-68` (a slash-less or empty prefix is a store scan, O(store)). |
| Compatibility | `CHANGELOG.md` 2.41.0 `:1438`. **No `deprecations.md` entry** (the bucket's §150–§155 skip ER16); the result set of a slash-less prefix grows, which is a behaviour change the CHANGELOG states but the deprecations file does not. |

#### ER17 · An identical tombstone is not a new change *(R8-06)*

`lww_wins` is true for an equal-stamp tombstone, an identical one included (`store.rs:591-595`), and anti-entropy
re-sends a divergent bucket's tombstones (`connection.rs:771-782`), so held tombstones wake prefix watchers every
round. The fix stays in the LWW comparison and changes an ack's meaning. **Size S–M. State: buildable.** **State now: delivered (tier 2 bucket A, #854), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER17, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *`lww_wins` is true for an equal-stamp tombstone, an identical one included* (`store.rs:591-595`); *the fix stays in the LWW comparison* | `mycelium-core/src/store.rs:614` `lww_wins`: at equal stamps an incoming tombstone wins only over live data (`if incoming_tombstone { return curr.data.is_some(); }`, `:618`). The loser is classed `AlreadyCurrent` by the existing `lost_to_newer` (`:942`) and returns before any count, hash, roster or notify work (`:951-952`). |
| Anti-entropy's re-send of held tombstones no longer wakes prefix watchers every round (`connection.rs:771-782`) | Test `an_identical_tombstone_is_already_current_and_wakes_no_watcher` (`store.rs:1269`): the identical tombstone is `AlreadyCurrent` and `has_changed()` stays false; controls: equal-stamp tombstone over live data `Applied`, equal-stamp data over the tombstone `Superseded`, newer tombstone `Applied`, and `lww_wins` itself (`:1291`). The re-send itself is unchanged (not in scope). The live-count, hash and `grp_generation` effects follow from the early return; no test asserts them separately. |
| Every entry point of `lww_wins` | `apply_and_notify_inner` (`store.rs:892`, call `:934`), `apply_to_store` (`:740`, call `:753`) and `persistence::sync_entry_wins` (`mycelium-core/src/persistence.rs:1725`, call `:1731`; the snapshot's WAL-tail merge and replay). The tripwire `counts_as_foreign_write` (`mycelium-core/src/connection.rs:88`) counts only `Applied` (`:96`), so a relayed identical `sys/` delete is no longer counted. |
| *Changes an ack's meaning, so a `floor_*` pin changes in the open* (§4 standing requirement) | Deviation in name only: no existing `floor_*` test asserted `Applied` for an identical tombstone, so a new floor row was added rather than an old pin moved: `docs/design/contracts-receipts.md:284` (§8) names `an_identical_tombstone_is_already_current_and_wakes_no_watcher`, *moved in the open*. The golden on-disk fixtures do not change (replay ends in the same state). |
| Documents (rule 5) | `docs/features/gossip-kv.md:62-64`. |
| Compatibility | `docs/guide/deprecations.md` §150 (`:6605`); `CHANGELOG.md` 2.41.0 `:1429-1437`, index `:155`. Wire, WAL and snapshot unchanged. |

#### ER18 · The librarian's manifest handling *(R13-01, R13-02, R13-03; with R13-05)*

Three defects on one path. The mirror task reads the library store's manifest while reconciliation reads
`--manifest-source` (`bin/mycelium-stem.rs:199-222`). A missing manifest loads as an empty one and tombstones the
publisher's catalogue (`catalog.rs:449`, and `object_store_source.rs:190`); the rule that fits *detection, not
prevention* is: manifest absent and the KV holds our rows, skip the pass and count it. A cancelled stage leaves its
`.part` file (`http_source.rs:444-450`); the realistic trigger is a shutdown mid-mirror, so a drop guard is not
enough and the row adds a sweep at open. R13-05 rides with it. **Size M. State: buildable.** **State now: delivered (tier 2 bucket C, #852), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built* (stated in #852): an end-to-end test of the stem binary's mirror wiring; two processes on one stage directory.

**ER18, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The mirror task reads the library store's manifest while reconciliation reads `--manifest-source`* (R13-01): one source for both | `mycelium-wasm-host/src/bin/mycelium-stem.rs:216-222`: `manifest_store` is built from `--manifest-source`, else the library URL. The mirror clones it (`:222`, read at `:228`) and `spawn_librarian` gets the same `Arc` (`:241`). **No test.** This is binary wiring, and the PR states that an end-to-end test of the stem's mirror is *not built*. |
| *A missing manifest loads as an empty one and tombstones the publisher's catalogue … manifest absent and the KV holds our rows, skip the pass and count it* (R13-02, the file source) | `mycelium-wasm-host/src/catalog.rs:452` `Manifest::load_present` (NotFound → `None`). `mycelium-wasm-host/src/librarian.rs:115` `sync_once` loads present (`:117-118`). On `Ok(None)` (`:125-138`) it counts this publisher's rows, and if there are any it increments `mycelium_artifact_librarian_manifest_absent_total` (`:131`), warns and returns, tombstoning nothing. Test `an_absent_manifest_skips_the_pass_and_an_empty_one_withdraws` (`mycelium-wasm-host/src/librarian.rs:291`): an absent file keeps the row, and an existing empty manifest withdraws it (the control). The test does not assert the counter. |
| The same for the object store (*`object_store_source.rs:190`*) | `mycelium-wasm-host/src/object_store_source.rs:197` `read_manifest_present` (`StoreError::NotFound` → `None`), wired through `impl ManifestSource for ObjectStoreFetcher` `load_manifest_present` (`:291`). The trait default at `mycelium-wasm-host/src/librarian.rs:69` reports a manifest present. **No test exercises an absent store manifest through the librarian.** It is delivered in code only. |
| *A cancelled stage leaves its `.part` file … a drop guard is not enough and the row adds a sweep at open* (R13-03) | `mycelium-wasm-host/src/http_source.rs:388` `sweep_parts`, called from `DiskStagedSource::open` (`:441`, `:443`). It removes every `.part-{hex}-{run}-{seq}` whose run is not this process's `boot_nonce` (`:380`, drawn through `sim_seam::rng_u64_from`) and counts `mycelium_artifact_stage_parts_swept_total` (`:405`). Parts are named with the nonce at `:513-518`. Tests: `opening_a_stage_sweeps_an_earlier_processs_half_written_files` (`:857`) and `review_a_part_left_by_an_earlier_run_with_the_same_pid_is_swept` (`:877`). **Deviation, adopted in review round 1:** the sweep is keyed by a boot nonce, not by pid as first built (`41148207`), so a restart that reuses the pid still sweeps. No drop guard was added, as the row says. |
| *R13-05 rides with it*: a repeated manifest key no longer republishes every pass | `mycelium-wasm-host/src/catalog.rs:535` `Manifest::diff` reads a repeated key as its last line (`new_by_key` with first-seen order). Test `a_repeated_manifest_key_is_read_as_its_last_line_and_settles` (`mycelium-wasm-host/src/catalog.rs:1027`): the first pass makes one write, of the last line, and the next pass makes none. |
| (Added in review rounds 1–2; not in the row) One stage directory belongs to one process, so the default stages are per node | Librarian over a store: `$TMPDIR/mycelium-librarian-stage-<node>` (`mycelium-wasm-host/src/bin/mycelium-stem.rs:210-213`, `--help` at `:37-38`). This one has no test; it is binary wiring. Mesh- or store-sourced stem: `mycelium-wasm-host/src/stem.rs:777` `default_stage_dir`, used at `:384` and `:396`. Test `two_stems_on_one_placement_root_stage_apart` (`mycelium-wasm-host/src/stem.rs:791`). The one-process rule is stated on `StemOptions::stage_dir` (`mycelium-wasm-host/src/stem.rs:81-86`) and `DiskStagedSource::open` (`mycelium-wasm-host/src/http_source.rs:434-440`). |
| Detection, not prevention: no write guard, a counter instead | Both are counters, documented at `docs/operations/metrics.md:217-218`. Nothing in Layer I changed. |
| The sim-seam gate: the sweep's `read_dir` and `remove_file` | `scripts/sim-seams-baseline.txt:30` (`http_source.rs` = 6) and `docs/design/replay-nondeterminism-inventory.md:210` (the ER18 entry). The nonce uses the RNG seam, so it adds no direct RNG site. |
| Compatibility: an upgrade note | `docs/guide/deprecations.md:99` (table) and `:6442` §145. It covers the absent manifest, the `.part` name change and the per-node default stages, including the old `<placement_root>/stage`. Its **Check:** line names the three tests above. All three exist at main. |
| Documents (rule 5) | `docs/operations/artifacts.md:326-336` ("What the librarian does with its manifest"); the feature page `docs/features/artifact-library.md:60-63`; `CHANGELOG.md:1281-1289`; `docs/reference/unit-file.md` (`placement_root`), `docs/operations/capability-lifecycle.md` and `docs/guide/13-cluster-topology.md` for the stage default (`0b932945`). |
| *Not built* (stated in the PR) | An end-to-end test of the stem binary's mirror wiring. Two live processes sharing one stage directory, which the docs state is unsupported. |

#### ER19 · Staging does not hold the stem's ticker *(R14-03; with critique row CR7)*

The ticker awaits `try_stage` for each entry in turn (`stem.rs:513-519`) before the provisioning round, the health
pass, shedding and `stop`. Staging before the round is a recorded decision (`zero-gaps.md` D1); doing it inline is
not. Built with CR7's *provenance before staging*. **Size M. State: after CR7's text is agreed.**

#### ER20 · The provisioner chooses by what was asked for *(R12-02, R17-01)*

The demand pass builds a name-only filter (`provisioner.rs:1031-1033`), so the first catalogue line wins and blocks
the matching one; the presence path is already attribute-aware (`:1122`). Hosted state is keyed by digest alone
(`:712`, `:1140-1143`), so a second signed name for the same bytes is reported `already_hosted` and never served.
**Size M. State: after ER4.** **State now: delivered (tier 2 bucket C, #852; with ER4 #846 and E1 #855), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* one artifact served under two names (aliasing, D4b's later decision); two editions of one name live on one node.

**ER20, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The demand pass builds a name-only filter … so the first catalogue line wins and blocks the matching one* (R12-02): choose by what was asked for, as the presence path already does | `mycelium-wasm-host/src/provisioner.rs:1310-1324`: `asked` holds the fresh requirement filters of the line's name that the line's `provides` satisfies (`f.matches(&entry.provides)`). A line is unmet when any of them has no provider (`:1362`). Test `the_demand_pass_installs_the_edition_that_was_asked_for` (`mycelium-wasm-host/src/provisioner.rs:2368`): of two lines (edition 1, then 2) and a requirement for edition 2, edition 2 is installed, nothing else is, and the next round starts nothing. |
| A line nobody asks for is answered by name | `no_matching_demand` NoAction at `mycelium-wasm-host/src/provisioner.rs:1325-1330`. Rule `prov.demand_response` at `mycelium-wasm-host/src/rules.rs:45` (**rev 4 at main**: ER20 made it rev 3, and E1's `reserved_name` made it rev 4), reasons at `:52`. Catalogue at `docs/reference/rule-catalogue.md:296` and `.json:916`. **No test asserts the `no_matching_demand` record.** The test above checks only the install. |
| Requirement filters readable by the wasm host with the same freshness and legacy decoding as demand | `src/agent/demand.rs:20` `requirement_filters`, public as `CapabilitiesHandle::requirement_filters` (`src/agent/capability_handle.rs:593`). This is an additive public method. **It has no unit test of its own.** Freshness and legacy decoding are exercised only through the provisioner test. |
| Urgent plan §6 *With ER20*: *ER20 chooses the matching entry and calls the same door; `NameHeld` guarantees a mistaken second start is refused* | Every demand start goes through `try_start_install_as` (`mycelium-wasm-host/src/provisioner.rs:927`; callers `:1353` shadow and `:1384` live), which returns `NameHeld` at `:948` and `:971`. The round's pre-check is `capability_already_held` (`:1302-1308`). ER4's tests cover it, for example `a_sibling_build_does_not_start_on_the_next_round_while_the_first_installs` (`:3663`). |
| *ER20 must not reintroduce a per-round set* | No start-guard set in `provision_round` (`mycelium-wasm-host/src/provisioner.rs:1197`–): the only sets are the shed pass's `marked` and `can_shed` (`:1524-1525`). `started_caps` appears only in a test's doc comment (`:3661`). |
| R17-01 (urgent plan §6 and D4b): *name the conflict now — a reason `artifact_hosted_as` with the other capability* | **Delivered by ER4 (#846), not by this PR.** The demand pass is at `mycelium-wasm-host/src/provisioner.rs:1281-1293` (`artifact_hosted_as`, the holder in an input; `already_hosted` only when the artifact is hosted as this line's own name or shadow). Test `the_demand_pass_names_an_artifact_hosted_as_another_capability` (`:3973`). |
| *drop such candidates before the `any` at :1141 so another digest for the name is tried* | **Delivered by ER4 (#846).** The presence pass is at `mycelium-wasm-host/src/provisioner.rs:1462-1487` (own shadow → `already_hosted`; otherwise `retain` drops candidates hosted as another capability, and `artifact_hosted_as` applies when none is left). Test `a_floor_tries_another_digest_when_its_cheapest_is_hosted_as_another_capability` (`:3923`). |
| D4b: *aliasing later* — one artifact served under two names | ***Not built*** (a later decision). It is stated in `docs/features/demand-provisioning.md:102-103`, `docs/guide/deprecations.md` §144 and the PR's *Not built* list. Hosted state is still keyed by digest. |
| Two editions of one name live on one node | ***Not built*** (ER4's one build per name). It is stated in `docs/features/demand-provisioning.md:75-76` and `:103`, where a second edition waits `capability_already_held`. **No test pins that wait for two requested editions.** |
| *State: after ER4* | ER4 (#846) merged before #852. |
| Compatibility and documents | `docs/guide/deprecations.md:98` (table) and `:6426` §144; its **Check:** test exists at main. The feature page is `docs/features/demand-provisioning.md:70-76`. Also `CHANGELOG.md:1291-1296` and `docs/wiki/dev/.log/2026-11-28-er20-demand-by-filter.md`. No lock was added: `requirement_filters` reads the KV state, so the lock-order table needs no row. |

#### ER21 · The artifact tools *(R19 publish retry, R19 description verification, R20 damaged blob; with R19 list keys)*

Re-running a publish replaces an accepted row with an un-accepted one (`tools.rs:112-120`, `catalog.rs:486-493`);
keep the acceptance only for byte-identical signed content, re-verified. `verify --descriptions` reads the oldest
row for a capability (`tools.rs:305`), so it fails after the first version bump. A republish returns success over a
damaged blob because `path.exists()` is the whole check (`artifact.rs:270`). The `list` renderer writes keys and
values with Rust `{:?}`, which is not TOML escaping. **The blob-reuse gap of §1 belongs here if D4 confirms it.**
**Size M, two PRs. State: buildable; the reuse gap waits on D4.** **State now: delivered (tier 2 bucket C, #852, as one PR), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* the blob-reuse gap — D4's reproduction has not been done.

**ER21, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *Re-running a publish replaces an accepted row with an un-accepted one … keep the acceptance only for byte-identical signed content, re-verified* (R19 publish retry) | `mycelium-wasm-host/src/catalog.rs:506` `Manifest::upsert_republished`. It carries the old acceptance only when the old row's encoding without the acceptance equals the new entry's, and only if `verify_acceptance` then passes over the new entry (`:517`). Used by the directory publish (`mycelium-wasm-host/src/tools.rs:178`) and the store publish (`mycelium-wasm-host/src/object_store_source.rs:310`). The test is the republish step of `a_proposed_description_publishes_a_proposal_that_accept_promotes_and_verify_checks` (`mycelium-wasm-host/src/tools.rs:649-659`): the same content keeps the review, and changed bytes give a new row with no acceptance. **The store path has no test.** Re-verification checks the reviewer's signature against the key the acceptance names. Whether that reviewer is trusted is still decided by the host's reviewer list at load. |
| *`verify --descriptions` reads the oldest row for a capability, so it fails after the first version bump* (R19 description verification) | `mycelium-wasm-host/src/tools.rs:354` (`entries().iter().rev().find(…)`): the newest row is the manifest's last. Review round 1 made `upsert_republished` move a republished row to the end (`mycelium-wasm-host/src/catalog.rs:522-525`) so that a rollback reads as newest. Tests: `verify_reads_the_newest_row_for_a_capability` (`mycelium-wasm-host/src/tools.rs:511`) and `review_verify_after_a_rollback_republish` (`:531`). The directory form only: against a store, `--descriptions` is refused by name (`mycelium-wasm-host/src/bin/mycelium-artifact.rs:279-280`). |
| *A republish returns success over a damaged blob because `path.exists()` is the whole check* (R20 damaged blob) | `mycelium-wasm-host/src/artifact.rs:273` `FsLibrarySource::store`. It keeps an existing blob only if `holds_intact` (`:295`, size and then a SHA-256 streamed in 4 MiB pieces) passes. Otherwise it warns and replaces the blob complete-or-absent (temp file and rename). Test `a_republish_replaces_a_damaged_blob` (`mycelium-wasm-host/src/tools.rs:550`): a truncated blob and an altered blob of the same length are both replaced. The store publish always re-PUTs (`mycelium-wasm-host/src/object_store_source.rs:306`), so it has no such gap. |
| *The `list` renderer writes keys and values with Rust `{:?}`, which is not TOML escaping* (R19 list keys) | `mycelium-wasm-host/src/tools.rs:193` `toml_string`, `:214` `toml_key` (bare only when `A-Za-z0-9_-`), `:222` `toml_value` (`inf`/`nan`), used by `render_entry` (`:236`). The directory and store lists share `render_entry` (`mycelium-wasm-host/src/object_store_source.rs:360`). Test `list_escapes_keys_and_strings_as_toml` (`mycelium-wasm-host/src/tools.rs:497`): a quoted name, a spaced key, control characters and non-ASCII text, and an infinite float all parse back to the same capability. |
| *The blob-reuse gap of §1 belongs here if D4 confirms it … the reuse gap waits on D4* | ***Not built.*** D4's reproduction has not been done. Plan §7 (*Inferences, reproduced by no one*) still lists the gap as reproduced by no one. The code at main still reuses a placed blob on `dest.exists()` without re-hashing (`mycelium-wasm-host/src/runtime.rs:1122-1124`), and the default probe is `path.exists()` (`:947`). It is stated in the PR, in `docs/features/artifact-library.md:64` and in `CHANGELOG.md:1279`. |
| *Size M, two PRs* | **Deviation.** ER21 shipped as one row commit (`dd8116f2`) plus one review fix (`a112348d`) inside bucket C's single PR #852, per §8's bucketing (*may split ER18/ER21 out if large*, which was not taken). The second PR was presumably meant for the reuse gap, and it is the *not built* item above. |
| Documents (rule 5) | `docs/operations/artifacts.md:220-231` (the retained review, the damaged-blob check, TOML list, newest row and rollback). `docs/features/artifact-library.md:64` (*Not built* only). `CHANGELOG.md:1272-1279`. `docs/wiki/dev/.log/2026-11-28-er21-artifact-tools.md`. The row promised no `deprecations.md` entry, and none exists. See Findings (d). |

#### ER22 · The store backends the tools advertise *(R19 store backends)*

`object_store` is built with `aws` and `gcp` only (`mycelium-wasm-host/Cargo.toml:75`); the CLI help, the module
doc, `docs/operations/artifacts.md:281-283` and `what-is-proven.md:163` name HTTPS and Azure. **Size S.
State: buildable (D8: the documents and the help are corrected).** **State now: delivered (tier 2 bucket C, #852), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built,* by D8: the HTTPS and Azure stores (the documents and the help say so).

**ER22, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| D8: *stop advertising* the HTTPS and Azure stores; no code change | Commit `f71c0937`: documents and help only. `mycelium-wasm-host/Cargo.toml:88` still builds `object_store` with `["aws", "gcp"]` (the plan's `:75`). |
| *The CLI help* | `mycelium-wasm-host/src/bin/mycelium-artifact.rs:19` (module doc) and `:39-40` (usage text): "Azure and plain HTTPS stores are not built". |
| *The module doc* | `mycelium-wasm-host/src/object_store_source.rs:21-25` (built with `aws` and `gcp` only; Azure and plain HTTPS refused when opened), `:72-73`. |
| *`docs/operations/artifacts.md:281-283`* | `docs/operations/artifacts.md:287-289` (an `https://` URL only where read as S3) and `:301-305` ("Azure and plain HTTPS stores are not built", ER22, D8). |
| *`what-is-proven.md:163`* | `docs/operations/what-is-proven.md:168` ("Azure and plain HTTPS are not built (ER22)"). |
| Siblings found by the PR's grep: README, threat model, crown jewel, feature pages | `mycelium-wasm-host/README.md:60`; `docs/threat-model.md:159-160`; `docs/operations/crown-jewel.md:112`; `docs/features/artifact-library.md:67-68`; `docs/features/egress-allow-list.md:45`. |
| A test that pins the build's features (not fail-first: no code changed) | Test `azure_and_plain_https_stores_are_refused_when_opened` (`object_store_source.rs:619`): `az://`, `*.core.windows.net` and a plain `https://` host are refused `not enabled`; an S3 `https://` host opens. |
| Building the stores | *Not built*, by decision D8 (PR #852's Not-built list). |
| Compatibility | No `deprecations.md` entry: nothing that worked stops working (an Azure or plain HTTPS URL was already refused). |
| CHANGELOG / wiki | `CHANGELOG.md:1330`; `docs/wiki/dev/.log/2026-11-28-er22-store-backends.md`. |

#### ER23 · A hosted tool's schema and result *(R22 MCP discovery schema; with R12-04)*

The host registers a `{description, inputSchema}` envelope as the schema (`runtime.rs:673-686`) and the gateway
wraps it again (`src/agent/http/mcp_bridge.rs:72`), against `src/lib.rs:130`. Flattening at the host also fixes an
old gateway in a mixed fleet; it changes a value shape the project's own test pins (`provisioner.rs:2387`). R12-04
rides with it: a reply is classed an error by its first bytes (`runtime.rs:703-705`). **Size S–M. State:
buildable.** **State now: delivered (tier 2 bucket C, #852), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* an end-to-end reproduction of R12-04.

**ER23, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The host registers a `{description, inputSchema}` envelope as the schema (`runtime.rs:673-686`)*: flatten it at the host | `mycelium-wasm-host/src/runtime.rs:406` `tool_schema`, called at `:758`: the value is the component's `inputSchema`, the tool's description at its top level. Test `a_tools_registration_is_its_arguments_schema` (`runtime.rs:1455`), a unit pin (not fail-first). |
| Review round 1: a component schema's own top-level `description` is kept | `runtime.rs:411-415`; the second case of `a_tools_registration_is_its_arguments_schema` (`runtime.rs:1462-1465`), seen failing first. |
| *Flattening at the host also fixes an old gateway in a mixed fleet*; the gateway also reads an older host's envelope | Host side as above. Gateway side: `src/agent/http/mcp_bridge.rs:72-78` lists what an `inputSchema` object wraps. Test `test_mcp_tools_list_unwraps_an_older_hosts_envelope` (`src/agent/http/http_tests.rs:1172`), seen failing first. |
| *It changes a value shape the project's own test pins (`provisioner.rs:2387`)*, in the open | Test `a_tool_component_publishes_its_own_schema` (`mycelium-wasm-host/src/provisioner.rs:2739`), pin at `:2766-2770` now `schema["properties"]`, was `schema["inputSchema"]["properties"]`; seen failing first on the pre-ER23 runtime. |
| Other readers of the envelope (PR's enumeration) | `examples/coop/src/bin/stem_driver.rs:349`; `examples/llm_agent.rs:246`, `:455-456`; `examples/three_node_demo.rs:368`, `:853-854` (write the flat shape, read either). Built, not tested (commit `22941e74`). |
| *R12-04: a reply is classed an error by its first bytes (`runtime.rs:703-705`)*: class by outcome | `runtime.rs:424` `bridged_result` (used at `:838`) and `Asked::answer` (`:472-481`): the bridge gets `Ok` only when the call completed. Test `a_completed_output_is_a_result_whatever_it_begins_with` (`runtime.rs:1475`), a unit pin (not fail-first). |
| R12-04 end-to-end reproduction | *Not built* (PR #852's Not-built list: no shipped fixture returns non-JSON text). |
| The mesh `cap.invoke` answer keeps its prefixes | `runtime.rs:345-352` still writes `component-error:`/`host-error:` bytes for the mesh; stated in §142. |
| Sibling in the bucket: a bridged MCP server's tool keeps the server's description | `src/agent/mcp_handle.rs:258-264`; test `a_bridged_servers_tool_keeps_its_description` (`src/agent/mcp.rs:802`), seen failing first. |
| Documents: feature page and reference | `docs/features/mcp-tools.md:36-41`; `docs/reference/unit-file.md:721-724`. |
| Compatibility: `deprecations.md` §142 | `docs/guide/deprecations.md:96` (table) and `:6389` (§142). |
| CHANGELOG / wiki | `CHANGELOG.md:1307` and `:1268` (the sibling); `docs/wiki/dev/.log/2026-11-28-er23-tool-schema.md`, `2026-11-28-er23-bridged-description.md`. |

#### ER24 · The LLM bridge does not invent an answer *(R20 missing completion; with R14-04)*

A reply with no content becomes an empty string and `Ok` (`src/agent/llm.rs:187-190`; the SSE path at
`llm_bridge.rs:404`), against the bridge's own rule at `:393`; `src/bin/skillrunner/llm.rs:243` already returns
`NoChoices`. R14-04 rides with it: two `[[serve]]` entries for one name are held by index and registered by name.
**Size S–M, two PRs. State: buildable (D7).** **State now: delivered (PR 1, tier 2 bucket C, #852), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* PR 2, D7's second PR (a provider's refusal relayed in its own field). R14-04 is closed by ER10's per-registration withdrawal (#849), pinned in #852 (`serve.rs`), and two `[[serve]]` sections with different settings are refused at `Stem::start` since E1's ER10-F3 (not at load).

**ER24, closed on evidence for its first PR (2026-12-05; PR #852, merged `9e43351d`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *A reply with no content becomes an empty string and `Ok` (`src/agent/llm.rs:187-190`)*: D7, *no choice is an error now* | `src/agent/llm.rs:187-198` (`OpenAiBackend::complete`): no choice is `LlmError::Api("no choices in LLM response")`; a first choice with no `content` is `LlmError::Api` naming `finish_reason`; the provider's own `""` is still its answer. Test `a_completion_with_no_content_is_an_error_not_an_empty_answer` (`llm.rs:626`), seen failing first; covers no choice, no `choices` field and null content (a refusal). |
| *The SSE path at `llm_bridge.rs:404`* | `src/agent/http/llm_bridge.rs:437-440`: no `output` is the `no_output` error event, not `done` with `""`. |
| `/gateway/llm/call` (same rule, found by the PR's grep) | `llm_bridge.rs:258-263`: `502 {"error": "no_output"}`, was `200 {"output": null}`. Test `neither_llm_door_invents_an_output_the_provider_did_not_give` (`llm.rs:649`), seen failing first. |
| *`src/bin/skillrunner/llm.rs:243` already returns `NoChoices`*; review round 1: its null-`content` final choice was `Ok("")` | `src/bin/skillrunner/llm.rs:247` (`NoChoices`, unchanged) and `:292-294` (`LlmError::NoContent { finish_reason }`, new at `:52`). Test `a_final_choice_with_no_content_is_an_error` (`skillrunner/llm.rs:363`), seen failing first. |
| Review round 1: `mycelium-reason`'s router did not invent an empty completion; round 2: only its own no-output failure is answered `no_output` | `mycelium-reason/src/route.rs:335` `NO_OUTPUT_FAILURE`, set at `:859-862` (a failed attempt; the next provider is tried); `mycelium-reason/src/http.rs:305-311` `exhausted_code` (equality, not prefix). Tests `a_reply_with_no_output_is_not_an_empty_completion` (`mycelium-reason/tests/gateway.rs:1936`) and `a_provider_error_named_like_no_output_is_exhausted_not_no_output` (`:1977`), each seen failing first. |
| §9: *R24's two LLM tickets* are fixed by ER24 (#852) | *Unverified.* The tickets' text is not in the repository (§9 says the triage notes were not kept). The two sibling paths fixed in review round 1 (skillrunner null content; the reason router's missing `output`) are the likely match, both delivered above, but the mapping cannot be checked by reading. |
| *R14-04 rides with it: two `[[serve]]` entries for one name are held by index and registered by name* | Delivered by ER10 (#849), not by a change here: `mycelium-wasm-host/src/serve.rs:28` still holds by index; ER10's per-registration withdrawal keeps the name while either holds it. Pin `two_serve_sections_for_one_name_keep_the_skill_while_either_is_live` (`serve.rs:98`), passing on the base, not reproduced on pre-ER10 code (commit `e3ae9754`). Beside it E1's ER10-F3 refuses two sections of one name with different settings (`src/capability_config.rs:1208` `serve_settings_conflict`, §160). |
| D7's second PR: *a refusal is relayed as the provider gave it, in a field beside the content* | *Not built* (PR #852's Not-built list; `docs/features/llm-prompt-skills.md:64-65`). No code reads a `refusal` field (`grep '"refusal"'` finds only test bodies). |
| Documents: feature pages | `docs/features/llm-prompt-skills.md:56-61`; `docs/features/reason-router.md:34-36`. |
| Compatibility: `deprecations.md` §143; companion | `docs/guide/deprecations.md:97` (table), `:6407` (§143); `mycelium-reason/CHANGELOG.md:16-19` (released as `mycelium-reason` 0.12.0, `CHANGELOG.md:43`). |
| CHANGELOG / wiki | `CHANGELOG.md:1298`; `docs/wiki/dev/.log/2026-11-28-er24-no-invented-answer.md`. |

#### ER25 · Activation work runs off the executor *(R21 activation callback; with R12-06)*

The path-only hook runs inline (`runtime.rs:965-967`) where the entry hook uses `spawn_blocking`; the component
source's read and verify run inline too (`:595-598`). **Size S. State: buildable.** **State now: delivered (tier 2 bucket C, #852; ER25-F1 in E1 #855), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER25, closed on evidence (2026-12-05; PR #852, merged `9e43351d`; follow-up E1 PR #855, merged `b872b853`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *The path-only hook runs inline (`runtime.rs:965-967`) where the entry hook uses `spawn_blocking`* | `mycelium-wasm-host/src/runtime.rs:1159-1166` (`BlobRuntime::install`): the `with_activation` hook runs under `spawn_blocking`. Test `the_path_only_activation_hook_runs_off_the_executor` (`runtime.rs:1434`, current-thread runtime), seen failing first. |
| *The component source's read and verify run inline too (`:595-598`)* (R12-06) | `runtime.rs:681-694` (`WasmComponentRuntime::install`): `source.fetch` and `verify_artifact` under `spawn_blocking`. Test `a_component_sources_read_runs_off_the_executor` (`runtime.rs:1496`), seen failing first. |
| Sibling reported by the PR, fixed in E1 (ER25-F1): `serve_artifacts` read its source inline | `mycelium-wasm-host/src/mesh_source.rs:102-104` `off_executor`, used by all three arms at `:112`, `:118`, `:126`. Test `serving_reads_the_source_off_the_executor` (`mesh_source.rs:411`), seen failing first. |
| `host.rs` `provision_with_fuel` (the PR's enumeration) | Left by design: a synchronous API that runs on its caller's thread (commit `b7b407ff`). |
| Documents | No feature page changed (the behaviour a reader sees is unchanged). `CHANGELOG.md:1314` and `:1342` (E1); `docs/wiki/dev/.log/2026-11-28-er25-activation-off-executor.md`, `2026-11-28-serve-artifacts-off-executor.md`. |
| Compatibility | No `deprecations.md` entry: no API or answer changes. |

#### ER26 · A2A's three readings of a cancelled task *(R9-01 remainder; with R9-02)*

What §3 lists as not fixed. `TaskReservation::complete` returns nothing, so neither caller can know its write was
refused. R9-02 rides with it. **Size S–M. State: belongs to I4; the non-blocking option by D13.** **State now:
delivered (branch `er26-a2a-cancel`, released in v2.43.0); closed on evidence below (2026-12-10).**

**ER26, closed on evidence (2026-12-10; rule 2, each promise beside what delivers it; read at the branch's head).**
Rule 1's enumeration — every reader and writer of an A2A task's state, found by `git grep -n -E
"tasks\.pin\(\)|\.tasks\b|A2aTask \{|status\.state|reservation\.(complete|call)|TaskReservation|reserve_task\(" -- src`
and `git grep -n "a2a::" -- src`: writers `reserve_task`, `TaskReservation::complete` (now `settle`) on the unary
and streamed send, the reservation's `Drop`, `handle_tasks_cancel`'s removal (now a `canceled` record),
`record_parked_completion`, `evict_stale_tasks`, and the stream's `working`/`input-required` (which wrote nothing);
readers `handle_tasks_get`, `handle_tasks_cancel`, the in-flight re-send in `dispatch_send`, and the two senders' own
answers. Push notifications and persistence: none (not served; the table is in memory, `src/agent/mod.rs:2733`).

| Promise | Delivered by |
|---|---|
| *`TaskReservation::complete` returns nothing, so neither caller can know its write was refused* | `src/agent/a2a.rs:453` `TaskReservation::settle` replaces it and returns `Settled` (`:421`): the record's reading, `Canceled` where a cancel's record refused the write (`:486-487`, `:516-517`). Test `a2a::er26_tests::a_send_that_ends_after_its_cancel_is_answered_canceled` (`src/agent/a2a_er26_tests.rs:45`; new API, seen failing against a plant of main's rule: `Completed` where the record said `canceled`). |
| *The sender's stream still emits `completed` after the cancel answered `canceled`* (§3) | `a2a.rs:1760-1771`: the stream settles and emits `Step::Canceled` (`:1485`, `:1541`, `final`). Test `call_cancel_tests::a_cancelled_stream_ends_canceled_and_never_completed` (`src/agent/call_cancel_tests.rs:566`), seen failing on main: the terminal event was `completed` after the artifact "stopped: authority lapsed". |
| *…and the unary path* (§3) | `a2a.rs:1199-1210`: every exit of `dispatch_send` after the reservation is settled, so the send is answered the cancelled task. Test `a_cancelled_unary_send_is_answered_canceled_as_its_cancel_and_its_poll_are` (`call_cancel_tests.rs:537`), seen failing on main: `completed`, artifact "stopped: authority lapsed". |
| *One task has three readings* — `tasks/get` | `a2a.rs:1405-1428`: the cancel records `canceled` and the record stays; a second cancel answers it again (`:1353-1356`); a pre-0.2 re-send of a cancelled id gets a reservation of its own (`:624`). Test `a2a::er26_tests::a_cancelled_task_reads_canceled_at_tasks_get_and_at_a_second_cancel` (`a2a_er26_tests.rs:22`), seen failing on main: `-32001`. `tasks_cancel_revokes_before_it_removes_and_only_for_the_tasks_owner` and `a_resent_pending_task_runs_no_second_call_and_its_cancel_stays` now pin `canceled`, not `-32001`. |
| An answer that arrives during the cancel (#821's parked case) reads the same everywhere | *As first built (f24de43d); superseded by review round 1 below: `CallSink::begin_deciding`/`decided` replaced `decision` and `DecideOnDrop`, and the send reads the record.* `a2a.rs:455-468` parks it and waits for `CallSink::decision` (`src/agent/call_cancel.rs:718`, `:727`); every exit of `handle_tasks_cancel` decides, and `DecideOnDrop` (`a2a.rs:1443`) decides `Undecided` if its request ends first. Tests `a_call_that_completes_while_its_cancel_is_recorded_is_answered_completed_and_its_result_kept` (send `completed`, cancel `-32002`), `a_stop_whose_forward_answer_is_lost_is_answered_unknown_never_completed` (send given the recorded answer, cancel `-32603`), and the `/a2a` arm of the §9 O10 every-door test (send `canceled`). A cancel the disk refuses: the send is answered the cancel's `-32603` — `a_tasks_cancel_the_disk_refuses_is_refused_keeps_the_task_and_still_stops_the_skill` (`call_cancel_tests.rs:1248`), seen failing on main: `completed`. |
| *R9-02: a stream says `working` while a poll says `submitted`* | `a2a.rs:543-565` `TaskMark::set`: the record moves before the event (`:1611`, and `input-required`/`working` from the grant watcher, `:1647`); a record no longer the send's is not moved and nothing is said. Test `a_streams_working_is_what_a_poll_reads` (`call_cancel_tests.rs:597`), seen failing on main: `submitted`. |
| *`docs/reference/adapter-contract.md:15` still says a task "is done before a cancel can arrive"* | `src/adapter_contract.rs` (the A2A door's and both SDKs' cancellation cells), regenerated into `docs/reference/adapter-contract.md`; `mycelium-py/README.md`, `mycelium-ts/README.md`. |
| *D13: listed under* Not built*, and refused by name* | `a2a.rs:289-303` (`SendRequest::current`): `configuration.blocking: false` and `configuration.returnImmediately: true` refused `-32004`, naming the option. `docs/features/a2a.md` lists it under *Not built*. Test `a_non_blocking_send_is_refused_by_name` (`a2a_er26_tests.rs:75`), seen failing on main: accepted. |
| Documents | `docs/features/a2a.md`; `deprecations.md` §208; `CHANGELOG.md` ([2.43.0], Fixed); the wiki's `dev/security.md` and `dev/.log/2026-12-10-er26-a2a-one-reading.md`. |

**Review round 1 (2026-12-10, the independent review of f24de43d; the maintainer's rule: the send is answered exactly
what the task's record says once the cancel has finished deciding; where the cancel's outcome is unknown, the send gets
the canceller's unknown answer, `-32603`, task kept, never a terminal state).**

| Finding | Delivered by |
|---|---|
| 1 (significant): a refused cancel's `Undecided` was a `OnceLock` a later recorded cancel could not change | `CallSink::begin_deciding`/`decided` (`src/agent/call_cancel.rs`) replace the decision: the send waits until no cancel is deciding and reads the record (`TaskReservation::settle`, `src/agent/a2a.rs`). Test `call_cancel_tests::a_send_after_a_refused_then_a_recorded_cancel_reads_canceled` (a refusal hook, `call_issuer::test_hooks::REFUSE_REVOKE_WRITES`), seen failing on f24de43d: the send answered `-32603` while the record said `canceled`. |
| 2: two concurrent cancels could answer differently | `answer_from_record` (`a2a.rs`): each cancel's answer is read from the record. Test `two_concurrent_cancels_answer_what_the_record_says`, seen failing on f24de43d: the second answered `-32603` while the record said `canceled`. |
| 3: the wiki said the send waits "≤ 6 s" | `docs/wiki/dev/security.md`, worded as §208: the durable write has no timeout of its own. |
| 4: the SDKs returned `""` for a cancelled task; the TS stream dereferenced `event.status`; the Python docstring | `TaskCanceledError` in `mycelium-py/src/mycelium/a2a.py` and `mycelium-ts/src/a2a.ts`; the TS reader ends at an event with no `status`; the docstring. Tests `test_a_cancelled_send_raises_task_canceled_not_an_empty_answer`, `mycelium-ts/tests/a2a_canceled.test.ts`, each seen failing on f24de43d's SDK sources. READMEs, CHANGELOG, §208. |
| 5 (pre-existing, #821): a lost forward answer recorded the stop's text as `completed` | The `_` arm records nothing: the task is kept, the cancel and the send answer `-32603`. `a_stop_whose_forward_answer_is_lost_is_answered_unknown_never_completed` pinned the old behaviour and is changed in the open; seen failing on f24de43d. |
| 6 (pre-existing): a pre-0.2 re-send inserted unconditionally | `settle`'s re-send arm writes only over the completed record it re-sends, or where none is. Test `a2a::er26_tests::a_resend_does_not_overwrite_a_newer_cancelled_record` (the eviction sweep run with its clock past the TTL), seen failing on f24de43d. |
| 7: the spec's names | 1.0's `a2a.proto` (`lf.a2a.v1`) spells `TASK_STATE_CANCELED = 5`, as `/a2a` answers; its `SendMessageConfiguration` has `return_immediately` (`returnImmediately`) and no `blocking`, which 0.3's `MessageSendConfiguration` has; refusing `blocking: false` on a 1.0 send is harmless. §208. |

*Not built:* a unary send's task still reads `submitted` until it ends (only a stream says `working`); a send's
`configuration.pushNotificationConfig` is still not read (push is listed under *Not built*, not refused); the adapter
contract's A2A cancellation cell stays *not carried*.

**Review round 2 (2026-12-10, the review confirmed round 1 at 9c8c302a).**

| Finding | Delivered by |
|---|---|
| 1: `TaskStatusUpdate.status?` is a TypeScript source break | Named: §208's *Will the compiler tell me?* (yes, for `mycelium-ts` under `strictNullChecks`) and its summary row, the CHANGELOG companion entry, `mycelium-ts/README.md`. |
| 2: after a lost forward answer, later cancels answered "cancel it again" until the TTL | Fixed, not reworded: `CallSink::forwarded` keeps each forward's answer (a `papaya` map keyed by the order noted, `forwards_noted`), and a cancel reads an answer noted after it began (`forwarded_class(after, …)`), so a later cancel forwards again and decides by its own forward's answer. Test `a_second_cancel_after_a_lost_forward_answer_reads_its_own_forward`, seen failing on 9c8c302a: `-32603` where its own forward was answered `stopped`. |
| 3: `settle`'s `compute` closures took their value out of an `Option`, so a retried closure inserted nothing | Both branches build the record afresh for each attempt. No fail-first test: a papaya retry cannot be forced from outside. |
| 4: two round-1 tests depended on a KV round trip being slower than a few steps | `call_cancel::test_hooks::HOLD_PARK` (with `AT_PARK_GATE`) holds the send before it parks, so each test fixes the order it reads; ×10 green. |

**Review round 3 (2026-12-10, the review confirmed round 2 at a24e1504).**

| Finding | Delivered by |
|---|---|
| 1: `forwarded_class` returned the newest answer, so a concurrent cancel's `DeliveryUnknown` could mask `stopped` | `CallSink::answer_after` (`src/agent/call_cancel.rs`): the newest decisive answer (`stopped`, `not_running`) after the cancel began, else the newest. Test `call_cancel::tests::a_decisive_forward_answer_is_read_before_a_newer_undecisive_one`, seen failing on a24e1504 (it read `DeliveryUnknown`). |
| 2: one map entry and one forward per cancel | `cancel_at_door` sends no forward where the sink holds a decisive answer (the revocation is still recorded), and the `/a2a` cancel reads that answer; the map keeps at most `MAX_FORWARD_ANSWERS` (16), dropping the oldest undecisive answers with a warning. Tests `call_cancel_tests::a_cancel_after_a_decisive_forward_answer_sends_no_forward` (seen failing on a24e1504: the forward was sent again) and `call_cancel::tests::a_calls_forward_answers_are_bounded_and_keep_the_decisive_one` (new API). |

*Not built (round 3):* a repeated forward meeting a provider that evicted its stop record (it keeps the newest 1 024)
answers `not_running`, and the gateway then records the parked stop text as `completed` — pre-existing, issue #956.
*Built after the row closed* (#956, 2026-12-11, `deprecations.md` §211): the provider answers such a term `forgotten`,
and the gateway reads a `not_running` as decisive only from the first attempt of the term's first forward; at `/a2a`
both are unknown (task kept, `-32603`).

#### ER27 · The TypeScript SDK *(R22 Eve void result, R22 Eve partial unit; with R8-03, R8-05)*

A void tool's result is `undefined` and the `text` field is dropped (`mycelium-ts/src/eve.ts:706`, `:644`). An
interrupted `declareEveAgent` loses the unit handle (`:757-773`); the error should carry the handle, and prompts
must not be removed on failure. `shardFor` and the companion clients (`blackboard.ts`, `tuple.ts`, `wiki.ts`) call
`fetch` with no signal; the SSE reader does not check an already-aborted signal (`sse.ts:51`, `:83-85`).
**Size M. State: buildable.** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER27, closed on evidence (2026-12-05; PR #851, merged `88b8866e`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *A void tool's result is `undefined` and the `text` field is dropped* (R22 Eve void result): a void tool answers `text: ""` | `mycelium-ts/src/eve.ts:715-725` `answer` (text is `JSON.stringify(...) ?? ""`; no `structuredContent` for empty text); test `a void tool's result is a text block that has its text` (`mycelium-ts/tests/eve.test.ts:532`) asserts `[{type:"text",text:""}]`. |
| (PR, review round 1) a BigInt result is a decimal string, not a failure | `eve.ts:668` `bigintAsString`, `:715-718`; test `a tool returning a BigInt answers it as a decimal string, not as a failure` (`eve.test.ts:495`). |
| (PR, review round 2) a `toJSON` answering `undefined` is a void result | `eve.ts:725`; test `a result whose toJSON returns undefined is answered as a void result, not a failure` (`eve.test.ts:517`). |
| *An interrupted `declareEveAgent` loses the unit handle; the error should carry the handle* (R22 Eve partial unit) | `eve.ts:764` `class EveDeclareError` (`unit`, `skills`, `failedSkill`, `cause`), thrown at `eve.ts:815` in `declareEveAgent` (`:798`); test `an interrupted declareEveAgent's error carries the unit handle and the skills written; no prompt is removed` (`eve.test.ts:463`). |
| *Prompts must not be removed on failure* | `eve.ts:811-816`: the catch throws without dropping the unit or deleting a prompt; the same test (`eve.test.ts:463`) asserts the call log is `["declare","put instructions","put forecast"]`, no `delete`. |
| *`shardFor` … call[s] `fetch` with no signal* (R8-05) | `mycelium-ts/src/agent.ts:1437-1441` `shardFor` sends `AbortSignal.timeout(this.timeout)`; tests `MyceliumAgent.shardFor sends its request with an AbortSignal` (`tests/request_signals.test.ts:66`, `test.each`) and `shardFor against a gateway that never answers rejects at the agent's timeout` (`:73`). |
| *The companion clients (`blackboard.ts`, `tuple.ts`, `wiki.ts`) call `fetch` with no signal*: each request carries `ClientOptions.timeoutMs`, default 30 s | `mycelium-ts/src/auth.ts:65` `DEFAULT_TIMEOUT_MS = 30_000`, `:68` `ClientOptions`; every fetch in `blackboard.ts` (`:69,81,98,111,123,132`), `tuple.ts` (`:122,172,229,243,255`; `take`/`takeByKey` keep `timeoutSecs`+5 s, `:150,200`) and `wiki.ts` (`:80,92,108`; `ingest` `timeoutSecs`+15 s, `:125`); test `%s sends its request with an AbortSignal` over 16 verbs (`request_signals.test.ts:66`), and `a companion client's timeout is its option, 30 s by default` (`:80`) for the option. The 30 s default itself is not asserted by a test. |
| (PR, review round 1) `PromptSkillClient` has a deadline (the door `declareEveAgent` writes through) | `mycelium-ts/src/prompt_skill.ts:245` (`rest.signal ?? AbortSignal.timeout(this.defaultTimeoutMs)`, default 30 s at `:115`); tests `PromptSkillClient.updatePrompt against a stalled gateway rejects at its timeout` (`request_signals.test.ts:156`), `PromptSkillClient %s sends its request with an AbortSignal` (`:169`). |
| (PR, review round 2) `call()` takes its own `timeoutMs` + 5 s, not the client default | `prompt_skill.ts:217`; tests `call() with a timeoutMs above the client's default is not cut at the default` (`request_signals.test.ts:239`), `call() against a stalled gateway still rejects, at its own timeout and the margin` (`:250`). |
| *The SSE reader does not check an already-aborted signal* (`sse.ts:51`, `:83-85`; R8-03) | `mycelium-ts/src/sse.ts:55` (returns before any request), `:110` (before each buffered event), `:113` (before each read); tests `a signal aborted before the stream starts: no request is made and the stream ends` (`request_signals.test.ts:106`), `an abort while events from one chunk are buffered: none of the rest is handed out, the stream ends` (`:116`). |
| R8-03's consequence: *a cancelled TS worker still receives a schedule run* | Same check at `sse.ts:55`; test `a schedule worker whose signal is already aborted is never made a candidate` (`request_signals.test.ts:140`, `runSchedule`, `fetched() == 0`). |
| (PR) an abort ends the stream wherever it lands, including during a refusal body, without `AbortError`; a real network error still throws | `sse.ts:62-66` (fetch), `:68-92` (refusal body read with the listener kept until it is read), `:116-120` (read); tests `an abort while the reader waits on the connection ends the stream, as the signal's doc says` (`:127`), `an abort while a refused stream's body is read: the typed refusal or a quiet end, never a hang` (`:178`), `a reset connection with no abort still throws (a pin)` (`:205`). |
| (PR, review round 1) `grantsStream`, `onSignal`, `mailbox`, `subscribeLog`, `subscribeLogGroup` take the caller's signal | `agent.ts:639`, `:736`, `:1218`, `:1379`, `:1395`, each passing `signal` to `sseStream`; test `%s takes the caller's signal: aborted first, it asks for nothing` (`request_signals.test.ts:227`, five verbs). |
| Documents | `docs/features/eve-loader.md:32-33` (void and BigInt result), `:36-38` (`EveDeclareError`); `docs/wiki/dev/companions/companions.md:146`; `docs/wiki/dev/.log/2026-11-28-er27-ts-sdk.md`. Registry: no entry changes (PR states none exist for the TS client options). |
| Compatibility | `docs/guide/deprecations.md` §138 (`:6288`), table row `:92`; CHANGELOG 2.41.0 entry and upgrade-note line; `mycelium-ts` 0.2.10 (`mycelium-ts/package.json:3`). |

#### ER28 · The Python adapters *(R5-01, R5-02, R21 Strands read; with R21 checkpoint cursor)*

Strands: a fresh token on every versioned write fences the writer's own retry (`store.py:463`, `:630-636`), and a
read of an unused id claims it by consensus so a later create is refused, for good (`:353-368`, `:480`). LangGraph:
pending writes are sorted by task id, and `task_path` is stored and never read (`saver.py:603`); the list cursor
compares only the id while the scan sorts full keys. **Size M. State: buildable; R5-01 needs LangGraph's reference
order read first (§7).** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built* (stated in #851): a newest-first order across namespaces in the LangGraph `list`. Also stated: a message's first-written text stays readable under `pending/` until `delete_session`; a stray claim key makes that session's reads raise `IncompleteSession`.

**ER28, closed on evidence (2026-12-05; PR #851, merged `88b8866e`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *R5-01 needs LangGraph's reference order read first (§7)* | Read from `langgraph-checkpoint` 4.3.2: recorded in `docs/wiki/dev/.log/2026-11-28-er28-python-adapters.md:7-11` and the docstring of `langgraph-checkpoint-mycelium/tests/test_write_order_and_cursor.py:5-9` (`writes_sort_key`, `InMemorySaver._ordered_writes`). |
| *Pending writes are sorted by task id, and `task_path` is stored and never read* (R5-01): they come back in `writes_sort_key(task_path, task_id, idx)` order | `langgraph-checkpoint-mycelium/src/langgraph_checkpoint_mycelium/saver.py:71-75` (import, with a local fallback), `:607-616` in `_assemble` (shared by the sync and async readers); tests `test_pending_writes_are_in_the_reference_savers_order` (pinned against `InMemorySaver`, `tests/test_write_order_and_cursor.py:48`), `test_the_async_reader_orders_them_the_same` (`:61`), `test_a_row_with_no_task_path_sorts_as_the_empty_path` (`:69`). |
| *The list cursor compares only the id while the scan sorts full keys* (R21 checkpoint cursor) | `saver.py:751-757` and `:774-778` in `_row_window` (shared by `list` and `alist`): a `before` naming a listed thread and namespace is compared as its full key. Tests `test_paging_with_before_visits_every_row_once` (`:116`, parametrised over configs and limits), `test_async_paging_with_before_visits_every_row_once` (`:124`). **Deviation (review round 1):** any other `before` (no namespace, another thread or namespace) is still compared by id, as LangGraph's `InMemorySaver`; tests `test_a_cursor_naming_only_a_checkpoint_id_still_compares_ids` (`:140`), `test_a_before_naming_no_namespace_compares_ids_in_a_subgraph_listing` (`:153`), `test_a_before_from_another_thread_compares_ids` (`:163`), `test_a_before_from_another_namespace_than_the_listed_one_compares_ids` (`:170`). |
| *A fresh token on every versioned write fences the writer's own retry* (R5-02): the token is kept until the write lands | `strands-session-mycelium/src/strands_session_mycelium/store.py:194` `_version_tokens`, `:492-493` (reuse), `:500`, `:507` (dropped on fence or success), `:579-580` (cleared by `delete_session`); tests `test_a_versioned_write_whose_row_failed_is_retried_under_its_own_claim` (`tests/test_claims.py:262`), `test_a_versioned_retry_under_a_lost_answer_is_the_same_write` (`:286`). |
| (PR, review rounds 1–2) a recognised retry of a version or a message rewrites only its own pending copy, never the shared row | `store.py:390-414` `_claimed_write(..., pending_only)` returns after the claim at `:413-414`; set for versions at `:497` and messages at `:673-680`. Tests `test_a_late_retry_does_not_bury_another_writers_newer_version` (`:366`), `test_a_late_retry_writes_nothing_when_only_the_next_claim_has_arrived` (`:399`), `test_a_late_retry_on_a_view_behind_does_not_bury_the_newer_version` (`:443`), `test_a_late_message_retry_does_not_bury_a_redaction_made_from_its_pending_copy` (`:476`), `test_every_reader_serves_a_retried_message_and_version_on_another_node` (`:540`), `test_a_redaction_after_the_retry_wins_and_survives_on_both_nodes` (`:554`). |
| (PR, review round 3) the next ordinary write removes the pending copies earlier retries left | `store.py:508-509` calls `_remove_superseded_pending` (`:512`); tests `test_the_next_write_removes_the_pending_copies_its_earlier_retries_left` (`:525`), `test_delete_session_removes_lingering_pending_copies` (`:573`). |
| *A read of an unused id claims it by consensus so a later create is refused, for good* (R21 Strands read): a read claims nothing | `store.py:357` `_generation(..., establish=False)`, used by every reader: `_read_versioned` `:455` (so `read_agent`, `read_multi_agent`), `read_message` `:712`, `list_messages` `:754`. Tests `test_a_read_of_an_unused_id_claims_nothing_and_the_session_can_still_be_created` (`:320`, parametrised over `read_agent`, `read_message`, `read_multi_agent`), `test_list_messages_of_an_unused_id_claims_nothing` (`:341`), `test_a_read_needs_no_consensus_write_scope` (`:349`). |
| (PR, review round 1) a view with claims but not the session claim raises `IncompleteSession`, not a short answer | `store.py:373-381`; test `test_a_read_whose_view_has_claims_but_not_the_session_claim_is_incomplete` (`:425`). |
| *Not built (stated in the PR):* a global newest-first order across namespaces in `list` | *Not built.* Paging follows the scan's key order; documented at `saver.py:715-717` and `langgraph-checkpoint-mycelium/README.md:76`. |
| *Stated, pre-existing:* a message's first-written text stays readable through raw KV under `pending/` until `delete_session`, after a redaction too, when the write was retried or its claimant died | *Not built* (a known limit, stated). `strands-session-mycelium/README.md:151`; `deprecations.md` §139. |
| *Stated, detection:* a stray key under `strands/{id}/claim/` makes reads of a never-created id raise `IncompleteSession` until removed | Stated limit, by design (detection, never a short answer): `store.py:378-380`; `strands-session-mycelium/README.md:127-134`. |
| Documents | `langgraph-checkpoint-mycelium/README.md:76-90` (Order); `strands-session-mycelium/README.md:127`, `:145-155`, key table; `docs/wiki/dev/companions/companions.md:57`, `:125`; `docs/wiki/dev/.log/2026-11-28-er28-python-adapters.md`. Registry: no entry (PR states none exists for the Python adapters). |
| Compatibility | `docs/guide/deprecations.md` §139 (`:6321`), table row `:93`; CHANGELOG 2.41.0; `langgraph-checkpoint-mycelium` 0.3.6 and `strands-session-mycelium` 0.1.2 (`pyproject.toml:7` each). |

#### ER29 · The blackboard predicate and an identical consensus retry *(R11-02, R11-06)*

`eq` and `present` on one key insert into a one-constraint map, so the later wins
(`mycelium-blackboard/src/lib.rs:100-109`). An identical re-proposal reports `Superseded` unless under a lease
(`src/consensus.rs:1967-1969`); the fix is a distinct *already decided* outcome, and must not make a re-proposal
succeed on the raw path, because `try_lock` on a held lock relies on `Superseded`. **Size S each, two PRs.
State: buildable.** **State now: delivered (tier 2 bucket A, #854, one PR of two commits), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER29, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| R11-02: *`eq` and `present` on one key insert into a one-constraint map, so the later wins* — fixed: every constraint on a key holds | `mycelium-blackboard/src/lib.rs:94` `Predicate` now holds `BTreeMap<String, Vec<AttrMatch>>`; `:115` `with` normalises (an `eq` subsumes `present`, one copy of each `eq`, equalities sorted); `:146` `matches` requires all; `:154` `len` counts after normalisation. Test `store::tests::constraints_on_one_key_must_all_hold` (`mycelium-blackboard/src/store.rs:689`): `eq`+`present` either order keeps the equality, two different `eq`s match nothing, the same `eq` twice is one, two predicates saying the same thing compare equal (review nit `35733d3f`). |
| R11-02, the second door the ticket names (`http.rs:67-76`) | `mycelium-blackboard/src/http.rs:67` `build_predicate` builds through the same `eq`/`present` builder, so it inherits the normalisation. No HTTP-level test; the CHANGELOG's *Check* line (`POST /gateway/bb/read` with `eq` + `present`) is a manual check. |
| R11-02, the RPC wire carries the predicate whole (found by enumeration, not in the row) | `mycelium-blackboard/src/rpc.rs:78` `put_predicate` sends one entry per constraint; `:91` `get_predicate` rebuilds through the builder; `rpc.rs:513` `predicate_round_trip` (test-only) used by the same test's round-trip loop (`store.rs:704-706`). Mixed-version limit (an older primary reads two different equalities on one key as the last) stated at `rpc.rs:75-77` and §152. |
| R11-06: *an identical re-proposal … the fix is a distinct "already decided" outcome* | `src/consensus.rs:349` `ConsensusResult::AlreadyDecided { slot, ballot }`; `:4324` `live_decision_refusal` returns it when the live decision's digest is the caller's raw value's, `Superseded` otherwise. Called at every live-decision stop: `propose_inner` `:2026`, `:2121`, `:2257` and `cross_propose_inner` `:3516`, `:3728`. Test `lib_tests::an_identical_reproposal_is_already_decided_not_superseded` (`src/lib_tests.rs:9584`): `Committed`, then `AlreadyDecided`, then a different value `Superseded`. Only `cluster_propose` (`propose_inner`) is exercised; the two `cross_propose_inner` sites have no test. |
| R11-06: *must not make a re-proposal succeed on the raw path, because `try_lock` on a held lock relies on `Superseded`* | `AlreadyDecided` is not `Committed` (doc `src/consensus.rs:340-348`; the same test asserts `!Committed`). Every reader maps it as `Superseded`: `src/agent/consensus_handle.rs:87` (`receipt_from` → `CommitError::Superseded`), `:485` (`consistent_set`), `:595` (`distributed_lock`, so `try_lock`, `src/agent/lock_service.rs:81`), `:713` (`elect_leader_with`, observed leader); `src/agent/electorate.rs:938`, `src/agent/fleet_history.rs:354`, `src/agent/http/overlay.rs:343`, `:424` (`409 superseded`), `src/agent/migration.rs:365`. Held-lock refusal still pinned by the pre-existing `lock_service::tests::lock_times_out_while_held` (`src/agent/lock_service.rs:220`). The new test's doc comment (`lib_tests.rs:9580-9582`) names a `consistent_set` control the test body does not run. |
| The moved pin, in the open | `agent::consensus_handle::tests::test_leased_commit_renewal_and_supersession` (`src/agent/consensus_handle.rs:969`, assertion at `:991-1000`) now asserts `AlreadyDecided` for a permanent slot's same-value re-proposal (read `Superseded` before). A leased same-value re-proposal is still a renewal (`:977-981`). |
| *Size S each, two PRs* | **Deviation:** one PR (#854), one commit per ticket (`5bea5c69` R11-02, `477d36ba` R11-06), per §8's agreement of 2026-11-28 (tier 2 in four PRs, one commit per row). |
| Compatibility | `docs/guide/deprecations.md:6655` §152 (predicate; RPC mixed-fleet limit; compiler silent) and `:6672` §153 (`AlreadyDecided`; `ConsensusResult` is `#[non_exhaustive]`). CHANGELOG 2.41.0 entries for both. |
| Feature pages (rule 5) | `docs/features/blackboard.md:53-54`; `docs/features/consensus-electorates.md:55-57`. Both agree with the code. |

#### ER30 · The wiki's revisions and schema evolution *(R6-01, R6-03; with R6-04, R6-08, R6-09)*

A wiki read resolves each id to its newest object before the manifest commits (`mycelium-wiki/src/fs.rs:263-267`),
against `fs.rs:15-17`. A rename whose destination cannot be set removes the source and returns `Ok`
(`src/schema_evolution.rs:141-144`), against the module's "detect, do not guess"; a rename onto an existing
destination overwrites it. **Size M. State: buildable; R6-01 is the correction of D6.** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built,* by decision D6: a revision-consistent read on `FsStore`.

**ER30, closed on evidence (2026-12-05; PR #851, merged `88b8866e`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| *A wiki read resolves each id to its newest object before the manifest commits (`fs.rs:263-267`), against `fs.rs:15-17`* (R6-01), by D6: *the claim at `fs.rs:15-17` and `store.rs:117` is corrected* | `mycelium-wiki/src/fs.rs:18-26` (module doc: not a snapshot across sections; `GitStore` atomic per commit, a curator's edit a commit per section); `mycelium-wiki/src/store.rs:26-34`, `:73-75` (`read`), `:112-113` (`write_page`), `:126-127` (`write_pages`); `mycelium-wiki/src/model.rs:28-30` (`Manifest`). No behaviour change, as D6 decided. |
| D6 pin: a page read can join sections from different revisions | Tests `a_page_read_returns_each_section_at_its_newest_version_not_a_snapshot_across_sections` (`mycelium-wiki/src/fs/tests.rs:470`), and for `GitStore` (review round 1) `a_page_read_between_two_curator_section_writes_is_half_applied` (`mycelium-wiki/tests/git_store.rs:1029`). |
| D6: *a revision-consistent read goes under Not built* | *Not built*, as decided: `docs/features/wiki-substrate.md:97`; also stated at `fs.rs:23-24` and `store.rs:29`. |
| *A rename whose destination cannot be set removes the source and returns `Ok`* (R6-03): reported, source kept | `src/schema_evolution.rs:170` `apply_rule`, Rename arm (restores the source and returns `Err` when `path_set` refuses); `MigrationError::RuleConflict` at `:274`, raised by `migrate_value` (`:322`, `:331`). Test `a_rename_whose_destination_cannot_be_set_keeps_the_source_and_is_reported` (`schema_evolution.rs:452`). |
| *A rename onto an existing destination overwrites it* | `apply_rule` returns `Err` when the destination holds a value; tests `a_rename_onto_an_existing_destination_does_not_overwrite_it_and_is_reported` (`:465`), `a_rename_that_fits_still_moves_and_a_missing_source_is_a_no_op` (`:510`), `a_rename_into_its_own_child_moves_it_there` (`:578`). |
| (PR) a `Default` under a scalar, an array or a non-object root is a `RuleConflict` | `apply_rule` Default arm; tests `a_default_under_a_scalar_is_reported_not_skipped_silently` (`:501`), `a_default_on_a_non_object_root_or_under_an_array_is_a_conflict` (`:568`). |
| (PR) `try_apply_rules` applies all the rules or none; `apply_rules` skips a conflicting rule | `schema_evolution.rs:214` `try_apply_rules` (works on a clone), `:229` `apply_rules`; test `a_conflict_reports_its_rule_and_leaves_the_value_as_it_was` (`:480`). |
| (PR) `migrate_payload` counts a `RuleConflict` on `schema_mismatch` | `src/agent/mod.rs:1608`. *Unverified by test:* the only tripwire test, `test_wsf_migrate_payload_composes_chain_or_detects_no_path` (`src/lib_tests.rs:10053`), covers `NoMigrationPath`, not `RuleConflict`. |
| *String-to-integer migration goes through `f64`* (R6-04): an integer string coerces to an exact integer, `"+42"` included | `schema_evolution.rs:144` `coerce_number`; tests `an_integer_string_coerces_to_that_integer_exactly` (`:520`), `a_plus_signed_integer_string_is_an_integer_too` (`:551`), `number_coercion_edges_are_pinned` (`:557`); the existing coercion test's assertion changed from `12.0` to `12`. |
| *`list_schemas` returns migration records* (R6-08); `migrations/` ids reserved | `mycelium-core/src/schema_handle.rs:173` (filter), `:220` `MIGRATIONS_PREFIX`, `:222` `is_reserved_id`, used by `get_schema` (`:157`) and `validate_schema_id` (`:230`, called by `publish_schema` `:122` and `force_publish_schema` `:147`). Tests `list_schemas_leaves_out_the_migration_registrys_records` (`src/agent/schema_handle_tests.rs:153`), `a_schema_id_under_migrations_is_refused_and_not_read` (`:168`). |
| *An identical wiki rewrite publishes a new revision* (R6-09): it publishes nothing | `mycelium-wiki/src/fs.rs:305-313` `force_write` returns the head's version when it already holds the bytes; used by `write_page` (`:462`, `:469`). Test `an_identical_rewrite_publishes_no_new_version` (`fs/tests.rs:496`). Scope: `write_page` (and the default `write_pages` loop); a CAS `write_section`/`update_manifest` of identical bytes on `FsStore` still publishes a version (`write_object_cas`, `fs.rs:281`). |
| (PR, review round 1) `MigrationError` is `#[non_exhaustive]` | `schema_evolution.rs:261`. |
| Documents | `docs/features/wiki-substrate.md:59-66`, `:97`; `docs/guide/12-schema-lifecycle.md:230`, `:321`, `:326-330`; `docs/wiki/dev/companions/wiki.md:22-27`; `docs/wiki/dev/.log/2026-11-28-er30-wiki-reads-and-migrations.md`. Registry: no entry changes (PR states none exists for schema evolution). |
| Compatibility | `docs/guide/deprecations.md` §140 (`:6342`), table row `:94` (a source break for an exhaustive `match`); CHANGELOG 2.41.0 entry and upgrade-note line. |

#### ER31 · The governors *(R9-03, R9-06; with R9-10)*

`apply_fleet` merges only the fields an intent names, so a narrower intent leaves the old ones applied
(`src/agent/tuning_governor.rs:374-391`; the timing governor the same), against `docs/operations/tuning.md:129-131`.
`diagnose_fleet` escalates every conflicting group on the aggregate flap count (`emergent.rs:1146-1160`). An
inverted membership band is accepted by both publishers, and since any member can write the key, the readers
should reject it too. **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closed on evidence below (2026-12-05).** *Not built* (stated in #853): the `membership_flaps` gauge and `/stats` stay fleet totals; **a forged inverted intent ungoverns a group**, as a forged tombstone would — the intent is an unsigned record.

**ER31, closed on evidence (2026-12-05; PR #853, merged `8fb854b4`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| R9-03: *`apply_fleet` merges only the fields an intent names, so a narrower intent leaves the old ones applied*, against `tuning.md:129-131` | `TuningGovernor::apply_fleet` (`src/agent/tuning_governor.rs:382`) writes every unpinned param, unnamed ones to `NO_FLOOR`/`NO_CEIL`/ratchet off, and the switch to `enabled.unwrap_or(true)`; local pins skipped. Test `a_narrower_fleet_intent_lifts_the_fields_it_no_longer_names` (`:628`). |
| *The timing governor the same* | `apply` (`src/agent/timing_governor.rs:96`): a `0` or out-of-bound field is stored as `0` (use config) (`:102-108`). Test `a_narrower_timing_intent_returns_the_unnamed_field_to_the_baseline` (`:159`). |
| R9-06: *`diagnose_fleet` escalates every conflicting group on the aggregate flap count* | `diagnose_fleet` (`src/agent/emergent.rs:1173`) escalates on `g.flaps`; `FlapTracker::flapping_by_group` (`:429`); `GroupStatus.flaps` (`:807`); filled per group in `compute_fleet_snapshot` (`:943-947`) from `membership_flaps_by_group` (`src/agent/mod.rs:1151`, a papaya map, no lock), written by the detector loop (`emergent.rs:1028-1043`). Test `only_the_flapping_group_is_escalated_to_a_thrash` (`:2029`). The test sets `flaps` directly; that the detector loop fills it is by reading. |
| R9-10: *an inverted membership band is accepted by both publishers* | `MembershipIntent::band_is_valid` (`src/agent/membership_governor.rs:59`); `publish_membership_intent` returns `false` (`:430-435`); `POST /gateway/govern/membership` answers 400 (`src/agent/http/govern.rs:794`). Tests `an_inverted_membership_band_is_refused_and_read_as_absent` (`membership_governor.rs:497`) and `test_gateway_govern_publish_and_snapshot` (`src/agent/http/http_tests.rs:2381`, the 400 at `:2429`). |
| R9-10: *since any member can write the key, the readers should reject it too* | Every reader of `sys/govern/membership/` (by `git grep MEMBERSHIP_PREFIX`) checks the band: the governor `converge` (`membership_governor.rs:279`), the governed-group check `fresh_intent_groups` (`:103`), `detect_governed_group_conflicts` (`emergent.rs:126`), `governed_group_statuses` (`:822`), `declared_electorate_min` (`src/agent/helpers.rs:109`). The same test covers all but the governor. The governor's count `membership_intents_inverted` (`membership_governor.rs:282`, on `/stats` at `src/agent/http/node.rs:210`) is by reading: no test asserts the counter. |
| Rule catalogue | `membership.governed` is revision 4 (`src/rules.rs:76`, summary `:84`); `rule-catalogue.md:18` and `.json` agree. |
| Owner-signed inventory | `docs/wiki/dev/owner-signed-records.md:230-232` updated for the three intent records. One citation has drifted by a line: the drain is at `membership_governor.rs:353`, the page says `:352`. |
| Compatibility | `deprecations.md` §149 (table row `:103`, entry `:6573`); CHANGELOG 2.41.0 `:1228`. Stated *not built* (PR body): the `membership_flaps` gauge and `/stats` stay fleet totals; a forged inverted intent ungoverns a group, as a forged tombstone would. |
| Documents (rule 5) | `docs/operations/tuning.md:132-135`, `docs/features/governed-membership.md` (two new bullets), `docs/operations/diagnostics.md`. `docs/features/adaptive-stability.md`, the governors' page, is unchanged; it makes no claim the change contradicts, but the PR does not state the rule-5 exception for it. |

#### ER32 · The evidence readers *(R7-02; with R7-08, R22 omitted provenance, R22 field equality)*

`chain_rows` joins on `operation_id` and never reads `attempt_id` (`src/closure.rs:232-248`), against the module's
"same attempt"; production executions are captured, not reconstructed, which is why this is medium. A record's
`index` is a count of accepted records, so one unparsed line mis-indexes a file. In replay, `attributable` looks
only at the inputs still present (`mycelium-core/src/decision.rs:672-674`) — latent, since nothing sets
`inputs_dropped` today — and `compare` uses a display string that loses field boundaries (`:664-666`).
**Size M. State: buildable; a third "indeterminate" outcome would change `explain`'s JSON.** **State now: delivered (tier 2 bucket A, #854), released in v2.41.0; closed on evidence below (2026-12-05).**

**ER32, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| R7-02: *`chain_rows` joins on `operation_id` and never reads `attempt_id`* — join on the attempt | `src/closure.rs:249` `chain_rows` builds the captured `(operation_id, attempt_id)` set (`:255-257`) and reconstructs a record only when its pair is in it (`:263`); a record of the operation under another attempt is counted (`:264`, `other_attempt`). A record naming no attempt joins only a captured one naming none (`:251`). Test `closure::tests::a_record_of_another_attempt_of_the_operation_is_not_reconstructed` (`src/closure.rs:873`): the retry under `op-1/2` is not in the chain, `counts.other_attempt` is 1. The no-attempt-joins-only-no-attempt case has no test of its own. |
| R7-02, the count surfaced to the reader | Text: `src/closure.rs:303-305`; JSON `counts.other_attempt`: `:329`. Golden `tests/fixtures/cli/explain-correlation.json:5` (`other_attempt: 0`), checked by `cli_json::explain_a_correlation_and_a_closure_as_json_match_their_goldens` (`tests/cli_json.rs:128`). The text summary at `:295` still says "reconstructed by operation id", though the join is now on both ids. |
| R7-08: *a record's `index` is a count of accepted records* — make it the position | `src/closure.rs:153` `add_trace` passes the line's enumerate position `at` (blank lines counted, `:155-157`); `:171` `add_journal` passes the frame's. Test `closure::tests::a_records_index_is_its_position_in_the_file` (`src/closure.rs:892`): an unparsed line or frame before a record leaves its index at 1. |
| R22 omitted provenance: *`attributable` looks only at the inputs still present* | `mycelium-core/src/decision.rs:677` `attributable` is false when `completeness.inputs_dropped > 0`; `:689` new `indeterminate`; `compare` classifies at `:743-750`. Test `decision::tests::a_divergence_on_a_record_with_dropped_inputs_is_indeterminate` (`:1132`). |
| R22 field equality: *`compare` uses a display string that loses field boundaries* | `mycelium-core/src/decision.rs:695` `canonical_fields` (the tuple); `compare` (`:737`) compares it at `:742`; `canonical` stays the display. Test `decision::tests::the_comparison_keeps_the_tuples_field_boundaries` (`:1117`): `("x \| y","z")` vs `("x","y \| z")` is one divergence. |
| *A third "indeterminate" outcome would change `explain`'s JSON* — built additively, within `/1` | `Divergence::indeterminate` (`decision.rs:711`), `Comparison::indeterminate` count (`:724`), `Comparison::reproduces` false on any indeterminate (`:730-731`, fails closed); `explain_json` per step `:938` and in counts `:956` (step classification `:825`). Goldens `tests/fixtures/cli/explain.json:3`, `explain-target.json:3` (commit `50f006d2`), checked by `cli_json::explain_a_trace_as_json_matches_its_golden` (`tests/cli_json.rs:112`); schema text `docs/reference/cli-json.md:72-79`, `:96-98`. The text form of `explain` (`decision.rs:852`) does not print an indeterminate count. |
| The one production caller of `compare` names it | `src/faults.rs:1540` (compare), `:1554-1558` count and label an indeterminate divergence (review nit `bb42ac02`; no test asserts the string, as its commit says). |
| Latent: *nothing sets `inputs_dropped` today* | Still true at main: `inputs_dropped` is set only through the builder `decision.rs:225` and tests; no recorded trace changes (CHANGELOG says so). |
| Compatibility | `docs/guide/deprecations.md:6692` §154 (all four changes; a `Divergence`/`Comparison` literal breaks at compile). CHANGELOG 2.41.0 entry. |
| Feature pages (rule 5) | `docs/features/causal-records.md:63-64`; `docs/features/rule-catalogue-and-decision-trace.md:55-56`. Both agree with the code. |

#### ER33 · The simulator's adapters *(R10-06; with R10-08, R10-09)*

The draw counter lives in a `Seams` the core adapter rebuilds on every call
(`mycelium-core/src/sim_seam.rs:481`), so each named stream yields one value per seed. A fix changes every seeded
draw, so the seed-recorded corpora are re-recorded. A bundle written into a used directory keeps the old witness
(`mycelium-sim/src/bundle.rs:144-173`) — replace coherently; refusing a non-empty directory would break the
project's own corpus re-record. Recorded text is written raw (`trace.rs:113-125`); refuse at write. **Size M.
State: buildable.** **State now: partly delivered (tier 2 bucket A, #854): R10-08 and R10-09, released in v2.41.0; closed on evidence below (2026-12-05).** *Not built:* R10-06, the draw counter — built in #854 and taken out again before merge (`ace5e286`: CI's co-op `--faults replay` step diverged on timer order), so no seed-recorded corpus was re-recorded (`deprecations.md` §155).

**ER33, closed on evidence (2026-12-05; PR #854, merged `89bb13ca`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**

| Promise | Delivered by |
|---|---|
| R10-06: *the draw counter lives in a `Seams` the core adapter rebuilds on every call* — move it so each draw of a named stream differs; amended by the urgent plan's §14 (2026-11-28): *R10-06 is built and the seed-recorded corpora re-recorded in the open* | ***Not built.*** At main the counter is still `Seams::rng_seq` (`mycelium-sim/src/seams.rs:195`, used at `:232`) and `sim_seam::installed::with_seams` builds a fresh `Seams` per call (`mycelium-core/src/sim_seam.rs:522`), so each named stream yields one value per seed. Built in `ff18e65e`, taken out in `ace5e286` after review round 1: with the counter in `Sources` CI's `mycelium test --faults replay tests/fixtures/units/coop` diverged on timer order 3 of 3 runs. Stated in PR #854's *Not built*, §155 (`docs/guide/deprecations.md:6723-6727`), `docs/features/replay.md:51-54`, and `docs/wiki/dev/.log/2026-11-28-er33-simulator-adapters.md:40-45`. The planned test (`a named stream draws a new value each call`) is not committed. |
| R10-06: *the seed-recorded corpora are re-recorded* | ***Not built*** (follows from the above). The scenario-A corpus re-recorded in #854 (`mycelium-sim/…/scenario-a-wal-snapshot`, `18f3571d`) is ER11's F3 sibling, not R10-06. |
| R10-08: *a bundle written into a used directory keeps the old witness — replace coherently; refusing a non-empty directory would break the corpus re-record* | `mycelium-sim/src/bundle.rs:154` `Bundle::write` removes `witness.json` and `KNOWN_ATTACHMENTS` (`:162-168`) and `initial/`, `inputs/` (`:169-175`) before writing; other files are left; not atomic (doc `:146-153`). Test `bundle::tests::a_bundle_written_over_a_used_directory_replaces_it` (`bundle.rs:581`). A used directory is not refused, as the row requires. |
| R10-09: *recorded text is written raw; refuse at write* | `mycelium-sim/src/trace.rs:181` `Trace::try_to_text` refuses a `\n`, `\r` or `\t` in node, stream, request or result as `TraceError::Unwritable { seq, field }` (`:249`); `Bundle::write` writes through it before touching the directory (`bundle.rs:155`); `to_text` (`trace.rs:194`) unchanged. Test `bundle::tests::a_trace_that_cannot_be_written_as_lines_is_refused_at_write` (`bundle.rs:605`; asserts the write is `Err`, not the variant). |
| Extended later | ER45 (bucket K, #863, "extends ER33"): `mycelium-core/src/sim_seam.rs:804` `next_deadline`, test `a_replayed_ticker_keeps_tokios_next_deadline_rules` (`:1874`); its closure is ER45's (§9, bucket K, ER45's *State* line). It does not touch R10-06. |
| Compatibility | `docs/guide/deprecations.md:6715` §155 (R10-08, R10-09; "Not changed: R10-06"; an exhaustive `match` on `TraceError` breaks). CHANGELOG 2.41.0 entry covers R10-08 and R10-09 only. |
| Feature page (rule 5) | `docs/features/replay.md:45-46` (bundle and trace) and `:51-54` (R10-06 *Not built*). Agrees with the code. |

### Tier 3 · Low: batches

- **ER34 · wire-check's readings** *(R7-05, R7-06)* — the presence floor and the type-cross error, read against
  D17. A warning is the better target for R7-06 than silencing the error. **State: buildable (D11).** **State now:
  built (PR #975, `er34-37-refusals`, released in v2.43.0); closed on evidence below, with ER37.**
- **ER35 · Sentences that over-claim** *(R7-10, R8-08, R9-09, R10-04, R13-04, R13-08 and its R19 extension, R18-01,
  R22 deleted prompt)* — each is a document or doc comment that promises more than the code does; correct the
  sentence, and for R10-04 state the contract (D12). **State now: delivered (PR #969, `er35-overclaims`, released in v2.43.0);
  closed on evidence below (2026-12-12, read at the branch).** R10-04 changed the code to the contract (§215); the
  rest are corrected sentences. Also taken in: R26's chapter-24 item (§9), already delivered by #898.

  **ER35, closed on evidence** (rule 2, each promise beside what delivers it; every ticket re-read against `main`
  `6d5cd9d9` first — none was already fixed except R26's).

  | Promise | Delivered by |
  |---|---|
  | R7-10: *a condensation's class is its sources' class at every later read* — narrow it, or refuse an `at_ms` before the newest source | Narrowed (the plan's cheaper resolution, no refusal): `src/knowledge/selection.rs:42-49` (module doc: the *verdict class* stays the sources' while current; the standing expires on its own `at_ms` or its oldest ancestor's, whichever first — never fresher, not always as fresh), `SubjectMismatch` and `UnusableTime` docs; `docs/features/context-selection.md:64-69`; `docs/guide/23-knowledge.md:195-199`. Code read: `standing_of` returns the record's own `Expired` before the ancestry walk; `usable_time` does not compare with the sources. Sibling (every `DerivedFrom` record) is covered by the same `standing_of` sentence. |
  | R8-08: *AgentFacts `max-age` ignores the fields' ages* | Doc: `mycelium-agentfacts/src/http.rs:6-11` (module) and `serve_domain`'s doc; `docs/features/agentfacts.md:48-52`; `mycelium-agentfacts/README.md:61-62` — on `domain.json` `max-age` bounds the cache, a field can be nearly 2×`ttl_secs` old, age fields by `issued_at_ms`. `agent-facts.json` is built per request, so its header is its bound (sibling, consistent). ***Not built:*** a `max-age` reduced by the oldest field's age (a behaviour change no decision takes). |
  | R9-09: *a span's parent is paired with the child's trace*; the page says *a parent named across runs is an attribute, not a link* | Doc: `RecordSpan::parent_span_id` (`src/span_export.rs:242-249`), `docs/features/span-export.md:82-85`, `docs/guide/19-replay-and-simulation.md:293-295` — a correlated record's parent is linked in its own trace unchecked; a cross-run parent is a missing parent in a viewer; the hash is in `mycelium.parent`. Sibling: evidence spans (`from_evidence`) take the same path — the sentence is on the shared method. ***Not built:*** a parent lookup or an OTel span link (§6.1: a stateless span cannot know its parent's correlation). |
  | R10-04: *wired dispatch and demand ignore the caller's `max_age`*; D12: *every local entry point; not gossiped*; ER15's *Not built*: `watch_capabilities`, `watch_wiring`, `watch_demand`, a group's `requires` | Built. One rule, `past_max_age` (`src/agent/capability_ops.rs:294`), read by `resolve_for_caller` (`capability_handle.rs:149`), `resolve_filter_at` (`capability_ops.rs:340`), `wiring_snapshot` for `cap/` and `gcap/` (`wiring.rs:120`, `:146` — so `resolve_wiring`, `resolve_wiring_with_locality`, `watch_wiring`, `signal_wired_via`, `signal_wired_via_locality` and the group `requires` evaluation), `demand_snapshot`'s providers (`demand.rs:75`, `:88`; the demanding side keeps its requirement's freshness) and `watch_capabilities`' re-read (`capability_handle.rs:248`). Wakes at the bound: `watch_capabilities` (`:217-219`), `watch_wiring` (`:524-529`), `watch_demand` (`:621-627`), the group loop (`emergent_groups.rs:500-508`). Tests (`src/agent/watch_expiry_tests.rs`): `every_snapshot_entry_point_honours_the_filters_max_age` (`:263`) and `every_standing_watch_follows_its_filters_max_age` (`:303`), each seen failing first. Contract stated on `CapFilter::max_age` (`src/capability.rs:84-103`), `with_max_age`, `CapabilityGroupDef::requires` (`:240-252`), `docs/features/capability-discovery.md:71-77`. |
  | R10-04 / D12: *a group's `requires` honours `max_age`* | ***Not reachable, stated:*** a member reads its group's `requires` from `cap-group/{group}` decoded (`emergent_groups.rs:229-244`) and `max_age` is `#[serde(skip)]` (D12: not gossiped), so no filter there carries one; the evaluation and the wake honour it should one ever arrive locally. Pinned: `a_groups_requires_carries_no_max_age_to_its_members` (`:332`, a contract pin, passes before and after). |
  | R13-04: *the mesh source reports a transport error as not held* — partly by design (`stem.rs`'s pinned no-backoff) | Doc (no behaviour change; the no-backoff rule stays): `BlobFetcher`'s doc (`mycelium-wasm-host/src/http_source.rs:54-58`), `MeshRangedFetcher` (`mesh_source.rs:143-146`), `StageOutcome::NoHolder` (`http_source.rs:427-429`, "nothing was attempted" → "nothing was staged"), `try_stage`'s doc, `StageBackoff` (`stem.rs:725-728`). Sibling `MeshArtifactSource::prefetch` already returns a documented `bool`; `pull_artifact`'s doc already names the timeout. ***Not built:*** a distinct outcome for a timed-out holder (the ticket's criterion 2, a decision). |
  | R13-08 + R19 extension: *a zero-length range returns `Some(empty)` unchecked* on HTTP, mesh and object store | Doc on the trait every one implements: `RangedBlobFetcher` (`http_source.rs:69-72`) — a zero-length range is no presence check; ask `size`. The three early returns (`http_source.rs`, `mesh_source.rs`, `object_store_source.rs`) unchanged; no caller in the crate asks for zero bytes. |
  | R18-01: *every stem supervising the band counts the same departure* (`metrics.md`) | Doc: `docs/operations/metrics.md:231` (per stem; counted only by a stem whose round saw the band above its ceiling within 20 s, four advertise intervals; correlate by band, provider and time), `docs/operations/capability-lifecycle.md:206-210`, the wiki's `owner-signed-records.md:245` row. Code read: `DepartureWatch::observe` forgets a band after `DEPARTURE_WINDOW` (`provisioner.rs:1707`, `:1726`). Not a counter change, so nothing here for ER36. |
  | R22 deleted prompt: *the skill becomes unreachable once capability entries expire (≤30 s)* | Doc: `LlmHandle::delete_prompt` (`src/agent/llm_handle.rs:191-197`), `mycelium-ts/src/prompt_skill.ts:174-178`, `mycelium-py/src/mycelium/prompt_skill.py:151-156`, `docs/features/llm-prompt-skills.md:35-37`, `docs/guide/05-skills.md:229`, `:236-239` — the advertisement lives with the serving handle; calls answer `template_not_found` (`src/agent/llm.rs:432`). ***Not built:*** withdrawing the route on delete (a behaviour change). |
  | R26, into ER35: *chapter 24's award example neither compiles nor uses the verified planner* | Already delivered by #898 (`e3119c1b`): `docs/guide/24-commitments.md:98-105` quotes `mycelium-commitment/tests/guide_award.rs`, which compiles and runs it with `plan_award_verified`. |
  | Compatibility | `docs/guide/deprecations.md` §215 (R10-04 only; the rest change no behaviour); CHANGELOG `[2.43.0]`, *Changed* and *Documentation*. |
  | Review round 1 (#969), finding 1: *a group projection flaps under a short `max_age`* (`gcap/` is rewritten every 60 s) | `group_bound_ms` / `past_group_max_age` (`src/agent/capability_ops.rs`): a `gcap/` entry is judged against `max(max_age, 2 × its refresh interval)`, in `wiring_snapshot`, `demand_snapshot` and every `gcap/` wake through `next_freshness_change_ms`; `cap/` strict. Tests `a_group_projection_is_judged_against_twice_its_own_cadence`, `a_group_projections_wake_is_at_its_widened_bound` (`src/agent/watch_expiry_tests.rs`), each seen failing first. Stated in §215, CHANGELOG, `CapFilter::max_age`, `capability-discovery.md`. |
  | Round 1, finding 2: *capauthz is enforced only in `resolve_for_caller`* (pre-existing; the docs promise every resolver) | ER35 PR B (#971, `deprecations.md` §216): closed in its own table below. |
  | Round 1, findings 3–6 | The max_age tests stamp ages with explicit HLCs (`put_stamped`); `stem.rs` "for as long as it is a candidate"; R7-10 "oldest ancestor's"; `duration_ms` saturates (`a_huge_max_age_saturates_and_drops_nothing`, seen failing first). |
  | Round 1, the R7-04 sibling found while reviewing #967: *`watch_capabilities`' un-raced send parks the task past shutdown* | Every send in `watch_capabilities` races `await_shutdown`, biased (`src/agent/capability_handle.rs`). Test `a_full_capability_watch_ends_at_shutdown_and_sends_nothing_more`, seen failing first (70 events after the signal, not 64). `watch_wiring`, `watch_demand`, `watch_requirement` publish on a `watch` channel (no await) and the group `requires` loop sends nothing, so none has the shape. |
  | Lock-order table | No `Mutex`/`RwLock` added. |

  **ER35 PR B, closed on evidence** (#971, 2026-12-12; read at `main` `719d08f5` by the release's reviewer). One gate,
  `AuthzRead` (`src/agent/capability_ops.rs`): `Door::Caller` counts and warns, `Door::Background` applies the rule silently.

  | Promise | Delivered by |
  |---|---|
  | *capauthz at every resolver door* (round 1, finding 2) | `AuthzRead::admits`, read by the shared resolver (`resolve_filter_against_kv`, `resolve_filter_admitted_at`, `resolve_filter_in`: the gateway's lookups and the LLM bridge in `http/caps.rs`, `/a2a`, sharding in `service_handle.rs`, the requirement watch, opacity), `wiring_snapshot` for `cap/` and each `gcap/` contributor (so `resolve_wiring` and wired dispatch), `demand_snapshot` (and `GET /gateway/demand`), `watch_capabilities`' re-read (`capability_watch_view`), `suggest_leader_with_requirements`, the state machine's Planning gate, the membership governor for peers and this node (`eligible_set`), the coverage-gap detector (`emergent.rs`), the group `requires` loop and the A2A card (`card_skill_ids`). Tests (`src/agent/capauthz_door_tests.rs`, under `compliance`): `a_policy_signed_by_a_configured_authority_is_applied_at_every_door`, `this_node_without_the_role_is_not_eligible_for_a_governed_group`, `the_a2a_card_leaves_out_a_skill_only_a_refused_provider_serves`, `a_leader_suggestion_counts_a_refused_advertiser_once`, `the_planning_gate_is_a_caller_facing_door`; each seen failing first (commits `e8862ea7`, `c3202563`). |
  | Only a policy signed by a configured capauthz authority reaches the doors beyond `resolve` | `CapAuthzAuthorities`, `with_capauthz_authorities`, `set_capability_authz_signed`; an unsigned, member-signed, future-dated or copied policy applies at `resolve` only and is counted on `cap_authz_unsigned_policies`. Tests `a_policy_signed_by_a_members_own_key_reaches_resolve_only`, `with_no_authorities_configured_every_door_behaves_as_main`, `an_unsigned_policy_applies_at_resolve_only_and_is_counted`, `a_future_dated_policy_is_refused_and_counted`, `a_signed_policy_copied_to_another_path_does_not_verify`, `a_watch_reread_matches_resolve_under_an_unsigned_policy`. |
  | Counted at caller-facing reads only, once per refused advertiser | `AuthzRead`'s `Drop` (`Door::Caller` only; one warning per 10 s). Test `a_background_read_counts_nothing_and_a_caller_read_counts_each_refusal_once`. |
  | Compatibility, rule 5 | `docs/guide/deprecations.md` §216; CHANGELOG `[2.43.0]`; `docs/features/capability-discovery.md`. |
  | *Not built* (§216) | R2-1, replay: an older authority-signed policy can be written back over a newer one. R2-2, tombstone: deleting the policy opens every door again (absent means open). Neither is a regression: every door beyond `resolve` was ungated before. |
- **ER36 · Diagnostics and counters** *(R11-08, R11-09, R12-08 and its R21 second site, R12-09, R14-07, R15-02 with
  R16, R19 delayed markers, R20 host instantiation counter)* — a figure or a message that misleads an operator;
  nothing runs wrongly. `WriterEntry` has carried a `connected` flag since B1 and `connected_peers` does not read
  it.
  **State now: built (PR #970, released in v2.43.0); closed on evidence below, with R27's metrics items.**
- **ER37 · Refusals at the door** *(R8-07, R14-08)* — `validate()` accepts `swim_gossip_updates` of 0 and 1; the
  loader accepts `while_live` qualifiers and unknown keys the stem ignores. **State now: built (PR #975, `er34-37-refusals`,
  released in v2.43.0); closed on evidence below, with ER34. #975's two *Not built* items (the other unit-file sections; the
  reviewer rule outside the type-cross) built in its follow-up, PR #976 (`unit-file-unknown-keys`, released in v2.43.0);
  closed in their own table below.**
- **ER38 · Small fixes** *(R6-07, R7-04, R9-04, R9-05, R9-07, R9-11, R10-10, R11-05, R11-12, R11-13, R12-05,
  R12-07, R13-06, R14-05, R14-06)* — each a few lines with its own test; R12-05 is the doc correction and the pin of D5.
  **State now: built (PR A #967, PR B #968), released in v2.43.0; closed on evidence below.**

**ER38, PR A (the core crate), closed on evidence (2026-12-12; branch `er38-small-fixes`; rule 2, each promise beside
what delivers it).** Split by size: R7-04, R9-05, R10-10, R11-05 and R12-05 here; R6-07, R9-04, R9-07, R9-11, R11-12,
R11-13, R12-07, R13-06, R14-05 and R14-06 in PR B (the companions and the example), closed in its own table.

| Promise | Delivered by |
|---|---|
| R7-04: *select on cancel around the send and before each re-scan; keep send-before-tombstone* (the verification's criteria), and the sibling: *the blocked drain does not observe `shutdown_rx` either* | `src/agent/mailbox.rs:365` `drain_or_stop` races each `drain_prefix` against the cancel and `shutdown_rx.wait_for` (biased, cancel first); all three drains of `mailbox_task` go through it (`:343`, `:352`, `:355`). `drain_prefix` is unchanged, so send-before-tombstone holds and the abandon points are its two awaits. Tests, seen failing first (`second` was handed over): `a_dropped_handle_stops_a_watcher_blocked_on_a_full_channel` (`:583`; also that the undelivered event reaches the next owner) and `shutdown_stops_a_watcher_blocked_on_a_full_channel` (`:604`). The acked sink shares the loop. |
| R9-05: *the spans and both drop deltas are gone for good … document which behaviour* | `src/span_export.rs:341` `collect` reads the journal page first (`:345`) and returns its error before draining the tap or advancing `seen_dropped`; doc on `collect` says so; `Collected` unchanged. Test `a_failed_journal_read_keeps_the_tap_and_the_drop_counts_for_the_next_call` (`:834`), seen failing first (`(0, 0)` on the next call). |
| R10-10: *all three local-delivery sites in `ops.rs`*; *keep apply-then-WAL without blocking emit*; #967's review round 1: *match the receive path — evidence for a claimed reply, the spawned append for control kinds and `rpc.result`, the same TTL; one shared helper* | Five sites at main, not three: `mycelium-core/src/ops.rs` `emit_signal`, `emit_signal_control`, `emit_request`, `emit_signal_ordered` and `emit_signal_async` all call `deliver_here(ctx, &sig, claimed)`. It writes evidence for any signal this node admits, a claimed reply included (the boundary is read for one). The evidence goes through `apply_quorum_evidence`, `append_evidence_off_caller` and `gossip_evidence`, and the receive path (`connection.rs`, the `Signal` arm) now calls the same three. The only remaining difference: for any other kind the reader awaits `append_queued` and an emitter uses `append_try`. TTL: both use `default_ttl` (the reader's `max_ttl` *is* `task_ctx.default_ttl`). Tests: `a_local_delivery_writes_its_quorum_evidence` (`emit`, `emit_ordered`, `emit_async`, `Individual(self)`; a refused admission writes none) and `a_claimed_reply_delivered_here_writes_its_quorum_evidence`, both seen failing first. The spawned append for control kinds is not separately tested; it is the receive path's code moved verbatim into the shared helper. |
| R11-05: *a node deleting its own stale key*; the record is soft (`owner-signed-records.md`); #967's review round 1: *without `[persistence]` the stale copy returns from a peer after start; withdraw it whenever it appears, with a tombstone stamped after it* | `src/agent/lifecycle.rs` `advertise_locality`: with no `locality_path`, a watcher on the key (subscribed before the start-time check) calls `withdraw_own_locality` at start and on every later apply; that tombstones a live record at `max(clock, record + 1)` after observing the record's stamp, then queues it to the WAL and gossips it. Tests, each seen failing first: `a_restart_without_a_locality_retracts_the_one_it_left_behind` (persisted state), `a_stale_locality_arriving_after_a_restart_without_persistence_is_withdrawn` (the reviewer's case, a peer copy after start), `a_stale_locality_stamped_ahead_of_this_nodes_clock_is_still_withdrawn` (the tombstone's stamp exceeds the record's). Shutdown needed no change: the `cap/{self}/` sweep already tombstones the key unconditionally. *Not built:* a forged value while a locality **is** configured is still neither detected nor withdrawn (`owner-signed-records.md`); no other start-only self record was found (`grep -n "kv_set" src/agent/lifecycle.rs`; the identity records are rewritten on every TLS start). |
| R12-05 / D5: *the doc comment that says "once exceeded" is corrected, a test pins it, and `max_turns(0)` is documented as the same as 1. No behaviour change.* | `src/agent/state_machine.rs:124` doc; `mycelium-guardrails/src/policy.rs:119` doc and the strength-report clause (`:210`). Pinned by `max_turns_n_makes_turn_n_the_final_answer` (`state_machine.rs:1142`; the plain transition and the grant door `transition_invoking`; 0 and 1 alike; turn 2 of 2 refused) and the clause assertions in `report_tags_each_clause_with_its_tier` (`policy.rs:315`). No `>=` changed. |
| R7-04's acked sink (#967's review round 1, item 5) | `shutdown_stops_an_acked_stream_blocked_on_a_full_receiver` (`src/agent/mailbox.rs`), seen failing with R7-04's race planted out. |
| Known sibling, not this PR | `watch_capabilities` (`src/agent/capability_handle.rs`) has R7-04's un-raced blocked send; fixed by ER35 in #969. |
| Compatibility, rule 5 | `docs/guide/deprecations.md` §213; CHANGELOG `[2.43.0]` *Fixed*; `docs/features/mailbox.md`, `span-export.md`, `signal-mesh.md`, `guardrails.md`; `docs/reference/configuration.md` (`locality_path`). |

**ER38, PR B (the companions and the example), closed on evidence (2026-12-12; rule 2, each promise beside what
delivers it; the core half — R7-04, R9-05, R10-10, R11-05, R12-05 — is PR A's).** Every Rust test below was seen failing
on the unchanged code first. `deprecations.md` §214.

| Promise (the ticket; §2 and the verification notes) | Delivered by |
|---|---|
| R6-07: *`await_ready` can return up to 250 ms past its deadline* — sleep the lesser of the period and the remainder | `mycelium-reason/src/resume.rs:96` `poll_ready` (the loop, factored out), `:112` sleeps `POLL_PERIOD.min(deadline - now)`. Test `resume::tests::the_wait_ends_at_its_deadline_not_a_period_later` (`:126`, paused time: budgets 50, 300, 0 ms end exactly at the budget; a provider seen on the poll at the deadline is returned). Failed first: 250 ms against 50 ms. |
| R9-04: *a range filter keeps only its last bound* — evaluate the list in the reason crate, not by changing core's serialised `CapFilter` | `mycelium-reason/src/route.rs:568` (`eligible_with_fill`): `llm-meta/{model}` resolved by name, a provider kept only when every constraint matches its ad; a missing attribute fails. `ModelQuery`'s doc says so. Test `a_range_on_one_attribute_keeps_both_bounds` (`mycelium-reason/tests/reason.rs:235`; both bounds, and a missing attribute). Failed first: "the lower bound is kept". `eligible_with_fill` is the only reader of `ModelQuery::constraints` (`git grep -n constraints mycelium-reason/src`). Core's `CapFilter::with` still replaces silently for a Rust caller — documented as a builder, not changed. |
| R9-07: *an Ollama error body reads as an idle model* — the probe's `/api/ps` read treats an unusable process-list response as an error, and the refresher keeps the last-good ad | `mycelium-reason/src/ollama.rs:121` (non-2xx → `OllamaError::Http`), a body with no `models` array → `OllamaError::Parse` (`:125-128`); `spawn_meta_refresher`'s `Err` arm already keeps the ad. Test `an_error_from_the_process_list_is_a_probe_error_not_a_cold_model` (`mycelium-reason/tests/ollama.rs:70`; 503 with a JSON body, 200 with `{}`, and an empty list still cold). Failed first. Sibling read: `src/agent/llm.rs:178` checks the status before its `.json()` — not a defect; `/api/show` was already checked (`ollama.rs:149`). |
| R9-11: *a corrected profile publishes the old values* — "a repeated key replaces the earlier value", and the reverse order | `mycelium-reason/src/route.rs:152` `ModelProfile::set`: removes the key from `extra` on every arm; a value of another type for `ctx_window` / `family` clears the typed field. Test `route::tests::a_repeated_reserved_key_replaces_the_earlier_value_in_either_order` (`:1071`). Failed first. *Not built:* a caller writing the public `extra` field directly can still shadow a typed field (`meta_capability` writes `extra` last). |
| R12-07: *a new relative placement path has no disk estimate* — measure the nearest existing ancestor (`std::path::absolute`, as `activation_sandbox.rs` does) | `mycelium-wasm-host/src/resources.rs:54`. Test `resources::tests::a_relative_unborn_placement_path_measures_its_existing_ancestor` (`:98`): it first asserts the working directory's disk measures `Some`, so it cannot pass on `None == None` (review round 1). Failed first, again after that change (the old walk planted and restored). |
| R13-06: *the mesh source cannot fetch an empty artifact* — client-side, with a size probe for the one empty digest (no reply encoding change) | `mycelium-wasm-host/src/mesh_source.rs:238` (`pull_artifact`): an empty reply for `ArtifactId::of(b"")` asks `artifact.size` of the same peer and returns the empty bytes on an eight-byte zero; `MeshArtifactSource::prefetch` and `MeshRangedFetcher::fetch_remote` go through it. Test `a_held_empty_artifact_is_fetched_and_an_unheld_one_is_still_a_miss` (`:455`). Failed first. The precedent for the same convention: `mycelium-reason/src/blob.rs:542` (`MeshBlobStore::fetch`) answers `BlobId::of(&[])` from the address alone, as its docs say (`:376-379`, `:524-527`) — nothing open there. A possible follow-up: `pull_artifact` could answer `ArtifactId::of(b"")` locally the same way, saving the round trip; it is an optimisation, not taken here (it would report a holder that was not asked). |
| R14-05: *a placement-path placeholder is expanded twice* | `mycelium-wasm-host/src/activation.rs:68` `expand`: one left-to-right pass; inserted text is never re-scanned; an unknown `{…}` is left as written. Test `activation::tests::a_placeholder_inside_an_expanded_value_stays_literal` (`:612`). Failed first. Sibling: `activation_sandbox.rs`'s confine paths strip a `{dir}` / `{path}` prefix once — already single-pass. |
| R14-06: *`.rendered` files survive an uninstall* — account for any other user of the path | `mycelium-wasm-host/src/runtime.rs:1223-1225` (`BlobInstalled::uninstall` removes `rendered_path` under the same owner check — the rendered copy derives from the content-addressed path, so it has the placed file's owner); `activation.rs:183` `rendered_path`, used by `render` and the re-probe (`:450`). Test `runtime::tests::uninstall_removes_the_rendered_copy_with_the_placed_file` (`:1557`). Failed first. A failed activation still leaves the rendered copy for the retry, as it leaves the placed file. |
| R11-12: *an example loses its completion marker* — write the marker, then ack | `examples/fluid_pipeline/worker/worker.py:138-139`; the handler's comment corrected. Push mode already writes before `rpc_respond` (`:185-190`). The guide's copy of the loop had the same order: `docs/guide/07-pipelines.md` corrected. Exercised by CI's `afn-smoke` job (`.github/workflows/ci.yml`, `examples/fluid_pipeline/ci_smoke.sh both`), which drives the changed worker in pull and push mode (with an unreachable `POSTGRES_DSN` the aggregate stage skips); it does not inject a failed write, so the reorder itself is shown by reading. The same defect in the Rust co-op examples (review round 1): `examples/coop/src/bin/llm_council.rs` and `llm_council_viz.rs` acked the intake item after ignoring a failed fan-out `ts.put`, losing that lane's work; each now acks only when all three puts succeeded and logs a failed put. Checked by `cargo clippy` of the co-op bins (a unit test of an example bin is not practical) and by CI's `coop-smoke`. Seen, not changed: the synthesizers there ack each partial on arrival and join in memory (`llm_council.rs:207`, `llm_council_viz.rs:473`), so a failed `DRAFT` put loses the joined plan — fixing it changes the join's ack discipline, beyond a small fix. |
| R11-13: *an example's second run reports complete early* — a run id | `examples/fluid_pipeline/coordinator/coordinator.py` `run_id_from_env` / `RUN_ID` (`PIPELINE_RUN_ID`, default a fresh 8-hex id; refused unless `[A-Za-z0-9_-]+`, so never `/` — push mode reads an id as a key's last segment — nor `:`), each article id `{run}:article-NNNN` (`load_articles`); every done count — pull's two, push's progress and total — through `done_so_far` / `count_done`, prefix `pipeline/done/{run}:`, so run `ab` never counts run `ab-cd`'s markers (review round 1). The worker writes `pipeline/done/{id}` with that id unchanged. Test: `examples/fluid_pipeline/ci_smoke.sh` now runs the coordinator twice per mode against the same nodes and workers (`PIPELINE_RUN_ID=smoke-{mode}-{first,second}`) and asserts `2 x ITEMS` done markers after the second — on the old coordinator the second run reuses the first's ids, reports complete at once and leaves `ITEMS`. **Not run fail-first locally:** the smoke starts nodes from a freshly built `three_node_demo`, which this build does not run; CI's `afn-smoke` is the record. *Not built:* the push stage buffers (`pipeline/stage-*/`) are not scoped by run, so a leftover from an aborted run is still drained. Each run adds `ITEM_COUNT` rows to the example's `articles` table (the ids differ per run). |
| Compatibility | `docs/guide/deprecations.md` §214; CHANGELOG `[2.43.0]` *Fixed*. New public: `mycelium_wasm_host::activation::rendered_path` (additive). |
| Feature pages (rule 5) | `docs/features/reason-router.md`, `docs/features/artifact-library.md`, `docs/features/declared-activation.md`; registry entries unchanged (no new feature). |

#### ER36, closed on evidence (2026-12-12; branch `er36-diagnostics`; rule 2, each promise beside what delivers it)

Each test below failed first — on the code before the fix, or with the fix planted out where the test needs a new
item to compile; the commit says which. Compatibility: `docs/guide/deprecations.md` §217; CHANGELOG `[2.43.0]`.

| Promise | Delivered by |
|---|---|
| R11-08: *a cross-group timeout misstates the quorum* — `quorum_required: groups.len()` beside a `votes_last_ballot` that sums votes; sibling: the withheld (`groups.len()`), `ballots_exhausted` and `unrecorded` (`0`) returns of the cross path | `src/consensus.rs` `cross_propose_inner`: `quorum_required` is the sum of `cross_group_quorum(members, fraction)` over the groups, computed before the first early return and passed by every `Timeout` of the path (withheld ×2, `ballots_exhausted` ×4, `unrecorded` ×2, the final one); the empty-groups `Timeout` stays `0` (an empty sum). Doc on `ConsensusResult::Timeout::quorum_required`; `docs/operations/diagnostics.md`. Test `a_cross_group_timeout_reports_the_sum_of_the_groups_quorums` (`src/lib_tests.rs`). |
| R11-09: *a failed connection is listed as connected* — `connected_peers` returns every writer entry; `WriterEntry::connected` exists since B1. Siblings: `gossip_peers_connected` and `cached_connections` | `src/agent/topology.rs` `connected_peers` lists an entry only when `is_live()` and `connected`. The siblings keep counting live writers (dialling included) — a count of writers, not of sockets; their docs corrected (`SystemStats::cached_connections`, `writer::publish_connected_gauge`, `docs/operations/metrics.md`, which also said `/stats` carries `cached_connections`; it does not). Test `a_writer_that_never_connected_is_not_listed_as_connected` (`src/lib_tests.rs`); the merged-pair positive control in `two_meshes_never_learn_each_other` still holds. Review round 1: the federation gate keeps its record of attempts — the crate-internal `GossipAgent::writer_peers` (every writer entry, connected or not), asserted beside `connected_peers` by `assert_never_merged`'s leg 3 and the choreography's rogue-node check (`src/lib_tests.rs`); stale text corrected at `call_cancel_tests.rs`, `docs/wiki/dev/testing/testing.md`, `docs/wiki/dev/security.md`; §217. |
| R12-08: *install progress reports the catalogue estimate* (`runtime.rs`, the component install); R21: *blob reuse reports the catalogue estimate* (the second site) | `mycelium-wasm-host/src/runtime.rs`: `WasmComponentRuntime::install` reports `(fetched, fetched)`, the verified bytes' length; `BlobRuntime::install`'s already-placed branch reports the placed file's length (`0`, unknown, if unreadable). The fresh pulls already reported measured lengths. Test `an_installs_completion_reports_the_bytes_it_has_not_the_catalogue_hint` (hints `0` and `999`). |
| R12-09: *the guardrail report omits planning constraints*; sibling: `PolicyViolation::RequiredCapabilityMissing` names only `ns/name` | `impl Display for CapFilter` (`src/capability.rs`: attribute constraints, `schema_id`, `max_age`; the ranking not shown); used by `mycelium-guardrails/src/policy.rs` `strength_report` and `src/agent/state_machine.rs`. Tests `a_filter_displays_every_constraint_it_matches_on`, `a_missing_required_capability_is_named_with_its_constraints`, `report_names_each_required_capability_with_its_constraints` (guardrails). Review round 1: names and text values quoted (`an_attribute_name_is_quoted_in_a_filters_text`); `src/wire_check.rs`'s `unwired requirement` and `single provider` findings use it (`two_unwired_requirements_on_one_capability_read_apart`); `mycelium-guardrails/CHANGELOG.md` *Unreleased* (text, separator, floor); `docs/features/capability-discovery.md`. |
| R14-07: *a process exit is recorded as a host timeout* — classified by substring of an error carrying stderr; sibling: `reference_not_placed_yet` by substring of an error carrying a path; confined runs share the runner | `mycelium-wasm-host/src/activation.rs`: `RunFailure { timed_out, message }` from `run_typed`, `RenderFailure { not_placed, message }` from `render_typed`; the hook reads the flags. `activation_sandbox::run_confined_typed` (Seatbelt and Landlock) returns the same type. Public `run`, `run_with_env`, `render`, `run_confined` keep `String` errors. Tests `an_exit_that_prints_the_timeout_phrase_is_recorded_as_a_failure`, `a_render_io_failure_under_a_path_saying_not_placed_is_a_render_failure`; `a_hung_activation_is_recorded_as_a_timeout` still passes. |
| R15-02 with R16: *Seatbelt status says `enforced` where no profile can be applied* — `backend_for` checks only that `sandbox-exec` exists; the validator's criterion: a launch probe, as Landlock's arm asks the kernel | `mycelium-wasm-host/src/activation_sandbox.rs` `SeatbeltGate` (one per process, `seatbelt_gate`): `seatbelt_probe` launches `sandbox-exec -p "(version 1)(allow default)" /usr/bin/true`. Review round 1 (the coordinator's decision): an answer is kept only when **definitive** — a missing launcher, or a launch that ran and exited (`RunFailure::exited`); a timeout or a launch that could not start is **transient** — unavailable for now, re-probed no sooner than `SEATBELT_REPROBE_BACKOFF_NS` (60 s, `sim_seam::mono_now_ns`) and never twice in a window. **Off the runtime:** `answer_spawning` never blocks (an unsettled answer starts the probe on its own thread); `settle_seatbelt()` (`spawn_blocking`) is called by `mycelium-stem` before it registers the guarantees. **Agreement:** `confinement_guarantee` and `egress_guarantee` resolve when read, from the gate `prepare_with` reads (the simpler of the two options). Tests `the_seatbelt_probe_tells_an_answer_from_no_answer`, `a_spawn_failure_is_not_kept_as_the_answer`, `a_timed_out_probe_is_not_rerun_inside_its_backoff`, `the_guarantee_and_prepare_read_one_seatbelt_answer`, and `a_second_settle_waits_for_the_probe_in_flight` (found by CI's macOS Seatbelt job on the first round-1 push: parallel live suites read *being probed*) — an injected probe; no real `sandbox-exec`, no sleep. Review round 2: `settle` reads the answer under its own lock when another caller's probe has finished (N1, `settle_reads_a_probe_that_finished_after_its_first_read`); a probe that panics records a transient outcome through a drop guard, and `run_typed`'s stderr reader starts through `thread::Builder` (an `EAGAIN` is a not-exited failure) (N2, `a_panicking_probe_leaves_no_probe_in_flight`); only an exit with a status code is definitive — a signal kill is transient (N3, `a_signal_killed_launch_is_not_an_exit`); the stem's start line says *not yet probed* for an unsettled answer. CI, after round 2 (`stem_sighup`'s live guard read an unsettled answer): every reader that decides on the answer was enumerated (`git grep -n "assess(\|native_backend_or_skip\|activation_confinement()"` over `mycelium-wasm-host/`, `src/`, `examples/`, `tests/`, `.github/`): the in-crate live guards go through `native_backend_or_skip`, which settles; `tests/stem_sighup.rs` now settles first; the guarantees and `prepare_with` re-read on every call; `Stem::activation_confinement()` is now assessed when read (it kept the start-time reading for the stem's life); `mycelium-stem` settles before registering. No other binary or CLI subcommand reads it. `docs/features/confined-activations.md`. |
| R19 delayed markers: *a departure warning blames a crash when the marker was late*; siblings: `metrics.md`'s cause list, `capability-lifecycle.md`'s "See it" | `mycelium-wasm-host/src/provisioner.rs` `UNRANKED_DEPARTURE_WARNING` names the third cause (a current stem's mark not yet here, within the documented bound); `unranked_departures`' doc; both docs. Test `the_unranked_departure_warning_names_a_late_mark`. The `rules.rs` effect text was already cause-neutral. |
| R20: *a failed instantiation is counted* (`host.rs`); sibling: `compiles` counted before `Component::new` | `mycelium-wasm-host/src/host.rs`: `instantiations` incremented after `CapabilityComponent::instantiate` succeeds, `compiles` after `Component::new`; accessor docs. Test `a_refused_instantiation_and_a_failed_compile_are_not_counted`. |
| Rule 1 notes (review round 1) | *Unrouted reads:* `runtime.rs`'s already-placed branch reads the placed file's length with `Path::metadata` (R21), and the Seatbelt probe runs `sandbox-exec` through the activation runner — recorded in `docs/design/replay-nondeterminism-inventory.md` §2.4 (the wasm-host row), as `check_confined_secrets`' `metadata` reads are; the gate does not see either. *Left as is:* `mycelium-wasm-host/src/peer_uid.rs:349` classifies a `sock_diag` answer by its message (`e.contains("another request")`), the R14-07 shape — but that message is built by `diag::parse` from the netlink header's sequence number, never from peer-supplied text, so it cannot be spoofed by what it reports; not changed here. |
| R27 (into ER36): *gateway zero-ack writes and deletes uncounted, and every direct `apply_and_notify`*; the entry gauge counting tombstones; the latency summaries | **Already delivered** by #902 (merged `b0dbf50b`, v2.42.0) — §9's *State of the Rust half* above: `mycelium_core::ops::count_local_write`, `every_direct_local_write_is_counted`, `stats_and_the_entry_gauge_count_live_entries_with_tombstones_beside`, `the_entry_figure_counts_live_entries_and_tombstones_stand_beside_it`, `the_latency_metrics_are_exported_as_histograms`, `every_histogram_the_workspace_records_has_its_buckets` (all present at `main` `6d5cd9d9`). Re-enumerated (rule 1): every non-test `apply_and_notify` caller in `src/` and `mycelium-core/src/` is followed by `count_local_write`, except `kv_delete`/`kv_delete_async` (counted as `gossip_kv_deletes_total`), the fuzz harness `wire_frame_apply` and the model harness. |

#### ER34 and ER37, closed on evidence (2026-12-12; PR #975, branch `er34-37-refusals`; rule 2, each promise beside what delivers it)

Every ticket re-read against `main` `7114a7cd` first; none was already fixed (the line numbers had moved). Each test
below failed on the unchanged code first, or with the fix planted out where the test needs the fix's door; the commit
says which. Compatibility: `docs/guide/deprecations.md` §218; CHANGELOG `[2.43.0]`, *Changed*.

| Promise | Delivered by |
|---|---|
| R7-06 / D11: *the type-cross finding becomes a warning when an artifact could satisfy it* — not silenced; an error otherwise | `src/wire_check.rs:781` (`Resolver::resolve`): the artifacts the filter matches that some unit's `[hosts]` could take; with any, `type-cross constraint` is a `Warning` whose message names them, else an `Error` as before. A proposed artifact counts only when one of its hosts names a `trusted_reviewers` key (D20: elsewhere a proposal never loads for real, `HostsDecl::trusted_reviewers`) — #975 review round 1, item 3. Module doc's finding table says so. Test `a_type_cross_a_hostable_artifact_satisfies_is_a_warning` (`:1713`): warning and exit 0 with a host; error with no host; error with an artifact the filter does not match; a proposed artifact is an error with no reviewing host and a warning with one. Failed first (`1 error(s), 1 warning(s)`; then the proposed case, read as a warning). The resolver is the one door: requirements, a group's filter and its `requires` all go through `resolve`. |
| R7-05 / D11: *D17 kept* — the presence floor counts hosts that do not declare the band; #975 round 1, decision 4: *a warning when the floor is met only by counting them* | **No change to the count**, by D11. What it counts is said where a reader meets it: the module doc's `presence unhostable` row (`src/wire_check.rs:23`); the finding names the counted hosts that do not declare the band — hosting minus deployed providers (a provider counts either way; round 1, item 2) minus declaring units (`:1074`); `docs/features/unit-files-and-wire-check.md`, `presence-bands.md`, `docs/operations/capability-lifecycle.md`. **Built, the warning:** `presence met by undeclared hosts` (`:1113`), when the floor is met only by counting such hosts — hosts that made no promise to fill the band; it names them and blocks nothing (D11). Test `the_presence_floor_counts_hosts_that_do_not_declare_the_band` (`:1761`): one declaring and one non-declaring host against a floor of 3 reports `2 of 3` and names `other`; one declaring and two non-declaring hosts give one warning naming `other\|third`, exit 0; three declaring hosts give nothing; a deployed provider with `[hosts]` and no band is not named. Each case failed first (the message clause; the provider named; no warning). |
| R8-07: *`validate()` accepts `swim_gossip_updates` of 0 and 1* — refuse at validation, clearly | `mycelium-core/src/config.rs:3066`: below 2 refused by name, while `swim_failure_detector` is on (inert otherwise, as the timing fields are), the reason naming the floor and why. Doors (`git grep -n 'swim_gossip_updates\|GOSSIP_SWIM_GOSSIP_UPDATES'`): the config file and the env override (`load_from_file` → `apply_env_overrides` → `validate`), a config built in code (`start()`'s `preflight`, `src/agent/lifecycle.rs:48`, which `mycelium doctor` also calls), and `mycelium-stem`'s node config (`mycelium-wasm-host/src/bin/mycelium-stem.rs:129`); no builder or setter exists. Tests `swim_gossip_updates_below_two_is_refused_at_every_door` (`config.rs:4321`; code 0 and 1, file 1, env 1 and 0; 2 accepted; detector off accepted) and `start_refuses_fewer_than_two_swim_gossip_updates` (`lifecycle.rs:1740`). Both failed first. Docs: the field's doc, `docs/reference/configuration.md`, `docs/features/failure-detector.md`. *Left as written (round 1, decision b):* `SwimState::new` / `with_health` (`mycelium-core/src/swim.rs`) take a `gossip_updates` directly; they are the node runtime's assembly, called by `start_swim_listener` with the validated config, not a configuration door. |
| R14-08: *the loader accepts `while_live` qualifiers the stem ignores, and unknown keys*; the note: *#636 refused unknown keys for activations; `ServeDecl` and `CapDecl` still accept them* | `#[serde(deny_unknown_fields)]` on `ServeDecl` (`src/capability_config.rs:300`) and `CapDecl` (`:820`), #636's mechanism. `CapDecl`'s readers (`git grep -n CapDecl`): `while_live`, `[[group.provides]]`, an artifact description's `[provides]` (`wire_check::ArtifactDescription`, read by wire-check and `mycelium-wasm-host`'s `tools`). `validate()` refuses a `while_live` `schema_id` or `attrs` (`:1416`): the stem reads `ns`/`name` only (`mycelium-wasm-host/src/serve.rs` `is_live_here`). `POST /gateway/units/declare` loads through the same `from_toml_str` (`src/agent/http/caps.rs:229`). Test `keys_and_qualifiers_the_stem_ignores_are_refused` (`:2013`; each door, and the well-formed shapes still load). Failed first. Checked for keys now refused: every example unit and description (`tests/wire_check_examples.rs`), the docs' TOML blocks, the wasm-host tests' unit strings — none. Docs: `docs/reference/unit-file.md` (`[[serve]]`), `unit-files-and-wire-check.md`, the wiki's `dev/operations.md`. Round 1, item 1: `ArtifactDescription` and `Footprint` deny unknown fields too (`src/wire_check.rs:75`, `:98`) — a misspelt `propsed = true` loaded as not proposed and `disk_byte` as a zero footprint, which `mycelium-artifact` signed as read (`mycelium-wasm-host/src/tools.rs` `build_entry`), skipping D20's shadow lane and every `install_budget_bytes` check. Test `an_artifact_description_refuses_an_unknown_key` (`:1698`), failed first on both keys; the 16 descriptions under `examples/` and `tests/fixtures/` load (keys checked), and `tools.rs`'s `render_entry` writes only known keys. *Not built here (rule 1, the sibling sections; built in the follow-up PR #976, closed below):* unknown keys still loaded in `[hosts]` — fail-open for a misspelt `install_budget_bytes` (the budget unbounded) and `fuel_per_call` (agent-signed components unmetered); in `[[presence]]` — a misspelt `max_providers` leaves the band uncapped, and `[[presence]]` flattens `FilterDecl`, where `deny_unknown_fields` does not work, so it needs a manual check; and in `[[capability]]`, `FilterDecl` (`[[requirement]]`, a group's filter and `requires`, `[schedule.holders]`), the `ranking` table, `[[group]]` and `[[lane]]`.*Not built here (pre-existing, the reviewer rule outside the type-cross; built in PR #976, closed below):* the rule that a proposed artifact counts only where one of its hosts names `trusted_reviewers` is applied to the type-cross alone. The presence pass's `hosting` count (`src/wire_check.rs`, the presence section) still counts the hosts of a proposed artifact when none names a reviewer, and the resolver's `would bind after acceptance` path still binds an edge that only such an unacceptable proposal could fill, exiting 0. |
| Rule 5, pages not touched (the PR is at 15 files) | `docs/features/model-serving.md` stays true: its field list (`:24-26`) names `while_live` with "(refused when it names the skill itself)" and lists only keys that still load, so nothing it says is now refused or wrong — it is silent on the new refusals (an unknown key; a `while_live` `schema_id` or `attrs`), not contradicted by them; the new refusals are documented on `unit-files-and-wire-check.md` (and `unit-file.md`'s `[[serve]]` table). `docs/operations/artifacts.md` likewise: its description example (`:200-210`) uses only keys still accepted; the refusal is on `unit-files-and-wire-check.md` and in §218. |
| Lock-order table | No `Mutex`/`RwLock` added. |

#### ER37's follow-up, closed on evidence (2026-12-13; PR #976, branch `unit-file-unknown-keys`; rule 2, each promise beside what delivers it)

The two *Not built* items of #975's R14-08 row, re-read against `main` `774318c5` first: neither was already fixed.
Each test below failed on the unchanged code first; the commits quote the failures. Compatibility:
`docs/guide/deprecations.md` §219; CHANGELOG `[2.43.0]`, *Changed*.

**Readers enumerated (rule 1).** `git grep -n "HostsDecl\|PresenceDecl\|CapabilityProbeEntry\|FilterDecl\|RankingDecl\|GroupDecl\|LaneDecl\|ScheduleDecl\|NodeCapabilityConfig\|GroupTopologyPolicy" -- '*.rs'`:
the unit loader (`NodeCapabilityConfig::from_toml_str` / `load_from_file`), read by `mycelium wire-check`, the stem
(`mycelium-wasm-host/src/bin/mycelium-stem.rs`, start and SIGHUP), `POST /gateway/units/declare`
(`src/agent/http/caps.rs` `gw_units_declare`), `mycelium declare` (`src/declare.rs`) and `mycelium test --faults`
(`src/faults.rs`); `GET /gateway/schedules/run` reads a `[[schedule]]` (with `FilterDecl` holders) in the unit file's
shape (`src/agent/http/schedules.rs`). **Two structs have a second, non-unit-file reader:** `CapabilityProbeEntry` is a
mesh manifest's `[[group.capability]]` (`src/mesh_manifest.rs`), read from the `manifest/current` KV record by
`MeshManifest::from_toml_bytes` — a record another node version may have written, so a key this one does not know
must still read; `GroupTopologyPolicy` (a group's `topology_policy`) is also `GossipConfig::topology_policies`, the
node's own configuration file, and whether that file refuses unknown keys is a decision for the whole configuration,
not taken here. (A group's gossiped definition, `cap-group/`, is the fixint codec, `src/capability.rs`
`CapabilityGroupDef::encode`/`decode`, which carries no keys — #976's review corrected an earlier reason.) So those two
are refused **only on the unit-file path**, through strict mirrors; no other struct here is deserialised from JSON or
KV.

| Promise | Delivered by |
|---|---|
| *Unknown keys still load in `[hosts]` — a misspelt `install_budget_bytes` (budget unbounded), `fuel_per_call` (agent-signed components unmetered)*; the brief: *check every other field too* | `#[serde(deny_unknown_fields)]` on `HostsDecl` (`src/capability_config.rs:1206`). Test `hosts_refuses_an_unknown_key` (`:2162`): a misspelling of each of the twelve fields is refused by name and each spelt right loads. Failed first ("must be refused: … install_budget_byte = 10"). |
| *in `[[presence]]` — a misspelt `max_providers` leaves the band uncapped; it flattens `FilterDecl`, so it needs a manual check* | `PresenceDecl` reads through `#[serde(from = "PresenceToml")]` (`:1261`, `:1274`): a flat mirror, `deny_unknown_fields`, naming the filter's keys and both counts; its conversion destructures, so a field added to either struct fails to compile until it is there. Test `presence_refuses_an_unknown_key` (`:2191`; `max_provider`, `schema`, a ranking key; every key spelt right loads with its value). Failed first ("… max_provider = 3"). |
| *in `[[capability]]`* | Refused on the unit-file path only (see the readers): `NodeCapabilityConfig::capabilities` is `deserialize_with = "strict_capabilities"` (`:208`, `:723`) over the mirror `UnitCapabilityEntry` (`:701`). Test `capability_refuses_an_unknown_key` (`:2210`), failed first ("… ttl_sec = 10"). The manifest keeps reading an unknown key: `a_mesh_manifest_capability_keeps_reading_an_unknown_key` (`:2290`, a contract pin, passes before and after). |
| *in `FilterDecl` (`[[requirement]]`, a group's filter and `requires`, `[schedule.holders]`)* | `deny_unknown_fields` on `FilterDecl` (`:821`); under `[[presence]]`'s flatten the mirror refuses instead. Test `a_filter_refuses_an_unknown_key` (`:2222`; each of the four places), failed first ("[[requirement]] … atrs"). `schedules/run` reads the same type, so it refuses too. |
| *the `ranking` table* | `deny_unknown_fields` on `RankingDecl` (`:808`). Test `a_ranking_refuses_an_unknown_key` (`:2242`), failed first ("… ordr = 1"). |
| *`[[group]]`* | `deny_unknown_fields` on `GroupDecl` (`:887`). Test `group_refuses_an_unknown_key` (`:2250`), failed first ("… topology = \"x\""). **Found while enumerating:** `[group.topology_policy]` (`GroupTopologyPolicy`, every field defaulted) loaded a misspelt `spread_min_distinct` or `enforcement` as the soft default; refused on the unit-file path through `strict_topology_policy` (`:895`, `:909`, `:932`). Test `group_topology_policy_refuses_an_unknown_key` (`:2261`; also pins the struct's own JSON leniency), failed first ("… spread_min_distict = 3"). |
| *`[[lane]]`* | `deny_unknown_fields` on `LaneDecl` (`:966`). Test `lane_refuses_an_unknown_key` (`:2280`), failed first ("… rloe"). |
| Nothing shipped now refuses | Every tracked `.toml` and every fenced non-code block in the Markdown parsed with the new loader (a throwaway scan, not committed): none refused for a key in these sections (the refusals were non-unit files: mesh manifests, the feature registry, an artifact description). The Rust, Python and TypeScript test strings grepped for a key after a section header: none outside the known set. `tests/wire_check_examples.rs`, `wire_check_fixtures.rs`, `declaration_schema.rs` pass. |
| *The presence pass's `hosting` count still counts the hosts of a proposed artifact when none names a reviewer* | One helper, `Resolver::binding_hosts` (`src/wire_check.rs:762`): the units whose `[hosts]` could take the artifact and, for a proposed one, name a `trusted_reviewers` key. The presence pass counts through it (`:1098`). Test `a_proposal_no_host_can_accept_fills_no_presence_floor` (`:1919`), failed first (the floor was met by `plain`, with only the `presence met by undeclared hosts` warning). |
| *The resolver's `would bind after acceptance` path still binds an edge only an unacceptable proposal could fill, exiting 0* — report it unbindable, with the severity of an edge nothing can fill | `Resolver::resolve` (`:850`): with hosts but none reviewing, the error `unacceptable proposal` (`:854`), no provider, so `unwired requirement` follows as for an edge nothing can fill; exit 1. `would bind after acceptance` names only the reviewing hosts, so the hosted-edge overlay reads only their rules. Test `a_proposal_no_host_can_accept_binds_no_edge` (`:1871`), failed first (read as a warning naming `plain`). The type-cross reads the same helper (`:797`; `a_type_cross_a_hostable_artifact_satisfies_is_a_warning` unchanged and passing). Module doc's finding table; `docs/operations/capability-lifecycle.md`. |
| #976's review, item 1 (medium): *`unacceptable proposal` fires even when another artifact binds the edge*; the pre-existing sibling `unhostable entry` likewise | Both are buffered in the artifact loop and reported only when nothing binds the edge (`src/wire_check.rs:836`, `:852`, `:892`): beside an artifact that binds they say nothing, as beside a deployed provider (where the loop does not run). Test `an_artifact_that_cannot_bind_is_silent_beside_one_that_binds` (`:1897`; `v1` beside the proposal, `v1` beside an unhostable blob, and the blob alone still an error). Failed first on each: "error: unacceptable proposal (worker) …", then, with only the proposal buffered, "error: unhostable entry (worker) … \"big\"". |
| Review item 2: *name the proposals the presence floor leaves out* | `unaccepted` (`:1102`): `presence unhostable` adds "not counted: {names} (proposed; no unit that could host it names a trusted_reviewers key)". Asserted in `a_proposal_no_host_can_accept_fills_no_presence_floor`, failed first (no clause). |
| Review item 5 | Each strict mirror's doc says serde attributes on the shared struct (an `alias`, a `default` fn) do not carry over. |
| The co-op fixture over the proposed library (CI's `wire-check … artifacts-proposed`, `a_proposed_artifact_would_bind_after_acceptance_not_by_provisioning`) | Its depots named no reviewer, so under the rule it read as unacceptable; `tests/fixtures/units/coop/depot-{a,b}.toml` now name `ed25519:coop-reviewer` (a placeholder, like the fixture's `coop-ci` publisher; no stem runs the fixture). The accepted library's golden is unchanged. |
| Rule 5 | `docs/features/unit-files-and-wire-check.md` (both items), `presence-bands.md` (the field list; the proposal count), `shadow-acceptance.md` (a line pointing at `unacceptable proposal`), `docs/reference/unit-file.md` (the loader paragraph; the `[hosts]` wire-check column), `docs/guide/16-guardrails.md` (*would bind after acceptance* only where a host names a reviewer). Registry entries unchanged: no new feature id. |
| *Not built* | Deny on `CapabilityProbeEntry` itself (a mixed-version break for the manifest's KV reader). A misspelt key in a node configuration's `[topology_policies.<group>]` still loads as the default — the same fail-open at a sibling door, since `GossipConfig` does not refuse unknown keys; that is a decision for the whole node configuration, not taken here, so `GroupTopologyPolicy` stays lenient. *Built after the row closed* (#981, 2026-12-13, `deprecations.md` §221): the node configuration warns, by dotted path, about a key it does not know; it does not refuse, so a node rolled back can still start, and a misspelt group name under `[topology_policies]` is still a key the map accepts. |
| Lock-order table | No `Mutex`/`RwLock` added. |

### No action

- **R5-03** — last-write-wins on a changed-content retry is documented; first-write-wins over a gossip KV would be
  best-effort without a consensus claim.
- **R7-09** — the `preserve_order` dependency is stated in the module doc.
- **R9-08** — every task is complete when its send returns, by stated design; the gap is that the option is neither
  refused nor listed under *Not built* (D13).
- **R11-07** — the lock's final attempt lands at the deadline on purpose. **The proposed fix is harmful:** checking
  the deadline after the capped nap removes that attempt, so a `wait` shorter than the first backoff becomes a
  try-lock and a delay.
- **R11-11** — the public doc says the figure counts workers parked on `take`.

## 5 · Decisions — taken 2026-11-27 by delegation; D1 by the maintainer 2026-12-15

The maintainer delegated these on 2026-11-27: *decide as recommended, provided the recommendation is consistent
with the architectural objectives and with a Promise approach.* Each was therefore put to two tests before it was
taken. **The architecture:** a library and not a platform; no coordinator; detection, not prevention, at Layer I;
an ack names its rung and nothing above it; a security-bearing record is checked where it is read. **The promise:**
an agent promises only its own behaviour; the library does not promise on behalf of an application or a peer it
does not control; nothing is promised that is not kept; and the party relying on a promise assesses it — counts
what was broken — rather than the library enforcing it on another's behalf. The last column is the test's result.

Two recommendations of rev 0.1 were not decisions ("decide the meaning", "discuss") and are decided here (D5, D6).
**D1, decided 2026-12-15 by the maintainer: not vendored.** It needs the reviewer's agreement, which neither the maintainer nor this plan can promise, and nothing here depends on the text: each ticket is named by its id, §2 sets the reviewer's view beside this triage, and every fix carries its own test in this repository. If the reviewer offers the text for publication, the public tickets and READMEs are added unchanged with credit, the reproductions and private tickets left out.

| # | Question | Decision | Against the two tests |
|---|---|---|---|
| D1 | Is the review vendored under `external/`? | **Not vendored, decided 2026-12-15.** If the reviewer offers it: the public tickets and READMEs, unchanged, with credit; the reproductions and the private tickets left out. | It is the reviewer's text; their agreement is theirs to give. |
| D2 | Where does tier 1 sit against wave 1b? | Inside wave 1b's MINOR, ahead of the rows not yet started; tier 2 after it; tier 3 in batches alongside. Cutting the release stays the maintainer's act. | Most tier 1 rows change what an adopter sees; a MINOR with upgrade notes says so, a PATCH would not. |
| D3 | Is ER10 tier 1? | Yes, after ER4 and ER5. | A node's advertisement is its own promise; today another handle on the same node can withdraw it. The guard is node-local, not a Layer I write guard. |
| D4 | Is the blob-reuse gap reproduced before it is ranked? | Yes; tier 1 if it holds. | Nothing is claimed about it until it is observed. |
| D5 | `max_turns`: what does turn N mean? | **Turn N is the final answer; it does not use a tool** — the code's behaviour and the guide's reading. The doc comment that says "once exceeded" is corrected, a test pins it, and `max_turns(0)` is documented as the same as 1. No behaviour changes. | The behaviour adopters have is the promise in force; the sentence that over-promised is what changes. |
| D6 | Does a wiki manifest pin section versions? | **Not in this plan.** The claim at `fs.rs:15-17` and `store.rs:117` is corrected: a page read returns each section at its newest committed version, and is not a snapshot across sections. A revision-consistent read goes under *Not built*; pinning is an on-disk format change and needs its own plan if it is wanted. | Promise only what is kept. The correction is the weakest of these decisions — see the note below. |
| D7 | Is a provider's refusal a machine-readable outcome of `/gateway/llm/call`? | Yes, additively: *no choice* is an error now (ER24's first PR); a refusal is relayed as the provider gave it, in a field beside the content, decided with the SDKs in a second PR. | The bridge must not report an answer the provider did not give; relaying a refusal is reporting another agent's statement, not making one. |
| D8 | Build the HTTPS and Azure stores, or stop advertising them? | Stop advertising them. | A promise that is not kept is withdrawn. |
| D9 | The mailbox key's shape, and a mixed fleet. | The log route's shape; both shapes drained, with no removal date for the old one. | The sender names itself in a key it writes; the receiver reads both and assesses. Not a Layer I change. |
| D10 | What `subscribe_log` promises. | Every entry once per subscription; a late arrival is delivered when it arrives, out of stamp order, and the doc says so. | There is no global *now*; arrival order is the one a node can promise. |
| D11 | Is plan D17's presence reading revisited? | D17 kept; the type-cross finding becomes a warning when an artifact could satisfy it. | A design-time check that reports, and blocks nothing it cannot know. |
| D12 | Is `max_age` a property of `resolve` or of every entry point? | Every local entry point. It is not gossiped. | The bound is the caller's own acceptance criterion — the promisee assessing — and it is not imposed on peers. |
| D13 | A2A's non-blocking option. | Listed under *Not built*, and refused by name. | An option that will not be honoured is not silently accepted. |
| D14 | How a schedule's poisoned entry is cleared. | The writer replaces its own entry when no reader would count it; no operator route. Another node's entry is ignored, never overwritten. | Each node corrects only its own record. |

**On D6.** This is the one decision where the tests do not settle the engineering: correcting the sentence keeps
the promise honest, and leaves a reader able to see a page whose sections are from different revisions after an
interrupted write. If a revision-consistent read is wanted, it is a feature with a format change and is better
asked for than assumed. Said here so the maintainer can overrule it.

## 6 · Where the review is wrong or overstated, and where it is understated

### 6.1 · Overstated

- **The priorities.** About nine in ten of the reviewer's *Medium* tickets on soft state, telemetry or advisory
  surfaces are *Low* here. Several triggers are engineered: a one-slot gossip queue (R15-01), a tick of 24 seconds
  against a default of 500 ms (R18-01), `swim_gossip_updates = 1` against a default of 12 (R8-07), a signal aborted
  before it is passed (R8-03), a directory named `{name}` (R14-05), and a host that could not apply any sandbox
  profile and was probably sandboxed itself (R15-02 — an inference, not established).
- **R11-07** asserts a start deadline the lock's doc never promised, and its fix would remove the final attempt.
- **R11-05** needs an ungraceful stop and the locality removed from the same node's configuration, and the record
  is already classed *bounded, not detected* (`docs/wiki/dev/owner-signed-records.md`, the `cap/{node}/locality/self`
  row; for a forged value while a locality is configured it still is, and the no-locality withdrawal is counted since
  §220).
- **R12-06 and R12-03** inject their own magnitude: a 500 ms fixture read, and a single node with no peer to
  return the state by anti-entropy.
- **Criteria with a cost the ticket does not state:** R6-01 (a format change), R12-05 (a behaviour change for
  adopters), R10-08 (refusing a non-empty directory breaks the corpus re-record), R20 damaged blob (a full read of
  a multi-gigabyte model on every republish), R9-09 (a stateless span cannot know its parent's correlation).

### 6.2 · Understated

- **R6-02** is unbounded, not three runs.
- **R8-01** misses the lower-HLC case and the gateway route.
- **R8-04** loses the whole policy, tool allow and deny lists included, not only the timeouts.
- **R10-11** is reached by an integer beside a float.
- **R14-03** also holds up the health pass, shedding and `stop`.
- **R12-07** applies to an unconfigured blob stem, whose default placement root is the relative `artifacts`
  (`stem.rs:429`).
- **The shared-key family** (ER10) is filed as four unrelated tickets.

### 6.3 · The method

Its strength is that every claim is a reproduction through a public door with a control beside it, and that the
tickets state their own limits. Its weaknesses, for the reply to the reviewer: it does not enumerate sibling
surfaces; it does not read the project's plans, the receipts ADR, the soft-state inventory or the feature pages'
*Not built* lists, which would have strengthened some tickets (R15-01) and deflated others (R7-05); and rounds 1 to
21 were run against a checkout ten days behind `main`.

## 7 · What is open

- **Nothing was built or run.** Every count and timing in the review is unreproduced here.
- **A second reader.** The agents' notes were read by this plan's author; the cited lines were not all re-read. A
  row closes only on evidence checked by someone who did not write it (rule 2).
- **Not re-read at `01bb75b2`:** the medium and low tickets of rounds 1 to 17 whose files did not change since
  `542df4ae` rest on the files being byte-identical; R9-02, R12-04 and the `mcp.rs` siblings of R7-03 were not
  re-traced.
- **Upstream packages not consulted:** LangGraph's reference ordering and cursor (R5-01, R21 checkpoint cursor),
  Strands' retry behaviour (R5-02), and the A2A specification's text on cancel and non-blocking sends (R9-01,
  R9-08). *(2026-12-05: LangGraph's was read when ER28 was built — `langgraph-checkpoint` 4.3.2, recorded in
  `docs/wiki/dev/.log/2026-11-28-er28-python-adapters.md`; nothing records Strands' being consulted; A2A 1.0's `a2a.proto` (`lf.a2a.v1`) was read for ER26, review round 1, item 7.)*
- **Inferences, reproduced by no one:** the blob-reuse gap (D4); the lost-replicate sibling of R11-01 and the
  three-node consequence of R11-04; whether `sort_by` panics on R10-11's comparator; whether a call during a
  same-name overlap runs in both MCP handlers; whether a live primary is demoted when a publish retry's row is
  republished.
- **Not examined:** the reviewer's Quint models, their conformance claims and the coverage figures.
- **The private companions' rows** are not in this file.

## 8 · Tier 2 in four PRs (agreed 2026-11-28)

Build and CI dominate the cost, so the medium rows land as four PRs, one commit per row, one independent review per
PR (each row's surfaces enumerated separately), full gates once per PR, one push after review:

| PR | Rows | Surface |
|---|---|---|
| A · Core store, persistence, evidence | ER16, ER17, ER11, ER29, ER32, ER33 | `mycelium-core`, root store/consensus/replay, blackboard predicate |
| B · Capabilities and coordination | ER14, ER13, ER15, ER31 | `src/agent/` handles, wiring, declare, governors |
| C · WASM host, stem, artifacts | ER22, ER12, ER25, ER23, ER24 (PR 1), ER20, ER18, ER21 | `mycelium-wasm-host`; may split ER18/ER21 out if large |
| D · SDKs and companions | ER27, ER28, ER30 | `mycelium-ts`, `mycelium-py`, `mycelium-wiki`, `schema_evolution.rs` |

Not in a bucket: ER19 (after CR7's text), ER26 (belongs to I4). A row that stalls is dropped from its PR, not
allowed to hold it.

## 9 · Rounds 23–28 (received 2026-11-29, triaged by reading)

33 tickets (R23 5, R24 5, R25 7, R26 7, R27 8, R28 1), read against `origin/main` `4036d5bd` and the four open
branches; the per-ticket triage notes were working notes and are not in the repository — this section is their record.
All 33 hold by reading. Three are already fixed on an open branch: R24's two LLM tickets (ER24, #852) and R27's
agent-lifecycle ticket (ER11, #854 — check its `state_machine.rs` doc line no longer calls the state key "durable").
Several are wider than filed; the siblings below were found by reading and are not reproduced.

### Urgent
- **ER39 · The wiki Git store's merge restores an erased page** *(R23 wiki, High)* — `git_store.rs:1188-1211` starts
  from the remote tree and lays this store's files over it, which can only add, so a page `remove_page` erased
  survives at the tip whenever another group published first; `publish` returns `Ok`. The right-to-erasure verb.
  **Decision:** a store scoped to its subdirectory clears that subdirectory before laying its files; a whole-tree store
  carries the removals made since the common ancestor (recommended). S–M. **State: delivered, released in v2.41.0 (bucket W, #858); closed on evidence below the bucket (2026-12-05).** *Not built* (stated in #858): a second writer to one scoped subtree is kept out only by the appointment fence (off by default); where both writers changed one page the later publisher's version is at the tip; a stale curator that edits a page its successor erased brings it back.
- **ER40 · A wiki section id is reused** *(R27 wiki, High; understated)* — `new_section_id` (`agent.rs:480-483`) reads
  `next_proposal_id`, which only `propose` advances and which restarts at 0 per process: two mints before a propose,
  two concurrent "new section" requests (`http.rs:111`, `mcp.rs:66`), or a restart with the same identity mint an id in
  use, and the curator merges the new section over the published one's heading and attributes. Siblings: the proposal
  key `{node_hash}-{counter}` restarts at `-0` (a queued proposal is overwritten), and the drain's delete (`:750`) can
  tombstone a new proposal on a reused key. **Decision:** mint from the node's HLC `tick()` plus a mint counter, the
  same value in the proposal key (recommended); optionally a `create: true` field so the curator re-mints rather than
  merges. S–M. **State: delivered, released in v2.41.0 (bucket W, #858); closed on evidence below the bucket (2026-12-05).** *Not built* (stated in #858): ids are unique across a restart only while the wall clock does not step back (the HLC is not saved); after a re-mint the id the route returned names the other section; a creation re-drained after a heading edit is re-minted as a duplicate section.

### Medium — three PRs by build surface
**W · `mycelium-wiki`** (ER39 and ER40 travel here too: one crate, one build, the urgent rows first in the PR)
- **ER41 · The fs store's `sec` directory** *(R23)* — the walk (`fs.rs:264-268`) skips every directory named `sec`,
  so a page under one is missing from list and query; and, by reading, `remove_page("a")` (`:403`) deletes every page
  under `a/sec/`, and rewriting page `x` deletes `x/sec`'s manifest (`:365-369`) — data loss. **Decision:** refuse `sec`
  as a page-path component on write and keep deletion off nested pages (recommended), not a layout change. S. **State: delivered, released in v2.41.0 (bucket W, #858); closed on evidence below the bucket (2026-12-05).** *Not built* (stated in #858): only ASCII case is compared; the check and the write are serialised in-process only; a case-only rename is remove-then-write; a legacy page under `sec/` cannot be written there and no migration tool is provided.
- **ER42 · Append-merge drops a proposal that is a substring of the body** *(R27, wider than filed)* —
  `reconcile.rs:85` `body.contains(piece)`; also on the LLM reconciler's fallback; breaks "lossless append-merge".
  Dedupe by whole paragraph. With it, the low R27 indentation strip (`reconcile.rs:84`). S. **State: delivered, released in v2.41.0 (bucket W, #858); closed on evidence below the bucket (2026-12-05).** *Not built* (stated in #858): a proposal queued before the upgrade that begins with spaces, re-drained into a body the old merge wrote trimmed, is appended once more.

**Bucket W, closed on evidence (2026-12-05).**

**ER39, closed on evidence (2026-12-05; PR #858, merged `96e6b831`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**
- *"a page `remove_page` erased survives at the tip whenever another group published first"* (the defect to remove) —
  `GitStore::publish` (`mycelium-wiki/src/git_store.rs:1190`) now takes `(removals, entries)` from
  `splice_changes` (`:1295`) at `:1242`, and removes the removals from the remote's tree with
  `update-index --force-remove --stdin` (`:1245`) before laying the entries. `splice_changes` reads
  `diff-tree -r -z --no-renames <merge-base> <local> [-- subdir]` (`:1312`) and sends every `D` line to removals
  (`:1323`). Tests (`mycelium-wiki/tests/git_store.rs`): `a_page_retired_by_one_group_stays_retired_after_a_concurrent_publish`
  (`:1137`; read, list and query of the retired page all empty after south publishes first) and
  `an_erasure_holds_at_the_tip_when_several_groups_publish_first` (`:1181`; three other groups publish between the
  erasure and the push), both seen failing first (`Some(Page …)` at the tip).
- **Decision**, first half: *"a store scoped to its subdirectory clears that subdirectory before laying its files"* —
  **deviation, adopted in review round 1** (`dea95941`): with a common ancestor a scoped store carries its diff since
  the merge base within `-- subdir`, like a whole-tree store; it clears and lays its subtree only when there is no
  common ancestor (`:1297-1309`). Reason: the clear removed, for good, the new pages of a second writer to the same
  subtree (a stale curator and its successor). Test: `a_stale_same_scope_writer_does_not_remove_its_successors_pages`
  (`:1230`), seen failing first on the clearing cut. The no-ancestor branch (clear the remote's subtree, lay ours) runs in
  the setup of every `north_history` test (south's first publish is over an unrelated root), but no test asserts a
  removal on that branch — *unverified by a test*, by reading only.
- **Decision**, second half: *"a whole-tree store carries the removals made since the common ancestor"* — the same
  `splice_changes` with an empty scope; with no ancestor a whole-tree store lays all its files and removes nothing
  (`:1302-1304`), as before. Test: `a_whole_tree_store_carries_its_removals_through_a_concurrent_publish` (`:1164`),
  seen failing first.
- Sibling found building it, not in the row: a whole-tree store reverted another writer's later edit of a page it did
  not touch — fixed by the same diff; `a_whole_tree_store_keeps_the_other_writers_edit_of_a_page_it_did_not_change`
  (`:1173`), seen failing first (`"ann, bo"` against `"ann, bo, cy"`). Controls that passed before and after:
  `a_page_created_by_one_group_survives_a_concurrent_publish` (`:1125`),
  `a_page_revised_by_one_group_survives_a_concurrent_publish` (`:1131`).
- *"`publish` returns `Ok`"* — still `Ok`, now over a tip without the removed page (the tests above read the tip from a
  fresh clone).
- Upgrade note: `docs/guide/deprecations.md` §165 (`:6963`); CHANGELOG 2.41.0 `### Fixed` (`CHANGELOG.md:1901-1907`);
  feature page `docs/features/wiki-substrate.md` (*"A `GitStore` publish states only its own changes"*); wiki
  `docs/wiki/dev/companions/wiki.md` and `docs/wiki/dev/.log/2026-11-29-er39-*.md`.
- *Not built* (the PR's own list): a second writer to one scoped subtree is kept out only by the appointment fence
  (`GitStoreConfig.mandate`/`authority`, off by default); where both writers changed one page the later publisher's
  version is at the tip; a stale curator that edits a page its successor erased brings it back, as before.

**ER40, closed on evidence (2026-12-05; PR #858, merged `96e6b831`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**
- **Decision:** *"mint from the node's HLC `tick()` plus a mint counter"* — `Wiki::fresh_stamp`
  (`mycelium-wiki/src/agent.rs:498`) takes the stamp of `kv().prepare_write(..)` (which calls `self.ctx.hlc.tick()`
  and writes nothing, `mycelium-core/src/kv_handle.rs:176`) and `mint_seq.fetch_add(1)`; `new_section_id` (`:508`)
  feeds both, with the node hash, to `model::mint_fresh_section_id` (`mycelium-wiki/src/model.rs:250`). Tests
  (`agent.rs`): `ids_minted_before_any_proposal_are_distinct` (`:1117`) and
  `three_drafts_minted_before_submission_land_as_three_sections` (`:1132`, three drafts land as three sections, each
  with its own heading and attribute), both seen failing first (two equal ids; one section `"Coast"`).
- **Decision:** *"the same value in the proposal key"* — `Wiki::enqueue` (`:560`) builds the key
  `wiki/{group}/proposal/{node:x}-{stamp:x}-{seq}` (`:570`) from the same kind of `(stamp, seq)` pair. Deviation in
  the letter: the key takes its own `fresh_stamp()` call, so for `propose_new` the key's stamp is not the id's; both
  are fresh, which is what the decision asks. An older `{node}-{n}` key is still drained (the drain scans the prefix):
  `an_older_proposers_record_is_still_applied` (`:1235`, a control).
- *"two mints before a propose"* — as above.
- *"two concurrent "new section" requests (`http.rs:111`, `mcp.rs:66`)"* — both doors call `Wiki::propose_new` when no
  `section` is given (`mycelium-wiki/src/http.rs:120`, `mycelium-wiki/src/mcp.rs:73`), so the mint and the propose are
  one call, and each mint ticks the HLC and the atomic sequence. *Unverified by a test*: no test drives two concurrent
  requests (the PR says so); its cause, a mint that did not advance what it read, is pinned by the tests above.
- *"a restart with the same identity mint[s] an id in use"* — partly built.
  `a_new_handle_on_the_same_node_reuses_no_id_and_no_proposal_key` (`:1160`) covers a new `Wiki` handle on the same
  running node (the part that was per handle), seen failing first (equal id; with that assertion removed, equal key
  `…-0`). Across a process restart the HLC is not persisted, so freshness rests on the wall clock not stepping back
  past the previous process's last stamp — *not built* (the PR's stated limit); the curator's re-mint below is the
  backstop.
- Sibling: *"the proposal key `{node_hash}-{counter}` restarts at `-0` (a queued proposal is overwritten)"* — the key
  above; the same test asserts the predecessor's queued proposal still reads `"Atlas"` after the new handle proposes.
- Sibling: *"the drain's delete (`:750`) can tombstone a new proposal on a reused key"* — delivered by the fresh key
  (the drain's deletes, now `:832`/`:844`/`:853`, tombstone only keys the drain read, and no key is reused); by reading,
  no test drives a drain against a re-proposed key.
- **Decision**, optional: *"a `create: true` field so the curator re-mints rather than merges"* — built. `WireProposal.create`
  (`:181`, `#[serde(default, skip_serializing_if = Not::not)]`, additive), set by `propose_new` (`:528`) and
  `propose_create` (`:539`, the mint-then-submit drafts path); `drain_once` (`:805`) calls `claim_new_section` (`:899`),
  which re-mints to `model::remint_section_id` (`model.rs:261`, derived from the proposal key, so a re-drain lands on
  the same id) when the page holds the id and the section does not already hold the proposal's body (whole paragraphs),
  heading and attributes, or an earlier creation in the same drain claimed it; counted on `Wiki::section_id_remints`
  (`:558`). Tests: `a_create_proposal_for_an_id_in_use_is_reminted_not_merged` (`:1187`; also a re-drain adds no third
  section and an applied create re-drained is not a collision), seen failing first (1 section, not 2);
  `a_colliding_create_with_a_contained_body_is_still_reminted` (`:1276`, review round 1, seen failing first);
  `a_draft_minted_earlier_can_be_proposed_as_a_creation` (`:1301`, a new API, cannot fail first).
- Compatibility: `mint_section_id` is public and its stored ids must not move — `model::mint_tests::mint_section_id_is_unchanged`
  (`model.rs:294`, against the pre-ER40 function verbatim). SDK doc comments say the returned `section` is the id
  proposed and may be re-minted (`mycelium-py/src/mycelium/wiki.py`, `mycelium-ts/src/wiki.ts`, `propose`).
- Upgrade note: `deprecations.md` §166 (`:6995`); CHANGELOG `:1908-1915`; feature page (*"A new section's id is
  fresh"*); `docs/wiki/dev/companions/wiki.md`; `docs/wiki/dev/owner-signed-records.md` (the proposal row now names
  `create` as self-declared).
- *Not built* (the PR's own list): uniqueness across a restart (above); after a re-mint the id the route returned names
  the other section (documented in the SDKs and the feature page); a creation re-drained after a later edit changed
  the section's heading is re-minted as a duplicate section; no deterministic test of the concurrent route race.

**ER41, closed on evidence (2026-12-05; PR #858, merged `96e6b831`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**
- **Decision:** *"refuse `sec` as a page-path component on write"* — `FsStore::page_dir_syntax_for_write`
  (`mycelium-wiki/src/fs.rs:171`; `sec` in any ASCII case, and a component shaped like a stored object such as
  `manifest.v1.json`, `:173`), called by `page_dir_for_write` (`:132`) from `write_section` (`:429`), `update_manifest`
  (`:438`) and `write_page` (`:455`; `write_pages` is the trait's default over `write_page`); a section id `manifest`,
  empty, `.`, `..` or containing `/` or `\` is refused by `check_section_id` (`:185`; called at `:428`, `:444`, `:457`;
  `update_manifest` checks only ids new to the manifest, `:440-445`). Tests (`mycelium-wiki/src/fs/tests.rs`):
  `a_sec_component_in_a_page_path_is_refused_at_write` (`:543`), `a_page_component_shaped_like_a_stored_object_is_refused`
  (`:561`), `a_section_id_named_manifest_is_refused` (`:617`), each seen failing first;
  `the_reserved_names_are_refused_in_any_case` (`:668`, review round 1, seen failing first);
  `a_section_id_that_is_not_one_path_component_is_refused` (`:633`, sibling, seen failing first);
  `a_manifest_holding_an_id_an_older_store_accepted_can_still_be_updated` (`:705`, review round 1, seen failing first).
- *"the walk (`fs.rs:264-268`) skips every directory named `sec`, so a page under one is missing from list and query"* —
  `walk_pages` (`:343`) descends into every directory (`:357`), and `highest`/`section_ids` skip directories (`:209`,
  `:245`) and `section_ids` skips `manifest` (`:249`). Test: `a_page_written_under_sec_before_the_refusal_is_listed_queried_and_read`
  (`:571`; a page laid on disk as an older store wrote it is read, listed and queried), seen failing first.
- **Decision:** *"keep deletion off nested pages"* — *"`remove_page("a")` (`:403`) deletes every page under `a/sec/`"*:
  `remove_page` (`:486`) no longer `remove_dir_all`s `sec/`; it deletes only files there (`:517`), skips a nested
  page's `manifest` object unless the page's own manifest names a section `manifest` (`:494`, `:522`), and removes
  `sec/` only if empty (`:530`). Test: `erasing_a_page_leaves_the_pages_under_its_sec_directory` (`:586`; the nested
  page survives, the erased page's section files are gone, the nested page is erasable by name), seen failing first.
  *"rewriting page `x` deletes `x/sec`'s manifest (`:365-369`)"*: the GC's `section_ids` (`:397`, `:472`) no longer
  yields `manifest`. Test: `rewriting_a_page_keeps_the_page_named_after_its_sec_directory` (`:606`), seen failing first.
- **Decision:** *"not a layout change"* — by reading: `SEC = "sec"` and `MANIFEST = "manifest"` (`:63`, `:65`) name the
  same layout; no migration; `deprecations.md` §167 says *"The on-disk layout is unchanged."*
- Beyond the row, from building and review (all in the PR): the curator drops a proposal its store refuses by path
  (`drain_once`, `agent.rs:846`; counted on `Wiki::path_refusals`, `:548`) — `a_proposal_for_a_refused_page_path_is_dropped`
  (`agent.rs:1259`, seen failing first: the queue never drained); the doors check first through the new trait method
  `WikiStore::check_write_path` (`mycelium-wiki/src/store.rs:180`, accepting default; `fs.rs:367`,
  `git_store.rs:953`) via `Wiki::check_proposal_path` (`agent.rs:553`): the route answers 400 (`http.rs:110`,
  `err_response` maps `BadPath`), MCP an error (`mcp.rs:65`) — `gateway_propose_apply_read_query_lifecycle`
  (`mycelium-wiki/tests/gateway.rs:66-71`) and `propose_handler_enqueues_and_registration_publishes_schemas`
  (`mcp.rs:191`), both seen failing first. A pre-existing case-folding loss (`Notes`/`notes` one directory on macOS):
  a component that differs only in ASCII case from a *different* entry beside it is refused and counted
  (`fs.rs:150-163`, `FsStore::case_refusals` `:103`); an entry of exactly the name is accepted (review round 3) —
  `a_page_path_that_differs_only_in_case_from_one_in_use_is_refused` (`:684`),
  `pages_that_differ_only_in_case_and_both_exist_stay_writable` (`:724`; skips where the filesystem folds case, so its
  evidence is Linux CI; seen failing first on a case-sensitive APFS image), control
  `a_git_store_keeps_pages_that_differ_only_in_case_apart` (`tests/git_store.rs:1254`). `GitStore`'s page/directory
  collision: `rel_path_for_write` (`git_store.rs:491`, a directory component ending in `.md`) and
  `refuse_files_over_trees` (`:504`, the reverse, one `ls-tree` per write), on `write_page`/`write_section` (`:837`,
  `:841`) and `write_pages` (`:1120`, `:1136`) — `a_page_whose_directory_would_replace_another_page_is_refused`
  (`tests/git_store.rs:1208`), `a_page_whose_file_would_replace_a_directory_of_pages_is_refused` (`:1267`), each seen
  failing first.
- Upgrade note: `deprecations.md` §167 (`:7029`); CHANGELOG `:1916-1926`; feature page (*"`FsStore` refuses a page path
  that names its own layout"*); `docs/wiki/dev/companions/wiki.md`.
- *Not built* (the PR's own list): only ASCII case is compared (no Unicode folding or APFS normalisation); the case
  check and the write are serialised in-process only; a case-only rename is remove-then-write; a legacy page under
  `sec/` cannot be written there and no migration tool is provided; a legacy section under an id such as `Manifest`
  reads but cannot be rewritten; a page path that exactly names a stray plain file answers `Io` (retried, not dropped).

**ER42, closed on evidence (2026-12-05; PR #858, merged `96e6b831`; read at `main` `d8d1e3cf`; rule 2, each promise beside what delivers it).**
- *"Dedupe by whole paragraph"* (`reconcile.rs:85` `body.contains(piece)`) — `DirectReconciler::merge`
  (`mycelium-wiki/src/reconcile.rs:83`) skips a proposal only when `holds_edit` (`:112`) finds its paragraphs as a run
  of whole paragraphs in the body (`:91`); the comparison ignores trailing whitespace and `\r\n` but keeps a Markdown
  hard break (`normalised`, `:124`). Tests (`reconcile.rs`): `a_proposal_quoted_inside_an_earlier_paragraph_is_appended`
  (`:307`) and `a_short_statement_inside_a_longer_one_in_the_same_batch_is_kept` (`:321`), both seen failing first;
  `a_multi_paragraph_proposal_dedupes_as_a_run_of_whole_paragraphs` (`:330`);
  `a_retry_differing_only_in_trailing_whitespace_or_line_ends_adds_nothing` (`:374`, review round 1, seen failing
  first); `a_trailing_hard_break_counts_in_the_comparison` (`:389`, review round 3, seen failing first). The re-drain
  idempotency the merge rests on is asserted in the first test (a retry keeps one copy).
- *"also on the LLM reconciler's fallback"* — the fallback is `DirectReconciler::merge` (`:236`):
  `the_llm_reconcilers_fallback_keeps_a_quoted_proposal` (`:356`, feature `llm`), seen failing first. The same
  `holds_edit` is ER40's "already applied" test (`agent.rs:909`).
- *"With it, the low R27 indentation strip (`reconcile.rs:84`)"* — `strip_blank_lines` (`:164`) removes only leading
  and trailing blank lines (`:88`); a blank-only proposal is still no edit. `LlmReconciler` stores the model's output
  the same way (`:231`, was `trim()`). Test: `a_proposals_leading_indentation_is_kept` (`:340`), seen failing first.
- Upgrade note: `deprecations.md` §168 (`:7095`); CHANGELOG `:1927-1932`; feature page (*"The append-merge drops
  nothing a proposer wrote"*); `docs/wiki/dev/companions/wiki.md`.
- *Not built* (the PR's own list): a proposal queued before the upgrade that begins with spaces, re-drained into a body
  the old merge wrote trimmed, is appended once more. No test drives the `LlmReconciler` success path's new
  `strip_blank_lines` (`:231`) — by reading only.

**K · Root runtime and core** (`src/agent/http/`, `mycelium-core`)
- **ER43 · A full store's refusal is answered as success** *(R23 sdk; extends ER12)* — `kv.rs:87-100`, `:212-214`
  never read the receipt's `application`; `kv_set_with_receipt` still WAL-appends and gossips the refused value
  (`ops.rs:459-482`), so a receipt can say `on_disk` for a value the node does not hold. Siblings `grants.rs:1108`,
  `call_issuer.rs:346`. The store limit is opt-in, hence Medium — but it is a wrong ack, first in its PR.
  **Decision:** a write the node's own store refused is neither WAL-appended nor gossiped, and is answered by name
  (`507 store_full`), with `application` in the receipt; changes a `floor_*` pin in the open (recommended). S–M.
  **State: delivered, released in v2.41.0 (bucket K, #863, merged `f9c8ff92`, 2026-11-30; checked at `main` `d8d1e3cf` 2026-12-05).** *"neither WAL-appended nor gossiped"* — `kv_set_with_receipt`
  returns before the WAL on `Refused`, `kv_set_requiring_sync` holds a live-entry slot from before its WAL sync to its
  apply (`store::reserve_slot`, #863's review S1 — a check-then-sync let a racing new key take the slot, and a crash then
  replayed the refused record and lost the acknowledged one), the inbound path appends nothing the store refused,
  and `kv_set`/`kv_set_reporting`, `kv_set_async`, `kv_write_local`, the gateway's `kv_write` and the state machine's
  `write_own`/`write_owned_kv`/`_reporting` and `HeldKey::register_written` stop at `Refused`:
  `a_write_the_store_refuses_is_store_full_and_reaches_neither_the_wal_nor_a_peer` (`src/lib_tests.rs`; the peer B and
  a restart from A's directory hold none of the four refused keys — seen failing first with all four at B and all four
  replayed); `a_synced_write_keeps_its_slot_and_a_crash_restores_exactly_what_was_acknowledged` (after a crash the write
  acknowledged `on_disk` is held and the one answered `StoreFull` is not — seen failing first: K1 answered `StoreFull` and replayed, K2
  acknowledged `on_disk`), `a_record_from_a_peer_the_store_refuses_is_not_appended_to_the_wal` (seen failing first:
  `in/x` on A's WAL), `a_grant_answered_store_full_does_not_stand_after_a_crash` (`src/agent/http/grants.rs`; seen failing first: a `507` grant
  replayed), `a_registration_the_store_refuses_holds_nothing` (seen failing first: `holds()` true). Review round 2 (N1): replay
  applies no cap (`store::apply_and_notify_uncapped`, the one replay path in `lifecycle.rs`), so a write acknowledged
  after a tombstone freed its slot survives a crash whatever the WAL's order:
  `replay_restores_an_acknowledged_write_whatever_the_wal_order_of_the_slot_it_took` (seen failing first: K, acknowledged
  `on_disk`, absent after the restart). *"answered by name (`507 store_full`)"* —
  `ReceiptError::StoreFull`; `POST /gateway/kv`, `/gateway/kv/quorum` at `min_acks` 0 and 1, `govern/topology-override`
  and the prompt `PUT`: `a_full_store_is_answered_507_store_full_by_every_kv_write_door` (`src/agent/http/http_tests.rs`; the prompt `PUT` under feature `llm`; seen failing first: `200`;
  the review's nit — no `operation_id` on a 507 from a door that makes none — seen failing first too). A mint the store
  refuses: `store_full` (-32027; raw route 507), and a refused re-assertion is not counted, and an agent's grant
  request the store refuses fails at once naming `store_full`:
  `a_mint_or_a_reassertion_the_store_refuses_is_answered_store_full_and_not_counted` (`src/agent/call_mint_tests.rs`),
  `a_grant_request_the_store_refuses_fails_at_once_naming_store_full` (`src/agent/http/grant_tests.rs`; seen failing first: -32025 and counted; a 3 s
  wait). *"with `application` in the receipt"* — the 507 carries `application: refused`, a 200 `application: applied`
  on `POST /gateway/kv`, both quorum answers, `govern/topology-override` and the prompt `PUT` (same test; `LocalApplication::tag`, pinned by `the_application_tags_are_the_wire_vocabulary`, `mycelium-core/src/receipt.rs`). *"changes a `floor_*` pin in
  the open"* — `docs/design/contracts-receipts.md` §8's new rows (`:285-286`). *Siblings* `grants.rs` and `call_issuer.rs`:
  `a_grant_or_call_record_the_store_refuses_is_not_answered_as_written` (`src/agent/http/grants.rs`; seen failing first: `Ok` at the cap); the grant
  routes answer `507 store_full`. The WASM host's publish: `a_line_the_full_store_refuses_is_answered_store_full` (`mycelium-wasm-host/src/gateway.rs`).
  *Not built:* the fire-and-forget writers that answer nothing — mailbox, overlay, capability, opacity, consensus and
  emergent-group records, the soft-state re-assertion and withdrawal (`HeldKey::reassert`, `kv_persist.rs:276-290`, and the refresher in
  `run_kv_persist_task`, which apply and gossip without reading the cap's refusal and append nothing to the WAL; and `apply_withdrawal`,
  which also hands a refused successor value to the WAL; found by reading at the closure's check of 2026-12-05), and the quorum evidence write (`connection.rs`, `sys/quorum/…`) — still append and gossip a
  value the store refused; the SDKs raise their generic HTTP error
  on `507` (no named error class, no `application` on `KvReceipt`); and CR2's use marker (`write_owned_kv_reporting`)
  keeps the use standing on a refused marker (`grant_use_not_stored`, fail closed) — giving the use back now that the
  marker is neither synced nor gossiped would be a decision, not taken in #863.
- **ER44 · Scatter with bad addresses** *(R25, Low; wider)* — `mesh.rs:795` `filter_map` drops them; with only bad
  addresses nothing is dispatched yet the door records `Unknown` and the caller gets an unfixable 504. Reject the
  whole list with 400 before the door decision (recommended). S.
  **State: delivered, released in v2.41.0 (bucket K, #863, merged `f9c8ff92`, 2026-11-30; checked at `main` `d8d1e3cf` 2026-12-05).** *"Reject the whole list with 400 before the door decision"* —
  `gw_scatter` (`src/agent/http/mesh.rs`) answers `400 invalid_targets` naming each bad entry (`index`, `value`) before `door::decide_raw`; an
  empty list too (nothing to dispatch is the same unfixable 504):
  `a_scatter_with_a_bad_address_is_refused_whole_before_the_door_decides` (`tests/exposure_doors.rs`; only-bad, empty
  and one-good-among-bad all `400`, no `gateway:scatter` record, nothing taken — seen failing first: `504`, `504`,
  `200` with the item taken, six records). With it (#863's review, M5): a `min_ok` above the number of targets is `400
  min_ok_unreachable`, as early (same test; seen failing first: `504` after the take ran). The only door that parses addresses: the Rust `scatter_gather` takes
  `NodeId`s, and `rpc/call` already refused a bad `target` with 400.
- **ER45 · Replay's interval ignores Skip/Delay and anchors at first poll** *(R26 sim, Medium + Low; extends ER33)* —
  `sim_seam.rs:788` always adds one period, `:744/:785` anchor at the first poll; 22 of 23 production tickers use
  Skip or Delay, so tick completion times replay wrong (decision order holds). Copy tokio's next-deadline rules. S–M;
  re-records any corpus it moves, in the open.
  **State: delivered, released in v2.41.0 (bucket K, #863, merged `f9c8ff92`, 2026-11-30; checked at `main` `d8d1e3cf` 2026-12-05).** *"Copy tokio's next-deadline rules"* — `sim_seam::next_deadline`
  (`Burst` the grid, `Delay` now + period, `Skip` the next grid point, on time within 5 ms) and the replay's deadline
  anchored at the ticker's creation: `a_replayed_ticker_keeps_tokios_next_deadline_rules` (`mycelium-core/src/sim_seam.rs`; recorded and replayed tick
  times equal for all three behaviours — seen failing first for all three, e.g. `Delay` recorded `[21, 87, 118, 148,
  178]`, replayed `[22, 88, 94, 112, 142]`). *"re-records any corpus it moves"* — none moved: a recording's requests
  are unchanged (nominal waits), no file under `tests/replay-corpus/` changed, and the replays `faults_replay`, `faults_recovery_replay`, `decision_trace_replay` and
  `schedule_replay` pass unchanged.

**T · CLI and binaries** (`src/main.rs`, `src/bin/`, `doctor.rs`)
- **ER46 · `doctor` names the wrong source** *(R25)* — `doctor.rs:269` compares values, not presence; breaks
  `diagnostics.md:55`. Recover presence from the file's keys and the applied env vars. S–M. **State: delivered, released in v2.41.0 (bucket T, #862, merged `cc0d1fb5`); closed on evidence below.**
- **ER47 · A trailing option without its value passes** *(R24 wire-check, R26 explain)* — `main.rs:240-245`
  (`--schemas`, `--library`, `--revision`: a trailing `--library` silently checks without the library), `:702-706`
  (`--target`), and `mycelium-artifact verify --descriptions` (`:264`). One shared parser rule. With it, low: `tls`
  subcommands' `--help` exit 2 (R26), the DOT export's name collisions and escaping (R24, ER34), the catalogue's
  partial export links (R27). S. **State: delivered, released in v2.41.0 (bucket T, #862, merged `cc0d1fb5`); closed on evidence below.** *Not built:* `skill_arg` not run against the old loop (stated in #862).
- **ER48 · A skill manifest without `max_concurrent` panics at startup** *(R28, High → Medium)* —
  `runner.rs:30-33` `Semaphore::new(usize::MAX)` panics after the skill is advertised (resolvable ~180 s); the guide's
  own example (`05-skills.md:291`) omits it. Refuse 0 and > `MAX_PERMITS` at load; **decision:** omitted means no
  limit, documented, the semaphore built before advertising (recommended). S. **State: delivered, released in v2.41.0 (bucket T, #862, merged `cc0d1fb5`); closed on evidence below.** *Not built:* `ProxyLimits::max_buffered_bodies` above `MAX_PERMITS` still panics (stated in #862).

**Bucket T, closed on evidence (PR #862, merged `cc0d1fb5`, released in v2.41.0; checked at `main` `d8d1e3cf` 2026-12-05; the independent review is the PR's).**
- **ER46.** *"Recover presence from the file's keys and the applied env vars"* — `doctor::file_keys` (the file's keys,
  flattened as the JSON form is) and `Presence::from_env` over `GossipConfig::ENV_OVERRIDES` (every variable
  `apply_env_overrides` reads; `env_overrides_table_names_every_variable_read` holds the two equal), combined in
  `effective_fields_present` (`src/doctor.rs`), which `run` uses (through `run_inner`). *A file key at its default value is `file`*:
  `a_field_the_file_sets_to_its_default_value_is_the_files` (`src/doctor.rs`; failed first: `left: Default right: File`). *An override
  equal to the default or the file's value is `env`*: `doctor_names_the_layer_that_set_a_field_even_at_the_same_value`
  against the binary (`tests/cli_json.rs`; failed first: `left: "default" right: "env"`) and
  `the_source_is_the_layer_that_set_the_field_not_a_value_comparison`. *`diagnostics.md:55`*: now true, and says so (`docs/operations/diagnostics.md:56-58`).
- **ER47.** *"One shared parser rule"* — `option_value` in `src/main.rs` (every subcommand and the node's own options;
  `secret_value` for `--token`, which may begin with `--`), `option_value` in `mycelium-artifact`, the stem's `val`,
  `skillrunner`'s `skill_arg`: no value, or a `--` option where it should be, exits 2 naming the option (the node's
  options: `main`'s error, exit 1). *`--schemas`, `--library`, `--revision`, `--target`, `verify --descriptions`*:
  `an_option_without_its_value_is_refused_naming_it` (`tests/cli_options.rs`; 29 command lines, two under feature
  `gateway` — 26 before #862's review; failed first: `wire-check … --library` exit 1),
  `the_nodes_options_need_their_values_too`, `mycelium_artifact_refuses_an_option_without_its_value`,
  `mycelium_stem_refuses_an_option_without_its_value`, `skill_without_its_value_is_refused_by_name`. The low items:
  *`tls` subcommands' `--help` exit 2* — `help_on_tls_and_dev_subcommands_is_exit_0` (`tests/cli_options.rs`; failed first; `dev` too). *The
  DOT export's collisions and escaping* — `the_dot_export_keeps_every_node_apart_and_every_string_quoted` (`src/wire_check.rs`; failed first).
  *The catalogue's partial export links* — `a_partial_catalogue_links_only_to_the_rules_it_holds` (`mycelium-core/src/rule.rs`; failed first).
  Found building it, fixed: `mycelium-artifact verify` of a path with no manifest created it and read `ok`, exit 0 —
  `verify_of_a_path_with_no_manifest_is_refused_and_creates_nothing` (`mycelium-wasm-host/src/tools.rs`; failed first); #862's review widened it to a store
  URL and to `list` (`object_store_source_verify_and_list_refuse_a_store_with_no_manifest`,
  `list_of_a_path_with_no_manifest_is_refused`, each failed first), made `skillrunner --skill`'s refusal exit 2 (`skillrunner_refuses_skill_without_its_value_with_exit_2`,
  `tests/cli_options.rs`), and
  read `-` and one letter as an option too (`a_negative_number_is_a_value_not_a_missing_one`, `tests/cli_options.rs`, holds the boundary). *Not built, stated in
  #862:* `skill_without_its_value_is_refused_by_name` tests the extracted `skill_arg`, so it was not run against the old
  loop (which already refused a trailing `--skill`, with the generic usage line).
- **ER48.** *"Refuse 0 and > `MAX_PERMITS` at load"* — `SkillFile::validate` (`src/bin/skillrunner/config.rs`);
  `validate_refuses_a_max_concurrent_of_zero_or_past_the_limit` (failed first). *"Omitted means no limit, documented"* —
  `runner::Limit::Unlimited` (`src/bin/skillrunner/runner.rs`), no semaphore; `an_omitted_max_concurrent_is_no_limit_and_does_not_panic` (failed first:
  `a semaphore may not have more than MAX_PERMITS permits`); the guide's minimal example now says so (`docs/guide/05-skills.md:315-320`). *"The semaphore
  built before advertising"* — `Limit::new` in `skillrunner`'s `run` (`src/bin/skillrunner/main.rs:125`), before `advertise_capability` (`:130`); by reading, no test
  (the binary's start needs a model endpoint). *Not built, stated in #862:* `ProxyLimits::max_buffered_bodies`
  (`activation_egress`) above `MAX_PERMITS` still panics — an embedder-set field read from no file.

### Low — one batch, mostly outside the Rust build
- Ops console (R25 ×3): Integrity reads a missing `fleetView.nodes`; unknown peer age shown as 0 ms; the `u64` store
  hash loses digits through `r.json()`. With them the gauge `mycelium_emergent_max_staleness_ms` exported as 0 when no
  peer is heard (an isolated node looks fresh; no alert fires) — drop the sample when unknown (recommended). The
  render job checks panels render, not values.
- Metrics (R27 ×3, into ER36): gateway zero-ack writes and deletes uncounted (and every direct `apply_and_notify`
  writer); the entry gauge counts tombstones (`store.rs:955`, `node.rs:161`; `sys/health` and `diagnose_fleet` too —
  decide explicitly); the RPC latency panel queries `_bucket` of a summary (also `gossip_control_lane_connect_ms`) —
  **decisions:** what each counts; histograms recommended.
- `mycelium-reason` checkpoint quota (R23 ×2): a failed repair keeps its reservation; a shrinking repair at quota is
  refused (`blob.rs:222-250`). Both fail closed.
- Python (R25, R26): the template's `PORT = 8300`; `scatter_gather` docstring `result_b64`; `typed.py:84` stops at
  the first balanced brace (and its twin, a `{name}` in prose) — return the first span that parses; `call_typed`'s
  context typed `dict[str, Any]` where the gateway takes strings.
- Federation (R24): a late catalogue sighting replaces a newer one (`catalog.rs:133-143`); the built-in client is not
  affected.
- Docs (R26, into ER35): chapter 24's award example neither compiles nor uses the verified planner
  (`plan_award_verified` with a signed close).

**State of the non-Rust half:** delivered (#898, merged `4eb1ed36`), released in v2.42.0 — the Ops Console's three (the
`staleness_known` reading, the member count from `view_confidence.peers_known`, every digit of the store hash; the
render job's `values-fleet` and `values-stub` cases), the four Python items (the template reads `GOSSIP_HTTP_PORT`, else
`http_port` from `node.toml`, and refuses a configuration with neither; the docstring says `result`; the first span that parses; `dict[str, str]`) and chapter 24 (quoted from
`mycelium-commitment/tests/guide_award.rs`, which compiles and runs it). Each failed first; the commits say how.
**Not built here:** the gauge `mycelium_emergent_max_staleness_ms` at `0` with no peer heard, and the Diagnose caveat's
"stalest 0 ms" for an isolated node (`src/agent/emergent.rs`, shown on the console's Diagnose tab; found in #898's
review) — both Rust, for the Rust low-batch PR — and the metrics, quota and federation bullets.

**State of the Rust half:** delivered (#902, merged `b0dbf50b`), released in v2.42.0; each promise beside its evidence.
*Staleness gauge (R25):* no sample while no peer is heard — `an_isolated_node_exports_no_staleness_sample`,
`the_first_scrape_after_a_peer_is_heard_exports_the_fresh_staleness` (`src/lib_tests.rs`); §190. *Diagnose caveat
(R25):* `the_partial_view_caveat_says_staleness_is_unknown_when_no_peer_is_heard` (`src/agent/emergent.rs`).
*Metrics (R27, into ER36):* every local write and delete counted — `mycelium_core::ops::count_local_write`,
`every_direct_local_write_is_counted` (`src/agent/http/http_tests.rs`), §191; the entry figure counts live entries
with tombstones beside it — `the_entry_figure_counts_live_entries_and_tombstones_stand_beside_it` (`emergent.rs`),
`stats_and_the_entry_gauge_count_live_entries_with_tombstones_beside` (`http_tests.rs`), §188; the latency metrics are
histograms — `the_latency_metrics_are_exported_as_histograms` (`http_tests.rs`),
`every_histogram_the_workspace_records_has_its_buckets` (`lib_tests.rs`), `mycelium::metrics_buckets`, §189.
*Quota (R23):* `a_repair_releases_its_growth_on_failure_and_a_shrinking_repair_passes_at_quota`
(`mycelium-reason/src/blob.rs`). *Federation (R24):* `a_late_sighting_does_not_replace_a_newer_one`
(`src/federation/catalog.rs`).

### Not defects
The HLC sharing a peer's stamp at the top of its 16-bit counter is the documented boundary (`hlc.rs:44-47`). A quorum
write with a memory-only peer waits ~1 s for the full replica report — an optimisation to consider.

### Coverage the reviewer states it did not reach
Line and branch coverage unmeasured (R28's "80/80" counts an area once); no Kubernetes, Prometheus or Grafana server;
OIDC, audit export and KMS against local stand-ins; one of seven fault classes (restart), orderly restarts only; wiki
gossip transport, curator election, LLM reconciliation and remote Git publication not exercised; CLI on macOS only.
