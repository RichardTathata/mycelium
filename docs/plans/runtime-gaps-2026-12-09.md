# Runtime gaps — a lost majority recovered, a footprint measured, one application under failure

**Status:** **agreed 2026-12-09** (rev 0.1), by delegation: the maintainer delegated the plan decisions and agreed these
three rows on 2026-12-09. Three rows: **RG1**, disaster recovery for an electorate that lost its majority, is a *design*
row — *not yet buildable* until its design note is reviewed and adopted; **RG2**, a footprint and load measurement, is
*buildable* for its hosted half (footprint, startup, idle, a bench job) and *not yet buildable* for its machine half
(sustained load), which needs a machine; **RG3**,
one complete application under failure, is *buildable*. The scope was read on `main` at `867130c0` (v2.42.0 plus #945);
nothing was built or run for this plan. The ids RG1–RG3 were unused in `docs/` when it was written. **Rev 0.2 (2026-12-15)** adds **RG4**, LLM usage an operator can account for (FinOps), *buildable*, at the maintainer's request. Rows close on
evidence (verification policy rule 2).

## 0 · Where this plan comes from

A comparative reading, on 2026-12-09, of Akka's published capabilities page
([akka.io/platform/capabilities](https://akka.io/platform/capabilities)) against `main` — the same kind of reading the
identity-and-lifecycle plan came from ([`identity-and-lifecycle.md`](identity-and-lifecycle.md), its reading of Orca and
Eve). The page was used as a list of questions an operator of an agent runtime asks; nothing here says anything about
that product beyond the questions.

**Most of what the reading raised is already recorded** on [`what-is-proven.md`](../operations/what-is-proven.md), each
with what would show it: [performance under load](../operations/what-is-proven.md#performance-under-load),
[the nightly scale runner](../operations/what-is-proven.md#v1-nightly-scale-runner) and
[disaster recovery of an electorate that lost its majority](../operations/what-is-proven.md#disaster-recovery-electorate-lost-majority)
among them. Three items are new work, and are the rows below. Two of them turn a *not yet shown* line of that page into
a row; the third (RG3) has no line there, because nothing composes the existing mechanisms into one application and
breaks it.

### 0.1 · Considered and left out

- **Platform programmes — deliberately not rows.** A managed runtime or hosting service, an operator console beyond the
  observing dashboard the adopter surface already has ([`adopter-surface.md`](adopter-surface.md) Y3), evaluation and
  model-lifecycle tooling, and a workflow engine. Mycelium is **a library, not a platform**
  ([`docs/positioning.md`](../positioning.md), gated by `scripts/check-positioning.sh`): no daemon, no control plane, a
  cluster emergent from reachability. Each of these would need a party that runs it for the fleet, which is the
  coordinator the project exists not to have.
- **Durable workflows and an entity's ownership lifecycle — an open strategic question for the maintainer, not a row.**
  Whether the library should own a long-running workflow's state and an entity's single-writer life (where it lives,
  how it moves when its node dies, how it is put to sleep and woken), or leave both to the application over what exists
  — electorates, the fence at the resource, the tuple space, the side-effect contract. RG3 is the first evidence for
  that question: it builds such an application from the existing parts and records where they did not suffice.

## 1 · What binds every row

- **No claim before its evidence.** A `what-is-proven.md` row moves only when its row here meets its exit, and no page
  (`docs/positioning.md`, `README.md`, a deck) states a result before then.
- **The library stays a library.** No row adds a daemon, a control plane or a service a fleet must run. RG1's repair is
  an operator's signed record that nodes verify, as a member removal is today, not a service that performs it.
- **The verification policy applies whole:** entry points enumerated before a fix (rule 1), tests found by discovery
  (rule 3), an independent adversarial review per PR (rule 4), and the feature page changing with the feature (rule 5)
  — RG1 changes [consensus electorates](../features/consensus-electorates.md); RG3 adds an example, whose row in
  `examples/README.md` `scripts/check-example-matrix.py` checks against what CI runs.
- **Code is canon.** Each row cites the code it starts from; where a document disagrees with the code, the code is
  read and the document fixed in the same PR.

## 2 · The rows

<a id="rg1"></a>

### RG1 · Disaster recovery for an electorate that lost its majority

**State (2026-12-09):** *not yet buildable* — a design row. Its first step is a design note; the build is written as
promises, and the row marked *buildable*, only when the note has had an independent review and the maintainer has
taken its decisions.

**What exists today.** An electorate group's members are fixed at genesis and change only by a migration — declare the
successor, retire the group into it, complete the carry ([`consensus-electorate.md`](../design/consensus-electorate.md)
§8.3; `a_value_chosen_in_a_retired_group_is_carried_by_its_successor`, `src/lib_tests.rs`). The retirement is a strict-majority
decision of the retiring group on `electorate/{g}/retire` (§8.3). Supersession (§8.4; `check_genesis`,
`src/agent/electorate.rs`; `an_undecided_genesis_is_superseded_by_one_naming_the_live_roster`) applies only to a genesis
that never completed, and needs a genesis naming a strict majority of it; an adopted group cannot be superseded at all.
So an adopted group that has lost its majority can neither decide nor retire, and no supersession applies: it stays
stopped, and if it held the fleet's exclusive default, the cluster-scoped
exclusive verbs stop with it. The proof page says *not built*; `post-360-hardening.md` (P2, *Not built* and *Stated
limits*) and `external-critique-2026-11-12.md` (CR9's *Does not*) say the same. There is no row.

Each member's promises and acceptances are durable on its own disk under `sys/consensus-accepted/{node}/{slot}`
(`accepted_key` in `src/consensus.rs`), fsynced before the answer leaves and read back once at start by
`prewarm_accepted` (`src/consensus.rs`; `acceptor_memory_survives_a_restart`). The records are **unsigned**: any member
can overwrite another's copy in the gossip KV ([owner-signed records](../wiki/dev/owner-signed-records.md), *Consensus,
electorates and exclusivity*: *does not hold*). A member can be cut off by an operator: a `SignedMemberRemoval`, signed by
a configured membership authority (`GossipAgent::with_membership_authorities`, `src/agent/membership_ops.rs`;
`src/membership.rs`), published under `sys/membership/removed/{node}` and enforced by `NodeId` at the connection — the
**removal ledger**. Removal is monotonic: a removed identity returns only as a new one.

**Why ordinary consensus cannot authorise its own repair** (who promises what, about whom). A decision is a promise made
by a quorum of acceptors, each about its own answers. The survivors of a lost majority can promise only what each of
them answered; none of them can promise what the lost members accepted, so no set of survivors can show everything the
group decided. A repair the survivors voted for themselves would be a minority deciding — exactly what quorum intersection
forbids. The repair must therefore be an **imposition**, made in the open by a party outside the electorate and accepted
only on its signature:

- **The operator** vouches that the survivors' records are the best evidence left, that the lost members are gone, and
  that what the lost members alone held may be lost. It signs that statement under an authority the fleet is configured
  to trust; it does not claim the group's agreement.
- **Each survivor** promises to adopt only a forced genesis signed by that configured authority, and to carry into it
  exactly what its own durable records hold — never to act on an unsigned or a gossiped claim of one.
- **The former members are fenced**: placed on the removal ledger, and outside the new epoch, so a member that comes
  back — from a partition rather than a death, or restored from a backup — can neither vote nor commit, and is
  readmitted only as a new identity.
- **The record says what can be lost.** A value decided by a quorum made only of lost members is held by no survivor.
  The forced genesis states, per slot, what the survivors carry and which slots are *unknown — possibly decided by lost
  members*; nothing reads such a slot as never decided.

**The decisions the design note takes** (listed here, not taken):

1. **The signing authority.** The membership authority that signs removals today, I0's `[authority]`
   ([`identity-and-lifecycle.md`](identity-and-lifecycle.md) I0), or one of its own; and whether one operator's
   signature suffices or a threshold is required.
2. **The evidence, and how it is read.** The survivors' own `sys/consensus-accepted/` records, read from each survivor's
   persistence directory (an offline read with the node stopped, or a door on the running node), never from the gossip
   KV where any member can write them; and whether the gossiped decision records (`consensus/life/…`, unsigned) count
   as evidence or only as hints the record lists.
3. **The shape.** A new epoch of the same group, or a successor group whose predecessor's retirement the operator's
   record stands in for — reusing the migration's carry (`carry_hears`, `src/consensus.rs`; §8.3) and CR30's group on
   each acceptance (§8.5).
4. **The order of fencing.** Removal of the lost members before the forced genesis is accepted anywhere, so no window
   exists in which a returning member could vote in the old group while the survivors adopt the new one.
5. **When it is refused.** Whether a survivor refuses a forced genesis while it can see a majority of the old group live
   — so the path cannot be used as a shortcut around a working quorum — and how *live* is judged without trusting
   discovery ([`consensus-electorate.md`](../design/consensus-electorate.md) §2.1).
6. **The exclusive default.** How the default moves when the lost group held it (today it moves only by retirement,
   `Retirement::passes_default`).
7. **A member restarted over an empty or older store — whether detection becomes a start-time refusal.** Today: no
   `[persistence]` is refused; an empty store is warned (`acceptor_memory_empty_for_electorate` counts a member of a
   committed genesis whose memory holds nothing for that slot); an older store that still holds its genesis record is
   caught only when a peer's copy of the member's own record arrives above its memory before it answers a higher
   ballot, which withholds the slot until the next start. Otherwise it is not detected, and nothing refuses the start
   (`src/agent/acceptor_guard.rs`; rule [`cons.acceptor_memory`](../reference/rule-catalogue.md#consacceptor_memory);
   [diagnostics](../operations/diagnostics.md), *The acceptor's memory guard*;
   `a_member_restarted_over_an_empty_store_is_warned_once_its_genesis_is_learned`,
   `a_forgotten_promise_withholds_the_slot_so_a_second_value_is_not_decided`). It is warned rather than refused because
   the committed record it reads is unverified and a new member legitimately holds nothing; restoring with the latest
   directory or retiring onto the removal ledger is the operator's duty ([`threat-model.md`](../threat-model.md) §7, *a
   member that goes down*). A refusal needs the same thing the forced genesis needs — an operator-controlled epoch that
   says which store a member must hold — so the two are decided together. The note decides it; this row does not.
8. **The model.** Whether the forced genesis is added to the acceptor's model (`mycelium-model`, critique plan CR10)
   before it is built, as the migration was.
9. **Wire and mixed fleets.** Where the record lives (a row in `src/lib.rs`'s namespace table, which
   `scripts/check-kv-namespaces.sh` checks), and what a node older than the build does with it.

**Exit of the design step:** a design note under `docs/design/` that states the promises above with their parties,
answers decisions 1–9, and says what can be lost; an independent review of it; the maintainer's decisions recorded;
this row rewritten *buildable*, with its promises and their tests.

**Exit of the build** (the tests the build must carry, each in CI): on a three-member group that lost two, the survivor
adopts the operator's signed forced genesis and carries the values its records hold; a forced genesis not signed by the
configured authority is refused, counted and read as absent (a forged-record test); a former member coming back is
refused at the connection and its votes are not counted; a slot whose value only lost members held is reported as
unknown in the record; the decision on decision 7, built and tested either way. The runbook in `docs/operations/`, guide
04, the consensus-electorates feature page and the threat model's §7 row updated; the proof page's row moved.

**Does not:** build live reconfiguration or joint consensus
([`consensus-electorate.md`](../design/consensus-electorate.md) §4.2, *not built, not scheduled*); let a minority decide
without the operator's signed record; recover a value no survivor holds; add a Layer I guard (detection, not prevention);
change consensus outside electorate groups.

**Depends on:** nothing built; decision 1 may depend on I0.

**Size:** the design note S–M; the build M–L, mostly tests.

<a id="rg2"></a>

### RG2 · A footprint and load measurement

**State (2026-12-09):** the hosted half and the bench job *buildable*; the machine half (sustained load) *not yet buildable* —
it needs a machine, as V1 does.

**What exists today.** Micro-benchmarks only: `benches/throughput.rs` (KV, scan, signal fan-out, capability resolution)
and `benches/gateway_overhead.rs` on criterion 0.5 (`Cargo.toml`), measured once on a development machine with no
network I/O (2026-07-10; [`tuning.md`](../operations/tuning.md) § Performance baselines). CI compiles the benches
(`cargo clippy --benches --features gateway,test-util`, `.github/workflows/ci.yml`) and never runs them. Resident memory
is read in two places, both in-process tests: the call soak's `rss_kib` (`src/agent/call_soak_tests.rs`,
`the_memory_a_held_call_window_takes_is_measured_on_each_node`, both nodes in one process) and the wasm host's
`rss_kib` (`mycelium-wasm-host/src/http_source.rs`, the ignored test
`a_large_blob_stages_to_disk_within_a_memory_bound`). The one per-node figure in the tree, "each Mycelium node is ~20 MB
RSS" in `tests/integration/docker-compose.scale.yml`, was never measured; this row's numbers replace it. The 100-node suites
(`scale-nightly.yml`, `scripts/scale-nightly-local.sh`) have not run green since 2026-09-24
([V1](../operations/what-is-proven.md#v1-nightly-scale-runner)), and the adopter surface's Y9, a scale run on a runner the
workflow provisions, is paused until a cloud credential is held.

**The claim it is for.** *A light per-node footprint* — a sentence the project would like to be able to say, and may say
only with these numbers beside it.

**What it measures**, on the published node — the `mycelium` binary built with the release's features
(`NODE_FEATURES`, `.github/workflows/release.yml`: `cli,tls,compliance,a2a,llm,metrics`) — with `[tls]`,
`[persistence]` and evidence recording on, from a node configuration checked into the repository:

- **resident memory per node**, each node its own process, at idle and in steady state;
- **startup to ready**: process start to the first `200` from `GET /ready` (`ready_handler`,
  `src/agent/http/node.rs`), on an empty store and on a store of a stated size, so WAL replay is in the figure;
- **idle CPU per node** over a stated window;
- **the same under a stated sustained load** — KV writes, signals and governed calls with their evidence recorded, at
  stated rates — with throughput and latency percentiles.

**Two halves.** The **hosted half** runs on a hosted CI runner: resident memory, startup to ready and idle CPU at 1, 3
and 10 nodes, and the bench job below. The **machine half** runs the sustained load, at 1, 3, 10, 20 and 100 nodes, on
a machine — hosted-runner load figures are too noisy to state.

**A bench job with a stored baseline.** A CI job that runs the hosted half and the criterion benches against a
baseline kept in the repository, failing on a regression beyond a stated tolerance; the hosted runner's noise is
measured and stated, and a figure is always the platform's it ran on.

**Results** in [`tuning.md`](../operations/tuning.md) — dated, with the platform, the configuration and the commit — and
the proof page's [performance under load](../operations/what-is-proven.md#performance-under-load) row moved for what
was shown.

**No footprint claim** enters `docs/positioning.md`, `README.md`, a deck or a feature page until this row's numbers
exist, and any such claim then quotes its number and its platform.

**Exit:** the hosted half's figures (resident memory, startup to ready, idle CPU at 1, 3 and 10 nodes) in `tuning.md`
from the CI job, and the bench job green against its stored baseline on `main`; the machine half's sustained-load
figures at 1, 3, 10, 20 and 100 nodes in `tuning.md` from a run on the machine, dated; the unmeasured ~20 MB figure in
`tests/integration/docker-compose.scale.yml` replaced by the measured one.

**Does not:** compare Mycelium with another runtime — a Mycelium node is one OS process holding one node, while other
runtimes count many units per process, so a per-node figure set beside a per-unit one compares different things; that
is out of scope. Tune anything: a finding is its own row. Replace Y9 or V1: the machine half runs on their
machine, when one exists.

**Depends on:** for the hosted half and the bench job, nothing; for the machine half, a machine — V1's
self-hosted runner, or the runner Y9 would provision.

**Size:** M.

<a id="rg3"></a>

### RG3 · One complete application under failure

**State (2026-12-09):** *buildable*. An example: **no new mechanism** in the row itself. A gap the example finds
becomes its own row, in this plan or the plan that owns the mechanism.

**What exists today.** Each mechanism has its own demonstration, and none composes them: grants
([`grants.md`](../features/grants.md), adopter-surface X3), the side-effect contract and its reconciler
(`Reconciler`, `src/effects/external.rs`; [`side-effects.md`](../features/side-effects.md), X5), selective recovery
([`selective-recovery.md`](../features/selective-recovery.md), X9; `tests/faults_recovery_replay.rs`), the fence at the
resource (`check_composition`, `src/effects/mod.rs`; `examples/composed_commit.rs`), the receipt ladder
(`examples/receipt_ladder.rs`), the destination commit (`mycelium-effects/examples/destination_commit.rs`), the stop
under a revoked mandate (`examples/authority_drain.rs`), the log overlay and its group consumer
([`log-overlay.md`](../features/log-overlay.md); `KvHandle::append`, `subscribe_log_group`,
`mycelium-core/src/kv_handle.rs`), and the fault classes `mycelium test --faults` runs over a declaration (`Class`,
`src/faults.rs`: `revoke`, `restart`, `partition`, `replay`, `policy-diff`, `recovery`, `grant`). The pilot kit's
declaration already has the domain: a food bank's pantry whose `pantry.reserve` needs a steward's grant
(`docs/operations/pilot-kit/units/pantry.toml`). The co-op example suite ([`example-suite.md`](example-suite.md)) is a
shipped record and stays one; this row lives here and links it.

**The application**, in the pilot kit's domain — a community kitchen's order to the food bank:

1. **receive an order** at a gateway, under the kitchen's mandate;
2. **reserve stock** — `pantry.reserve`, a grant-required tool;
3. **wait for a human approval** — the steward's grant, default-deny: silence refuses;
4. **call an external fulfilment destination** — a delivery service outside the fleet, under the side-effect
   contract with its class declared before the call;
5. **update a query projection** — a log-overlay stream of the order's states, read by a group consumer into a view;
6. **retain the authority and execution evidence** — the evidence journal, the audit chain and the causal records
   whose closure reads the order end to end.

It runs across **independent node processes**: the Docker cluster suites' harness (`tests/integration/`,
`.github/workflows/cluster-suites.yml`), with `mycelium test --faults`' in-process classes for what they already cover.

**The fault matrix:**

| Fault | Starts from | What it adds |
|---|---|---|
| A lost acknowledgement | the `recovery` class (X9) | the order's whole path, not one mock destination |
| The current owner or provider killed | the `restart` class | a process killed without a graceful exit, mid-order |
| A partition | the `partition` class (one-sided) | a two-sided split, which only the Docker suites can make (`test-faults.md`, *not built, stated*) |
| The mandate revoked mid-flight | the `revoke` class; `examples/authority_drain.rs` | revocation between the grant and the fulfilment call |
| A full disk | the WAL writer stops after a failed append ([`deployment.md`](../operations/deployment.md); `gossip_wal_append_failures_total`) | a node's disk filled under load, then freed |
| A rolling upgrade | [`deployment.md` § Rolling upgrades](../operations/deployment.md#rolling-upgrades) | the order flowing while nodes move from the previous MINOR to the current one |

**Exit**, each criterion checked on every fault above and recorded:

- every acknowledged operation meets the rung its receipt names, and none above it
  ([`contracts-receipts.md`](../design/contracts-receipts.md) §2);
- a revoked or superseded worker commits no protected effect — **the fence is at the resource** (critique plan decision
  D15: no library-provided fenced write; the example's destination checks the authority itself, as `composed_commit`
  shows);
- an idempotent destination sees no duplicate;
- an ambiguous outcome stays visible as unknown and is reconciled by the side-effect contract — probed before any retry,
  at most one retry, escalated past its budget;
- the projection recovers to the order's true state;
- every queue the order passes through stays within its bound, read from the node's own counters;
- recovery times measured and recorded with the run's platform.

The example is wired into CI by the example matrix (`examples/README.md`, `scripts/check-example-matrix.py`), and its
results are a row on the proof page.

**Does not:** add a mechanism; run a real external provider (the side-effect contract's stated limit stands); measure
performance (RG2).

**Depends on:** nothing new. The rolling-upgrade fault depends on the pairs the upgrade notes support
(`docs/guide/deprecations.md`, `CHANGELOG.md`) — the previous MINOR to the current one. The harness needs a
previous-MINOR node image beside the current one, and a size-limited data volume for the full-disk fault — test
infrastructure, not library mechanism.

**Size:** M–L.

<a id="rg4"></a>

### RG4 · LLM usage an operator can account for (FinOps)

**State (2026-12-15):** *buildable* — added at the maintainer's request on 2026-12-15, not from the comparative reading
in §0; the decisions below were proposed to the maintainer and agreed the same day.

**What exists today.** The node that serves `llm.invoke` relays the provider's own figure and nothing more:
`OpenAiBackend::complete` reads `usage.total_tokens` into `LlmResult::tokens_used`, `0` when the provider sent no
`usage` (`src/agent/llm.rs:199`), and the door's reply carries it (`LlmInvokeResponse`, `src/agent/llm.rs:500-506`).
`mycelium-reason` passes the provider node's figure on: its routed reply's `tokens_used` (`route.rs:881`), its
OpenAI-shaped reply's `usage.total_tokens` with no invented prompt/completion split (`http.rs:29-31`), and a trace
recorder's `llm_call` (`trace.rs:151`). **Nothing totals it:** no metric counts tokens or calls at the LLM door, a call
whose provider sent no usage is indistinguishable from one that used none, nothing says whether a backend is billed, and
`mycelium-guardrails` limits turns, not tokens. **A defect found while writing this row:** `skillrunner`'s tool-call loop
(`src/bin/skillrunner/llm.rs:206-245`, up to five requests per turn) overwrites `tokens_used` with each response's
figure, so a turn that called tools reports only its last request.

**The promise.** The serving node promises to *report what the provider reported*, labelled as such, and to say when the
provider reported nothing. It does not promise the provider's arithmetic, and it never estimates. The bill belongs to
the provider's invoice and the prices to whoever holds the price list; these numbers are what that invoice is reconciled
against. The library stays a library: no prices, no billing service.

**What it builds** — enumerated first (rule 1: every place a token figure is produced or relayed, found by
`grep -rn "tokens_used\|total_tokens" src mycelium-*/src` — today `llm.rs`'s backends and door, `skillrunner`, and
`mycelium-reason`'s `route.rs` and `http.rs`):

1. **The figure says whether it was reported.** `LlmResult` carries the provider's usage as reported — total, and the
   prompt and completion counts when the provider gave them — and whether any usage was reported at all, so an absent
   figure is never a `0`. `LlmResult` becomes `#[non_exhaustive]` with a constructor in the same change: a struct
   literal in a custom backend is a **source break**, named by the compiler, with its own `deprecations.md` section.
   The door's JSON reply gains the split and the reported flag additively; `tokens_used` keeps its meaning.
2. **`skillrunner` sums its rounds**: a turn's figure is the sum of every request's reported usage — the defect above,
   with a test seen failing first.
3. **Counters on the serving node**, the only node that sees the provider's reply, so the fleet's totals add up without
   double counting: calls (by outcome), tokens (total, prompt, completion — the last two only where reported) and calls
   whose provider reported no usage, each labelled by skill, by the model the operator configured (never the provider's
   echoed `model`, an unbounded value), and by billing class. Names and labels follow
   [`metrics-and-tracing.md`](../features/metrics-and-tracing.md); behind the `metrics` feature.
4. **The operator states the billing class.** `[[serve]]` (`ServeDecl`, `src/capability_config.rs:302`) gains an
   optional `billing = "metered" | "local"`, and a backend registered through the API takes the same by a builder
   method; unset, it reads `unlabelled`. It is never inferred from the endpoint: a local model behind a proxy and a
   hosted API look alike from a URL, and the operator who configured it knows.
5. **Attribution per caller in the record, not in metric labels.** A governed call's `Execution` evidence record
   (`AeEvidence`, `src/agent/action_evaluator.rs`; `#[non_exhaustive]`) gains the usage as reported and the billing
   class, so the itemised list — which principal, which skill, which model, how many tokens — comes from the journal and
   its exporter. A principal as a metric label would make series without bound. The field is additive; the PR states
   whether `AE_EVIDENCE_SCHEMA` (`mycelium.ae/evidence/1`) moves. An ungoverned call is counted but not itemised.
6. **`mycelium-reason`** relays the split where the provider gave it (its OpenAI-shaped `usage` gains
   `prompt_tokens`/`completion_tokens` only then) and the reported flag; it adds no counter of its own, since the serving
   node already counts the call.

**Pages.** [`llm-prompt-skills.md`](../features/llm-prompt-skills.md),
[`metrics-and-tracing.md`](../features/metrics-and-tracing.md) and [`evidence-journal.md`](../features/evidence-journal.md),
with their `registry.toml` entries, and the unit-file reference for `billing`.

**Exit:** a test per numbered item, each seen failing first where it changes behaviour: a provider reply with usage,
with the split, and with none, read through the door, the counters and the record; a multi-round `skillrunner` turn
summed; an unset `billing` reading `unlabelled`; the feature pages updated and the deprecations section for item 1's
source break written.

**Does not:** price anything or hold a price table; enforce a token budget (a `mycelium-guardrails` budget would be its
own row, once these figures exist to enforce against); estimate tokens with a tokenizer when the provider sends none;
count on the calling node.

**Depends on:** nothing. Ships in a MINOR, for item 1's source break.

**Size:** S–M — one core PR (items 1–5), one `mycelium-reason` PR (item 6).

## 3 · Order

RG3 first, with RG2's hosted half beside it: both are buildable, and RG3's gaps may become rows that RG1's design
should know about. RG1's design note in parallel; its build rides in a MINOR (a new record kind). RG2's machine half
waits on a machine. RG4 is independent of the other three and may go first: it is small and buildable.
