# The third-party engineering review of 2026-11-26 — verification and the plan that answers it

**Status:** **rev 0.4, 2026-11-30 — tier 1, tier 2's four buckets and bucket W merged; released in v2.41.0 with buckets T and K.** Tier 1 (ER1–ER9,
ER6-T) #839–#847, with ER5 PR 2 #871 ([`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md));
ER10 #849; tier 2 (§8) D #851, C #852, B #853, A #854, with the follow-ups E1 #855 and E2 #857; rounds 23–28 (§9)
bucket W (ER39–ER42) #858; bucket T (ER46–ER48) #862; bucket K (ER43–ER45) #863. Open: §9's low batch, tier 3, ER19, ER26, D1. Earlier:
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
mixed versions must drain both shapes. **Size S–M. State: buildable (D9).** **State now: delivered (#840), released in v2.41.0; closure in #840 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §3.**

#### ER2 · A schedule's period can be lengthened *(R6-02; with R6-05)*

On success the marker is written as `max(old, new)` under the new period (`src/schedule.rs:711-714`), and
`fleet_last` then ignores it as too far ahead (`:356-375`), so the due slot runs again every check interval, with
no bound. Lengthening a period is the documented rollout (`:36-39`, `docs/features/recurring-work.md:84-86`);
shortening is safe. **A phase change is not** (rev 0.2): after a phase increase the writer can record `slot + 1`
under the new phase and that slot is never run; and a wall clock stepped back by more than 64 slots re-runs every
due slot with no period change at all. One rule fixes all three — the writer never keeps an entry the reader would
leave out — and with it an entry already written is replaced by the next run, so no route is needed to clear one. R6-05 rides with it: a late slot whose runs all fail is retried, and the trace line at `:720`
says it is not; correct the line. **Size M. State: buildable (D14).** **State now: delivered (#844), released in v2.41.0; closure in #844 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §4.** *Not built:* the clock-step-back re-run (D14b amended; ER2-F1 a stated limit).

#### ER3 · A transient tuple space does not recycle effect ids *(R4-01)*

`operation_id` is `tuple/{ns}/{stage}/{id}` (`mycelium-effects/src/tuple_consumer.rs:86-88`) and a transient
space's `next_id` restarts at 0 (`mycelium-tuple-space/src/store.rs:171`); `persist: false` is the default. After a
restart, new work carries an old id and the destination acks it `Replayed` — a receipt for a commit that never
happened, against the ack-rung rule. The same holds with `persist: true` and a deleted or changed `wal_path`.
The destination does compare content: a reused id with a changed payload is a `Conflict` left in flight for good,
and only a reused id with the same bytes is acked `Replayed`. The designed shape (rev 0.2): a fresh id space starts
at `wall_ms << 10`, never at zero, in the tuple space and the blackboard, with the clock assumption named; a
lineage in the operation id is exact and a week or more. **Size S–M. State: buildable (D3a of the implementation plan).** **State now: delivered (#842), released in v2.41.0; closure in #842 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §5.**

#### ER4 · One capability, one running build *(R12-01)*

`started_caps` is a per-round local (`mycelium-wasm-host/src/provisioner.rs:1009`) and the lasting reservation is
keyed by artifact (`:712`), so a sibling build of the same name starts on the next tick and
`deliver_to_handlers` fans the call out to both (`mycelium-core/src/signal.rs:392`). Two versions of one name
coexist in a catalogue during any upgrade. Sibling: an install started by the presence pass does not stop the
demand pass starting another on the next round. ER20's fix (choose the matching entry) must not add a second
install, or it recreates this. **Size M. State: buildable; do before ER20.** **State now: delivered (#846), released in v2.41.0; closure in #846 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §6.** *Not built:* the retire-then-replace PR (D4a).

#### ER5 · A replaced or dropped stem stops what it started *(R14-01; with R14-02, R13-07)*

A replaced provisioner is dropped with no `uninstall` (`mycelium-wasm-host/src/stem.rs:538`), the serve loop's
`JoinHandle` detaches, and the retired component keeps its `cap.invoke` receiver (`runtime.rs:724`, `:740`). The
same belief — that dropping a handle stops its task — is in `Drop for Stem` (`stem.rs:694-703`, which aborts only
the ticker), in the re-probe round's detached tasks (`activation.rs:475`), and in the mesh source's doc
(`mesh_source.rs:86-87`). One row: every task a stem or provisioner spawns is stopped when its owner goes.
**Size M. State: buildable.** **State now: delivered (PR 1 #843, PR 2 #871), released in v2.41.0; closure in #843 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §7 (PR 2's).**

#### ER6 · A promoted blackboard does not bring back, or reuse, what was completed *(R11-01, R11-04)*

`sync_from` adds snapshot facts and never retires a WAL-restored fact the snapshot lacks
(`mycelium-blackboard/src/lib.rs:673-695`); the snapshot carries live facts only, and `post_with_id` fences past
live ids only (`store.rs:170`), where a single store fences past acked ids too. Siblings: a lost fire-and-forget
`replicate` ack leaves the same fact on a live mirror with no restart; and `MirrorIndex::admit` (`lib.rs:278-280`)
would refuse a new fact that carries a reused id a third node saw acked. The feature page says exactly-once
processing is not built (`docs/features/blackboard.md:52`); that covers a re-queued claim, not an acked fact
returning. **The fix is not *retire what the snapshot lacks*** (rev 0.2): absence is not proof of an ack, and that
rule destroys an unacked fact in three cases. The primary keeps a bounded memory of acked ids and sends it with the
snapshot. **Size M–L, two PRs. State: buildable (D6a–D6d of the implementation plan).** **State now: delivered (PR A and B, #847), released in v2.41.0; closure in #847 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §8.**

#### ER6-T · The tuple space's failover twin *(found by ER6's design, 2026-11-27; by reading, not reproduced)*

Three forms of ER6's flaw in `mycelium-tuple-space`: compaction drops `Ack` records (`store.rs:1409-1426`), so a
mirror that was away for an ack is never told; a transient primary's `state_chunk` is live `Put`s only
(`:789-833`); and a restarted mirror's index is unseeded (`lib.rs:338`), so a replicated `Ack` for a restored item
is not applied and a backfilled `Put` for a restored id is pushed twice. Its id fence is sound. **Size M. State:
reproduce first (D6e), then rank.** **State now: delivered (the fence half only, with ER6, #847), released in v2.41.0; closure in #847 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §8.** *Not built:* the rest of the row, still to be reproduced before it is ranked (D6e).

#### ER7 · Keyed outputs do not share a slot *(R11-03; with R11-10)*

`dispatch_keyed` overwrites `keyed_entries[key]` and still increments depth
(`mycelium-tuple-space/src/store.rs:405`, `:431-438`): one output is lost and the depth leaks until restart. R11-10
rides with it: a direct hand-off is counted by the producer and again by the woken taker (`:252-255`, `:346`,
`:477`; `put_with_id` at `:615-618` the same), and the in-crate identity test never parks a successful taker. Two
more paths overwrite a keyed slot (rev 0.2): a lease-expiry requeue (`:678`) and WAL replay (`:201`); and the keyed
waiters have the same one-slot fault. The designed rule is a queue per key, for entries and for waiters.
**Size S–M. State: buildable (D7a of the implementation plan).** **State now: delivered (#845), released in v2.41.0; closure in #845 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §9.**

#### ER8 · A live log subscription misses nothing it should deliver *(R8-01; with R8-09)*

`subscribe_log` advances an HLC-only cursor (`mycelium-core/src/kv_handle.rs:565-566`) while the scan orders by
`(hlc, key)`, so an append with an equal stamp, or a late remote append with a lower one, is skipped. The gateway's
SSE log route has the same cursor (`src/agent/http/overlay.rs:692`, `:701`). R8-09 rides with it: both loops await
only a change, so a disconnected client on a quiet stream leaves a task and a prefix watcher. The ticket's
criterion, *arrival order, exactly once*, cannot be met by an `(hlc, key)` cursor. **Size M. State: buildable (D10)** **State now: delivered (#839), released in v2.41.0; closure in #839 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §10.**
(which contract the subscription promises).

#### ER9 · A governed group's `gcap/` follows its membership *(R10-01)*

The watcher excludes governed groups from both join and leave (`src/agent/emergent_groups.rs:209-210`, `:254`), the
governor writes only `grp/` (`membership_governor.rs:345`), and wiring reads only `gcap/` (`wiring.rs:135`). After
a drain and a join, dispatch selects the old, empty group and reports a send. Siblings in the same task: the
`requires` opacity tracking is skipped the same way, and electorate groups never project `provides`.
**Size M. State: buildable.** **State now: delivered (#841), released in v2.41.0; closure in #841 and [`engineering-review-urgent-fixes.md`](engineering-review-urgent-fixes.md) §11.** *Not built:* the second PR (D9b), the readers' check of a `gcap/` contributor against `grp/`.

### Tier 2 · Medium: real defects, contained or with a narrow trigger

#### ER10 · Two registrations of one name do not withdraw each other *(R6-06, R10-03, R21 two editions, R22 MCP replacement)*

The persist task tombstones its key when cancelled, whoever else is writing it
(`mycelium-core/src/kv_persist.rs:133-143`). Callers: `advertise_capability`, `declare_requirement` and the group
form (`src/agent/capability_handle.rs:105`, `:289`, `:423`), the gateway's client advertisement
(`src/agent/http/caps.rs:139`), `advertise_persistent`, the prompt handle (`llm_handle.rs:89`), MCP tools
(`src/agent/mcp.rs:213-227`) and bridged MCP servers (`:538-550`). The guard belongs at the node — a per-name
generation or count — not at Layer I and not on a KV read. R21's variant also needs a `req/` key that tells two
filters apart, or a refusal at load as `[[activation]]` has (`src/capability_config.rs:1306`).
**Size M–L, two PRs. State: buildable; tier 1 by D3, after ER4 and ER5.** **State now: delivered (#849), released in v2.41.0; closure in #849.**

#### ER11 · The agent's own records go to the WAL *(R7-03; with R12-03, R8-04)*

`tombstone` applies and gossips and never hands the delete to the WAL (`src/agent/mailbox.rs:183-195`), so an
acked message returns after an abrupt restart, against the *apply, then WAL* invariant. The state machine's state,
counter and policy writers have the same shape (`state_machine.rs:744`, `:799`, `:820`; `write_owned_kv` at
`:959-963` does append). About forty non-test sites in `src/` apply and gossip with no WAL call, many of them soft
state by design, so the row starts with the enumeration (rule 1) and says which are meant. R8-04 rides with it: a
policy whose map keys cannot be serialised is silently not published (`:823`). **Size M. State: buildable.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

#### ER12 · The WASM-host gateway's publish answer names its rung *(R15-01)*

`gateway.rs:94-95` reports `kv.set`'s `false` as *not written*; `false` includes *applied locally, queue full*
(`mycelium-core/src/kv_handle.rs:64-73`). Use the receipt path the core gateway's KV route uses
(`src/agent/http/kv.rs:84-97`). **Size S. State: buildable.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER13 · The declare watcher keeps track of what it declared *(R10-02, R10-05; with R10-12)*

A PUT error returns before the skill is recorded, a DELETE's result is discarded, and `seen` is set regardless
(`src/declare.rs:256-273`); a 5xx is classed `Rejected` and never retried (`:63`, `:239-241`). Worse paths the
tickets miss: an edit deletes the old handle first, so a 5xx on the new declare leaves a healthy unit undeclared;
`Watch::retract` handles units only, so Ctrl-C leaves every template; and a restarted watch does not know what its
predecessor declared. R10-12 rides with it (the `{{ input }}` warning, `:259`). **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closure in #853.**

#### ER14 · Provider ranking is a total order *(R10-11; with R7-07)*

`cmp_optional_capvalues` maps *incomparable* to `Equal` (`src/agent/wiring.rs:205-223`), against the type's doc
that such values sort to the end (`src/capability.rs:57-60`), and `Integer` against `Float` is incomparable
(`:324`). R7-07 rides with it: `Ne` matches across types (`:340`), against "type-cross constraints always fail".
**Size S–M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closure in #853.**

#### ER15 · A standing watch learns of an expiry *(R10-07)*

The watch loops wake only on a key change (`src/agent/capability_handle.rs:214-216`, `:488-492`) and expiry is a
judgement made at read, so a watcher hears of it only when another provider writes. The feature page says the
watch discards stale advertisements (`docs/features/capability-discovery.md:8-9`). The fix needs a timer, through
`sim_seam`. **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closure in #853.**

#### ER16 · A prefix scan sees every key under its prefix *(R8-02)*

A slash-less prefix that equals a first segment reads only that bucket (`mycelium-core/src/store.rs:927-939`).
Internal callers pass slash-terminated prefixes; application callers and `GET /gateway/kv/keys` do not have to.
**Size S. State: buildable.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

#### ER17 · An identical tombstone is not a new change *(R8-06)*

`lww_wins` is true for an equal-stamp tombstone, an identical one included (`store.rs:591-595`), and anti-entropy
re-sends a divergent bucket's tombstones (`connection.rs:771-782`), so held tombstones wake prefix watchers every
round. The fix stays in the LWW comparison and changes an ack's meaning. **Size S–M. State: buildable.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

#### ER18 · The librarian's manifest handling *(R13-01, R13-02, R13-03; with R13-05)*

Three defects on one path. The mirror task reads the library store's manifest while reconciliation reads
`--manifest-source` (`bin/mycelium-stem.rs:199-222`). A missing manifest loads as an empty one and tombstones the
publisher's catalogue (`catalog.rs:449`, and `object_store_source.rs:190`); the rule that fits *detection, not
prevention* is: manifest absent and the KV holds our rows, skip the pass and count it. A cancelled stage leaves its
`.part` file (`http_source.rs:444-450`); the realistic trigger is a shutdown mid-mirror, so a drop guard is not
enough and the row adds a sweep at open. R13-05 rides with it. **Size M. State: buildable.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER19 · Staging does not hold the stem's ticker *(R14-03; with critique row CR7)*

The ticker awaits `try_stage` for each entry in turn (`stem.rs:513-519`) before the provisioning round, the health
pass, shedding and `stop`. Staging before the round is a recorded decision (`zero-gaps.md` D1); doing it inline is
not. Built with CR7's *provenance before staging*. **Size M. State: after CR7's text is agreed.**

#### ER20 · The provisioner chooses by what was asked for *(R12-02, R17-01)*

The demand pass builds a name-only filter (`provisioner.rs:1031-1033`), so the first catalogue line wins and blocks
the matching one; the presence path is already attribute-aware (`:1122`). Hosted state is keyed by digest alone
(`:712`, `:1140-1143`), so a second signed name for the same bytes is reported `already_hosted` and never served.
**Size M. State: after ER4.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER21 · The artifact tools *(R19 publish retry, R19 description verification, R20 damaged blob; with R19 list keys)*

Re-running a publish replaces an accepted row with an un-accepted one (`tools.rs:112-120`, `catalog.rs:486-493`);
keep the acceptance only for byte-identical signed content, re-verified. `verify --descriptions` reads the oldest
row for a capability (`tools.rs:305`), so it fails after the first version bump. A republish returns success over a
damaged blob because `path.exists()` is the whole check (`artifact.rs:270`). The `list` renderer writes keys and
values with Rust `{:?}`, which is not TOML escaping. **The blob-reuse gap of §1 belongs here if D4 confirms it.**
**Size M, two PRs. State: buildable; the reuse gap waits on D4.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER22 · The store backends the tools advertise *(R19 store backends)*

`object_store` is built with `aws` and `gcp` only (`mycelium-wasm-host/Cargo.toml:75`); the CLI help, the module
doc, `docs/operations/artifacts.md:281-283` and `what-is-proven.md:163` name HTTPS and Azure. **Size S.
State: buildable (D8: the documents and the help are corrected).** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER23 · A hosted tool's schema and result *(R22 MCP discovery schema; with R12-04)*

The host registers a `{description, inputSchema}` envelope as the schema (`runtime.rs:673-686`) and the gateway
wraps it again (`src/agent/http/mcp_bridge.rs:72`), against `src/lib.rs:130`. Flattening at the host also fixes an
old gateway in a mixed fleet; it changes a value shape the project's own test pins (`provisioner.rs:2387`). R12-04
rides with it: a reply is classed an error by its first bytes (`runtime.rs:703-705`). **Size S–M. State:
buildable.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER24 · The LLM bridge does not invent an answer *(R20 missing completion; with R14-04)*

A reply with no content becomes an empty string and `Ok` (`src/agent/llm.rs:187-190`; the SSE path at
`llm_bridge.rs:404`), against the bridge's own rule at `:393`; `src/bin/skillrunner/llm.rs:243` already returns
`NoChoices`. R14-04 rides with it: two `[[serve]]` entries for one name are held by index and registered by name.
**Size S–M, two PRs. State: buildable (D7).** **State now: delivered (PR 1 only, tier 2 bucket C, #852), released in v2.41.0; closure in #852.** *Not built:* PR 2 (R14-04, two `[[serve]]` entries for one name).

#### ER25 · Activation work runs off the executor *(R21 activation callback; with R12-06)*

The path-only hook runs inline (`runtime.rs:965-967`) where the entry hook uses `spawn_blocking`; the component
source's read and verify run inline too (`:595-598`). **Size S. State: buildable.** **State now: delivered (tier 2 bucket C, #852; follow-ups E1 #855), released in v2.41.0; closure in #852.**

#### ER26 · A2A's three readings of a cancelled task *(R9-01 remainder; with R9-02)*

What §3 lists as not fixed. `TaskReservation::complete` returns nothing, so neither caller can know its write was
refused. R9-02 rides with it. **Size S–M. State: belongs to I4; the non-blocking option by D13.**

#### ER27 · The TypeScript SDK *(R22 Eve void result, R22 Eve partial unit; with R8-03, R8-05)*

A void tool's result is `undefined` and the `text` field is dropped (`mycelium-ts/src/eve.ts:706`, `:644`). An
interrupted `declareEveAgent` loses the unit handle (`:757-773`); the error should carry the handle, and prompts
must not be removed on failure. `shardFor` and the companion clients (`blackboard.ts`, `tuple.ts`, `wiki.ts`) call
`fetch` with no signal; the SSE reader does not check an already-aborted signal (`sse.ts:51`, `:83-85`).
**Size M. State: buildable.** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closure in #851.**

#### ER28 · The Python adapters *(R5-01, R5-02, R21 Strands read; with R21 checkpoint cursor)*

Strands: a fresh token on every versioned write fences the writer's own retry (`store.py:463`, `:630-636`), and a
read of an unused id claims it by consensus so a later create is refused, for good (`:353-368`, `:480`). LangGraph:
pending writes are sorted by task id, and `task_path` is stored and never read (`saver.py:603`); the list cursor
compares only the id while the scan sorts full keys. **Size M. State: buildable; R5-01 needs LangGraph's reference
order read first (§7).** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closure in #851.**

#### ER29 · The blackboard predicate and an identical consensus retry *(R11-02, R11-06)*

`eq` and `present` on one key insert into a one-constraint map, so the later wins
(`mycelium-blackboard/src/lib.rs:100-109`). An identical re-proposal reports `Superseded` unless under a lease
(`src/consensus.rs:1967-1969`); the fix is a distinct *already decided* outcome, and must not make a re-proposal
succeed on the raw path, because `try_lock` on a held lock relies on `Superseded`. **Size S each, two PRs.
State: buildable.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

#### ER30 · The wiki's revisions and schema evolution *(R6-01, R6-03; with R6-04, R6-08, R6-09)*

A wiki read resolves each id to its newest object before the manifest commits (`mycelium-wiki/src/fs.rs:263-267`),
against `fs.rs:15-17`. A rename whose destination cannot be set removes the source and returns `Ok`
(`src/schema_evolution.rs:141-144`), against the module's "detect, do not guess"; a rename onto an existing
destination overwrites it. **Size M. State: buildable; R6-01 is the correction of D6.** **State now: delivered (tier 2 bucket D, #851), released in v2.41.0; closure in #851.**

#### ER31 · The governors *(R9-03, R9-06; with R9-10)*

`apply_fleet` merges only the fields an intent names, so a narrower intent leaves the old ones applied
(`src/agent/tuning_governor.rs:374-391`; the timing governor the same), against `docs/operations/tuning.md:129-131`.
`diagnose_fleet` escalates every conflicting group on the aggregate flap count (`emergent.rs:1146-1160`). An
inverted membership band is accepted by both publishers, and since any member can write the key, the readers
should reject it too. **Size M. State: buildable.** **State now: delivered (tier 2 bucket B, #853), released in v2.41.0; closure in #853.**

#### ER32 · The evidence readers *(R7-02; with R7-08, R22 omitted provenance, R22 field equality)*

`chain_rows` joins on `operation_id` and never reads `attempt_id` (`src/closure.rs:232-248`), against the module's
"same attempt"; production executions are captured, not reconstructed, which is why this is medium. A record's
`index` is a count of accepted records, so one unparsed line mis-indexes a file. In replay, `attributable` looks
only at the inputs still present (`mycelium-core/src/decision.rs:672-674`) — latent, since nothing sets
`inputs_dropped` today — and `compare` uses a display string that loses field boundaries (`:664-666`).
**Size M. State: buildable; a third "indeterminate" outcome would change `explain`'s JSON.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

#### ER33 · The simulator's adapters *(R10-06; with R10-08, R10-09)*

The draw counter lives in a `Seams` the core adapter rebuilds on every call
(`mycelium-core/src/sim_seam.rs:481`), so each named stream yields one value per seed. A fix changes every seeded
draw, so the seed-recorded corpora are re-recorded. A bundle written into a used directory keeps the old witness
(`mycelium-sim/src/bundle.rs:144-173`) — replace coherently; refusing a non-empty directory would break the
project's own corpus re-record. Recorded text is written raw (`trace.rs:113-125`); refuse at write. **Size M.
State: buildable.** **State now: delivered (tier 2 bucket A, #854; follow-ups E2 #857), released in v2.41.0; closure in #854.**

### Tier 3 · Low: batches

- **ER34 · wire-check's readings** *(R7-05, R7-06)* — the presence floor and the type-cross error, read against
  D17. A warning is the better target for R7-06 than silencing the error. **State: buildable (D11).**
- **ER35 · Sentences that over-claim** *(R7-10, R8-08, R9-09, R10-04, R13-04, R13-08 and its R19 extension, R18-01,
  R22 deleted prompt)* — each is a document or doc comment that promises more than the code does; correct the
  sentence, and for R10-04 state the contract (D12).
- **ER36 · Diagnostics and counters** *(R11-08, R11-09, R12-08 and its R21 second site, R12-09, R14-07, R15-02 with
  R16, R19 delayed markers, R20 host instantiation counter)* — a figure or a message that misleads an operator;
  nothing runs wrongly. `WriterEntry` has carried a `connected` flag since B1 and `connected_peers` does not read
  it.
- **ER37 · Refusals at the door** *(R8-07, R14-08)* — `validate()` accepts `swim_gossip_updates` of 0 and 1; the
  loader accepts `while_live` qualifiers and unknown keys the stem ignores.
- **ER38 · Small fixes** *(R6-07, R7-04, R9-04, R9-05, R9-07, R9-11, R10-10, R11-05, R11-12, R11-13, R12-05,
  R12-07, R13-06, R14-05, R14-06)* — each a few lines with its own test; R12-05 is the doc correction and the pin of D5.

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

## 5 · Decisions — taken 2026-11-27 by delegation, one left open

The maintainer delegated these on 2026-11-27: *decide as recommended, provided the recommendation is consistent
with the architectural objectives and with a Promise approach.* Each was therefore put to two tests before it was
taken. **The architecture:** a library and not a platform; no coordinator; detection, not prevention, at Layer I;
an ack names its rung and nothing above it; a security-bearing record is checked where it is read. **The promise:**
an agent promises only its own behaviour; the library does not promise on behalf of an application or a peer it
does not control; nothing is promised that is not kept; and the party relying on a promise assesses it — counts
what was broken — rather than the library enforcing it on another's behalf. The last column is the test's result.

Two recommendations of rev 0.1 were not decisions ("decide the meaning", "discuss") and are decided here (D5, D6).
**D1 is left open:** it needs the reviewer's agreement, which neither the maintainer nor this plan can promise.

| # | Question | Decision | Against the two tests |
|---|---|---|---|
| D1 | Is the review vendored under `external/`? | **Open.** Recommended: the public tickets and READMEs, unchanged, with the reviewer's agreement; the reproductions and the private tickets left out. | It is the reviewer's text; their agreement is theirs to give. |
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
  is already classed *bounded, not detected* (`docs/wiki/dev/owner-signed-records.md:236`).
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
  R9-08).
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
  carries the removals made since the common ancestor (recommended). S–M. **State: delivered, released in v2.41.0 (bucket W, #858); closure in #858, not copied here.**
- **ER40 · A wiki section id is reused** *(R27 wiki, High; understated)* — `new_section_id` (`agent.rs:480-483`) reads
  `next_proposal_id`, which only `propose` advances and which restarts at 0 per process: two mints before a propose,
  two concurrent "new section" requests (`http.rs:111`, `mcp.rs:66`), or a restart with the same identity mint an id in
  use, and the curator merges the new section over the published one's heading and attributes. Siblings: the proposal
  key `{node_hash}-{counter}` restarts at `-0` (a queued proposal is overwritten), and the drain's delete (`:750`) can
  tombstone a new proposal on a reused key. **Decision:** mint from the node's HLC `tick()` plus a mint counter, the
  same value in the proposal key (recommended); optionally a `create: true` field so the curator re-mints rather than
  merges. S–M. **State: delivered, released in v2.41.0 (bucket W, #858); closure in #858, not copied here.**

### Medium — three PRs by build surface
**W · `mycelium-wiki`** (ER39 and ER40 travel here too: one crate, one build, the urgent rows first in the PR)
- **ER41 · The fs store's `sec` directory** *(R23)* — the walk (`fs.rs:264-268`) skips every directory named `sec`,
  so a page under one is missing from list and query; and, by reading, `remove_page("a")` (`:403`) deletes every page
  under `a/sec/`, and rewriting page `x` deletes `x/sec`'s manifest (`:365-369`) — data loss. **Decision:** refuse `sec`
  as a page-path component on write and keep deletion off nested pages (recommended), not a layout change. S. **State: delivered, released in v2.41.0 (bucket W, #858); closure in #858, not copied here.**
- **ER42 · Append-merge drops a proposal that is a substring of the body** *(R27, wider than filed)* —
  `reconcile.rs:85` `body.contains(piece)`; also on the LLM reconciler's fallback; breaks "lossless append-merge".
  Dedupe by whole paragraph. With it, the low R27 indentation strip (`reconcile.rs:84`). S. **State: delivered, released in v2.41.0 (bucket W, #858); closure in #858, not copied here.**

**K · Root runtime and core** (`src/agent/http/`, `mycelium-core`)
- **ER43 · A full store's refusal is answered as success** *(R23 sdk; extends ER12)* — `kv.rs:87-100`, `:212-214`
  never read the receipt's `application`; `kv_set_with_receipt` still WAL-appends and gossips the refused value
  (`ops.rs:459-482`), so a receipt can say `on_disk` for a value the node does not hold. Siblings `grants.rs:1108`,
  `call_issuer.rs:346`. The store limit is opt-in, hence Medium — but it is a wrong ack, first in its PR.
  **Decision:** a write the node's own store refused is neither WAL-appended nor gossiped, and is answered by name
  (`507 store_full`), with `application` in the receipt; changes a `floor_*` pin in the open (recommended). S–M.
  **State: delivered, released in v2.41.0 (bucket K, 2026-11-30).** *"neither WAL-appended nor gossiped"* — `kv_set_with_receipt`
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
  `in/x` on A's WAL), `a_grant_answered_store_full_does_not_stand_after_a_crash` (seen failing first: a `507` grant
  replayed), `a_registration_the_store_refuses_holds_nothing` (seen failing first: `holds()` true). Review round 2 (N1): replay
  applies no cap (`store::apply_and_notify_uncapped`, the one replay path in `lifecycle.rs`), so a write acknowledged
  after a tombstone freed its slot survives a crash whatever the WAL's order:
  `replay_restores_an_acknowledged_write_whatever_the_wal_order_of_the_slot_it_took` (seen failing first: K, acknowledged
  `on_disk`, absent after the restart). *"answered by name (`507 store_full`)"* —
  `ReceiptError::StoreFull`; `POST /gateway/kv`, `/gateway/kv/quorum` at `min_acks` 0 and 1, `govern/topology-override`
  and the prompt `PUT`: `a_full_store_is_answered_507_store_full_by_every_kv_write_door` (seen failing first: `200`;
  the review's nit — no `operation_id` on a 507 from a door that makes none — seen failing first too). A mint the store
  refuses: `store_full` (-32027; raw route 507), and a refused re-assertion is not counted, and an agent's grant
  request the store refuses fails at once naming `store_full`:
  `a_mint_or_a_reassertion_the_store_refuses_is_answered_store_full_and_not_counted`,
  `a_grant_request_the_store_refuses_fails_at_once_naming_store_full` (seen failing first: -32025 and counted; a 3 s
  wait). *"with `application` in the receipt"* — the 507 carries `application: refused`, a 200 `application: applied`
  on `POST /gateway/kv`, both quorum answers, `govern/topology-override` and the prompt `PUT` (same test; `LocalApplication::tag`, pinned by `the_application_tags_are_the_wire_vocabulary`). *"changes a `floor_*` pin in
  the open"* — `contracts-receipts.md` §8's new row. *Siblings* `grants.rs` and `call_issuer.rs`:
  `a_grant_or_call_record_the_store_refuses_is_not_answered_as_written` (seen failing first: `Ok` at the cap); the grant
  routes answer `507 store_full`. The WASM host's publish: `a_line_the_full_store_refuses_is_answered_store_full`.
  *Not built:* the fire-and-forget writers that answer nothing — mailbox, overlay, capability, opacity, consensus and
  emergent-group records, and the quorum evidence write (`connection.rs`, `sys/quorum/…`) — still append and gossip a
  value the store refused; the SDKs raise their generic HTTP error
  on `507` (no named error class, no `application` on `KvReceipt`).
- **ER44 · Scatter with bad addresses** *(R25, Low; wider)* — `mesh.rs:795` `filter_map` drops them; with only bad
  addresses nothing is dispatched yet the door records `Unknown` and the caller gets an unfixable 504. Reject the
  whole list with 400 before the door decision (recommended). S.
  **State: delivered, released in v2.41.0 (bucket K, 2026-11-30).** *"Reject the whole list with 400 before the door decision"* —
  `gw_scatter` answers `400 invalid_targets` naming each bad entry (`index`, `value`) before `door::decide_raw`; an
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
  **State: delivered, released in v2.41.0 (bucket K, 2026-11-30).** *"Copy tokio's next-deadline rules"* — `sim_seam::next_deadline`
  (`Burst` the grid, `Delay` now + period, `Skip` the next grid point, on time within 5 ms) and the replay's deadline
  anchored at the ticker's creation: `a_replayed_ticker_keeps_tokios_next_deadline_rules` (recorded and replayed tick
  times equal for all three behaviours — seen failing first for all three, e.g. `Delay` recorded `[21, 87, 118, 148,
  178]`, replayed `[22, 88, 94, 112, 142]`). *"re-records any corpus it moves"* — none moved: a recording's requests
  are unchanged (nominal waits), and the replays `faults_replay`, `faults_recovery_replay`, `decision_trace_replay` and
  `schedule_replay` pass unchanged.

**T · CLI and binaries** (`src/main.rs`, `src/bin/`, `doctor.rs`)
- **ER46 · `doctor` names the wrong source** *(R25)* — `doctor.rs:269` compares values, not presence; breaks
  `diagnostics.md:55`. Recover presence from the file's keys and the applied env vars. S–M.
- **ER47 · A trailing option without its value passes** *(R24 wire-check, R26 explain)* — `main.rs:240-245`
  (`--schemas`, `--library`, `--revision`: a trailing `--library` silently checks without the library), `:702-706`
  (`--target`), and `mycelium-artifact verify --descriptions` (`:264`). One shared parser rule. With it, low: `tls`
  subcommands' `--help` exit 2 (R26), the DOT export's name collisions and escaping (R24, ER34), the catalogue's
  partial export links (R27). S.
- **ER48 · A skill manifest without `max_concurrent` panics at startup** *(R28, High → Medium)* —
  `runner.rs:30-33` `Semaphore::new(usize::MAX)` panics after the skill is advertised (resolvable ~180 s); the guide's
  own example (`05-skills.md:291`) omits it. Refuse 0 and > `MAX_PERMITS` at load; **decision:** omitted means no
  limit, documented, the semaphore built before advertising (recommended). S.

**Bucket T, closed on evidence (PR #862, released in v2.41.0; the independent review is the PR's).**
- **ER46.** *"Recover presence from the file's keys and the applied env vars"* — `doctor::file_keys` (the file's keys,
  flattened as the JSON form is) and `Presence::from_env` over `GossipConfig::ENV_OVERRIDES` (every variable
  `apply_env_overrides` reads; `env_overrides_table_names_every_variable_read` holds the two equal), combined in
  `effective_fields_present`, which `run` uses. *A file key at its default value is `file`*:
  `a_field_the_file_sets_to_its_default_value_is_the_files` (failed first: `left: Default right: File`). *An override
  equal to the default or the file's value is `env`*: `doctor_names_the_layer_that_set_a_field_even_at_the_same_value`
  against the binary (failed first: `left: "default" right: "env"`) and
  `the_source_is_the_layer_that_set_the_field_not_a_value_comparison`. *`diagnostics.md:55`*: now true, and says so.
- **ER47.** *"One shared parser rule"* — `option_value` in `src/main.rs` (every subcommand and the node's own options;
  `secret_value` for `--token`, which may begin with `--`), `option_value` in `mycelium-artifact`, the stem's `val`,
  `skillrunner`'s `skill_arg`: no value, or a `--` option where it should be, exits 2 naming the option (the node's
  options: `main`'s error, exit 1). *`--schemas`, `--library`, `--revision`, `--target`, `verify --descriptions`*:
  `an_option_without_its_value_is_refused_naming_it` (26 command lines; failed first: `wire-check … --library` exit 1),
  `the_nodes_options_need_their_values_too`, `mycelium_artifact_refuses_an_option_without_its_value`,
  `mycelium_stem_refuses_an_option_without_its_value`, `skill_without_its_value_is_refused_by_name`. The low items:
  *`tls` subcommands' `--help` exit 2* — `help_on_tls_and_dev_subcommands_is_exit_0` (failed first; `dev` too). *The
  DOT export's collisions and escaping* — `the_dot_export_keeps_every_node_apart_and_every_string_quoted` (failed first).
  *The catalogue's partial export links* — `a_partial_catalogue_links_only_to_the_rules_it_holds` (failed first).
  Found building it, fixed: `mycelium-artifact verify` of a path with no manifest created it and read `ok`, exit 0 —
  `verify_of_a_path_with_no_manifest_is_refused_and_creates_nothing` (failed first); #862's review widened it to a store
  URL and to `list` (`object_store_source_verify_and_list_refuse_a_store_with_no_manifest`,
  `list_of_a_path_with_no_manifest_is_refused`, each failed first), made `skillrunner --skill`'s refusal exit 2, and
  read `-` and one letter as an option too (`a_negative_number_is_a_value_not_a_missing_one` holds the boundary).
- **ER48.** *"Refuse 0 and > `MAX_PERMITS` at load"* — `SkillFile::validate`;
  `validate_refuses_a_max_concurrent_of_zero_or_past_the_limit` (failed first). *"Omitted means no limit, documented"* —
  `runner::Limit::Unlimited`, no semaphore; `an_omitted_max_concurrent_is_no_limit_and_does_not_panic` (failed first:
  `a semaphore may not have more than MAX_PERMITS permits`); the guide's minimal example now says so. *"The semaphore
  built before advertising"* — `Limit::new` in `skillrunner`'s `run`, before `advertise_capability`; by reading, no test
  (the binary's start needs a model endpoint).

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

### Not defects
The HLC sharing a peer's stamp at the top of its 16-bit counter is the documented boundary (`hlc.rs:44-47`). A quorum
write with a memory-only peer waits ~1 s for the full replica report — an optimisation to consider.

### Coverage the reviewer states it did not reach
Line and branch coverage unmeasured (R28's "80/80" counts an area once); no Kubernetes, Prometheus or Grafana server;
OIDC, audit export and KMS against local stand-ins; one of seven fault classes (restart), orderly restarts only; wiki
gossip transport, curator election, LLM reconciliation and remote Git publication not exercised; CLI on macOS only.
