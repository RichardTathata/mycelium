# The acceptor's model (Stateright)

↑ [dev/testing/](testing.md) · beside [replay](replay.md) (one recorded run, replayed) and the loom models
([testing § Loom](testing.md#loom-permutation-model-checking-of-the-atomic-patterns): thread interleavings of an
atomic idiom) · the row it delivers: critique plan CR10 (`docs/plans/external-critique-2026-11-12.md`) · the
ledger row: `docs/operations/what-is-proven.md#acceptor-design-model-checked`

**What it is.** `mycelium-model` is a workspace crate that checks the **design** of the single-decree acceptor
at a **stated bound**: it enumerates every interleaving of a small, finite configuration and checks invariants
in every state. It does not prove the implementation, and it is not a linearizability checker over recorded
histories. Canon for what is shared with the engine, what is written again and what is not modelled is the crate
documentation, `mycelium-model/src/lib.rs` — this page does not repeat those tables.

## The three areas, and where each lives

| Area | Invariant (the constant in the code) | Model | Granularity |
|---|---|---|---|
| Slot reuse after a release or a lapsed lease | at most one value decided per slot and life (`slot::ONE_VALUE_PER_LIFE`) | `mycelium-model/src/slot.rs`, `SlotModel::{acceptor, reuse_after_lapse, reuse_after_release, reuse}` | every message its own step, except `reuse` (a ballot is one step) |
| The lease's wall-clock end under a skew bound δ | no holder granted while another is inside its own deadline less δ (`slot::GRANT_OUTSIDE_SKEW`, `slot::ONE_HOLDER`) | `SlotModel::{lease, lease_edge}` | a ballot is one step; each clock, each record learned and each release its own |
| The electorate migration | the two groups decide one value (`migration::ONE_VALUE_ACROSS`); a visible completion proves the retirement decided and the carry done (`COMPLETION_PROVES`); and the row's sentence, nothing decided by a successor before the predecessor's retirement is visible, as guard assertions (`RETIREMENT_FIRST`, `COMPLETION_FIRST` — see below) | `mycelium-model/src/migration.rs`, `MigrationModel::{rolling, stalled_carry, contended, overlap, overlap_shared_carrier}`, each with a `Recording` (who records where an acceptance was made) | the predecessor's ballots message by message; the successor's one step each; genesis, retirement and completion each a certificate of votes |

**When phase 1 stops** is not in the shared functions. The engine may hear more than the first quorum, until a quorum's clocks agree with the proposer's. `SlotModel::with_hearing_more` lets
it stop at any point from the first quorum on, which holds for every rule of stopping.

The bound of each configuration is its constructor; the number of states it explores is pinned in
`mycelium-model/tests/model.rs`, beside the reachability properties the run must carry; both are restated in
the ledger row.

## The finding — found by the model 2026-11-14 and confirmed on the engine the same day

With **overlapping electorates** the successor's carry can decide a value the predecessor did not. Predecessor
{0, 1, 2}, successor {1, 2, 3}:

1. node 1 accepts `v1` in the predecessor at ballot 1; no quorum follows it;
2. nodes 0 and 2 decide `v0` at ballot 2;
3. nodes 1 and 2 retire the group; their manifests name `v0` as the highest acceptance, so the carry proposes
   `v0` at ballot 3;
4. the rest of the carry's quorum is node 1. Its promise reports the acceptance it holds — `v1`@1, made in the
   predecessor: an acceptor's memory of a slot is one record, whichever group asks;
5. phase 1 carries the highest report of its promise quorum (`choose_after_prepare`) and knows nothing of the
   manifests. The successor decides `v1`.

The engine reading: `propose_carry`'s `above` only lifts the carry's ballot (`src/consensus.rs:1835`–`1837`);
`src/agent/migration.rs` states the intent as "an acceptance the successor already holds above it wins", and
nothing checks "above it". **Limits:** in the engine an acceptor holding a live decision record of another value
refuses, and so does the committer, so it needs `v0`'s record not yet at the carry's quorum; and the engine
counts it afterwards (`Carried::Conflict`, `commit_conflicts`). The model has no decision record in the
migration and re-implements the carry; two engine tests of the interleaving, written the same day (#787), are
what confirm it.

Why the first bound missed it: `contended` had ballots to 2 and the carry runs above every ballot the manifests
name, so a ballot-2 decision could never be carried. At ballots to 3 that configuration is 110,929,684 states
(about eight minutes on twelve cores) — not a CI run. CI holds the trace in `MigrationModel::overlap` (ballots
fixed, node 0 a bystander to the migration's own steps). Ledger:
`docs/operations/what-is-proven.md#carry-across-overlapping-electorates-keeps-value`.

**The fix, #787 (critique plan CR30), and the model of it (2026-11-15).** Every acceptance carries the group it
was made in, and a carry whose carrier has `consensus_record_acceptance_group` on asks each promiser where its
acceptance was made and hears by `carry_hears`: when every report names a group of the successor's lineage, only
the successor's; otherwise every report, as before. The model calls all of it — `prepare_slot_tagged` reports
where the acceptance was made and leaves it on the acceptor, `claim_envelope_in` records it, `carry_hears` sits
in the phase-1 wrapper where `prepare_phase` puts it — and `MigrationModel::recording` says which nodes record.
A node that does not keeps `Unknown`: in the engine that is a node before 2.41.0, or one restarted from a record
written without the group (memory keeps the group from 2.41.0 whatever the switch says), and its carry does not
ask.

| Recording | Configuration | Result | Test |
|---|---|---|---|
| everyone | `overlap` | holds, 584,220 states | `with_every_node_recording_a_carry_between_overlapping_electorates_keeps_the_predecessors_value` |
| everyone | `contended`, ballots to 2 | holds, 7,938,958 | `with_every_node_recording_a_contended_migration_keeps_one_value` |
| everyone | `contended`, ballots to 3 | holds, 110,929,684, 486 s on twelve cores | run once by hand, 2026-11-15; not in CI |
| all but the stale member (1); carrier a shared member holding the chosen value | `overlap_shared_carrier` | holds: one report is `Unknown`, the carry hears all of them, and the carrier's own copy of the chosen value is the highest — the reviewer's R6c | `with_the_stale_acceptance_unrecorded_a_carrier_holding_the_chosen_value_falls_back_and_keeps_it` |
| nobody (the default in 2.41.0) | `overlap` | **breaks**, the finding | `with_the_switch_off_a_carry_adopts_a_stale_acceptance_of_an_overlapping_member_and_the_groups_decide_two_values` (expects it) |
| all but the stale member (1); carrier node 3 | `overlap` | **breaks**: the fallback is the old rule, and the quorum {3, 1} hears `v1`@1 alone — the bound `carry_hears` states | `with_the_stale_acceptance_unrecorded_a_carry_falls_back_to_the_old_rule_and_the_finding_stands` (expects it) |

Run once by hand and not pinned: `rolling` and `stalled_carry` with everyone recording hold (4,277,735 and
13,549,301 — the same counts as with nobody recording: where an acceptance was made is a function of what was
accepted, at these bounds, so recording adds no state); `overlap` with every node but the carrier recording breaks
(the carrier's carry does not ask). Both planted wrapper faults were seen failing first: with `carry_hears` left out
of the wrapper, and with `claim_envelope_in` given `Unknown`, the bridge tests and the every-node `overlap` run fail.

What two of those runs can and cannot show (#792's review): the `contended` run with every node recording cannot
fail for anything the fix does — at ballots to 2 the stale case is unreachable — so it is a regression pin; the
shared-carrier run also holds with nobody recording, so its job is against a *partial* rule: the reviewer's plant
that set aside only the recorded ancestor acceptances is caught by it alone.

**Run in review, not in CI:** the reviewer added a `Forget(n)` step — at any step, any node's recorded group
turned `Unknown`, a restart from a record written without it. `overlap` with every node recording and `Forget`:
70,985,223 states, complete; two-value violations are reachable and every one is the documented fallback; no other
invariant breaks. Not run on the larger configurations. With the carry step recorded, the reviewer's runs with
everyone recording also held: `rolling` 35,170,675, `stalled_carry` 128,085,121, `contended` to 2 42,208,266,
`overlap_shared_carrier` 12,730,277 (larger than the pins: the carry step is part of the state there).

The model's half was promised in #784 and is done: the expected-failure test that stood for the finding is now
the switch-off case, and the switch-on cases are explored in full.

**A fix the model passed and that is wrong.** A model-side switch — the carry's phase 1 counting the manifests'
highest acceptance as one more report — held in `overlap` and in the full configuration at ballots to 3. It is
unsound: it compares ballots across two groups, so a carry run again whose manifests show a predecessor
acceptance at a higher ballot than the successor's own decision would overwrite that decision — a case this
model cannot reach (it has no restarted carry after the successor has decided). The switch is not in the tree.
A pass at a bound says the bound holds, not that the change is right.

## Votes addressed to the proposer (#874 PR 2, 2026-12-07)

The engine sends a phase-2 vote `Individual` to the proposer whose proposal it answers for a cluster proposal and for
an electorate a route can carry, and at the proposal's scope for a plain group (`phase2_vote_scope`; a switch turned
this off until 3.0.0). The slot model has its twin, `SlotModel::votes_to_proposer`
(`with_votes_to_proposer()`): a vote names its proposer (`Msg::Vote { to: Some(p) }`) and is delivered to it alone;
without the flag `to` is `None` and the vote is delivered to every proposer — the over-approximation CI pins. It also
covers **every mix of the two addresses**: a run with the flag is one of its runs, and
safety (`ONE_VALUE_PER_LIFE` and the rest) carries over without a run, since the network may lose any message.

What could change is reachability, so the three message-grain configurations were run by hand with the flag
(`with_votes_to_proposer_…` in `tests/model.rs`, `#[ignore]`d, listed in `scripts/test-coverage-exceptions.txt`):

| Configuration | Without the flag (CI) | With it | Reachability |
|---|---|---|---|
| `acceptor` | 7,842,599 | **7,842,599** | `DECIDED`, `REDECIDED` reached |
| `reuse_after_lapse` | 3,311,813 | **3,311,813** | `DECIDED`, `REUSED_AFTER_LAPSE`, `SECOND_HOLDER` reached |
| `reuse_after_release` | 4,148,304 | **4,148,304** | `DECIDED`, `REUSED_AFTER_RELEASE`, `SECOND_HOLDER` reached |

**The counts do not move, and that is a finding, not a no-op.** A delivered vote changes a proposer only when it is
in phase 2 at the vote's ballot for the vote's value. Two proposers never reach phase 2 at one ballot: an acceptor
promises one proposer per ballot (`prepare_slot`, called through the bridge) and two promise quorums intersect. So
at these bounds a vote delivered to the other proposer was always refused by the guard, and addressing it removes
only steps that changed nothing. §1.3's "same-envelope concurrent proposer" (design note) needs two proposers in
phase 2 at one ballot; the model cannot reach it. In the engine the same promise rule refuses it wherever the two
promise quorums intersect — an electorate, or a group whose roster both proposers see alike; two proposers counting
quorums over different views of a plain group's roster are outside what the model checks. The whole-ballot configurations (`reuse`, `lease`, `lease_edge`)
deliver a ballot's votes to its own proposer already and do not read the flag. CI keeps the over-approximation; the
ledger row says why.

## A proposer that stands back (#882, 2026-12-27)

After a refused ballot a proposer waits before it draws the next, while its own acceptor is promised to a rival, at most
500 ms (`ConsensusEngine::stand_back`). It moves only when a ballot is drawn, and the model draws ballots at any moment, so
every schedule with the wait is one of `SlotModel::acceptor`'s, and safety needed no run. What did need one is that nobody
waits for ever. `SlotModel::with_standing_back` gives `Phase::Between` a wait that ends with the rival's decision or a
`StopWaiting` step: 9,938,235 states, one value, and `MAY_PROPOSE_AGAIN` everywhere. Its planted twin has no `StopWaiting`:
a rival is promised a ballot, nothing of it arrives, and the other proposer has a ballot it can never draw, in seven steps.
The model waits after every failed ballot, the engine after a refused one; the engine also waits for a rival whose prepare
it heard at the same ballot, which the model does not say. Both waits end the same way. 500 ms is a step here, not a length.

## What a spent proposal is told (#877, #882, 2026-12-26)

Once its ballots are spent a proposer reads the slot, and may wait for a rival's decision, before it answers its caller
(`ConsensusEngine::settle`). It promises, accepts, proposes and commits nothing there, so no step of the model changes and
no pin moved. What a caller is **told** is held by the engine's own tests (`src/consensus_settle_tests.rs`): "committed"
only for this proposal's own envelope, accepted by its own acceptor, while it is the slot's live top record and not the
decision that stood before it.

What a caller **holds** by it is in the model. The review of #1199 found a lock's guard that outlived its lease, in the gap
between the two: one `lock` call makes several tries with one value, and a later try can commit an earlier one's envelope.
`SlotModel::two_tries` has two tries to a call, a ballot that a quorum accepts and nobody hears (`Action::Stall`), and the
read after a try (`Action::Settle`): 520,647 states in a second, one holder at a time and `GUARD_INSIDE_LEASE`. Its planted
twin counts the deadline from the last try and grants a second holder. **Not modelled:** the renewal of a live decision
(a try is not begun beside one), and the wait before the read.

## How the model stays tied to the code

- **It calls the engine.** `mycelium`'s cargo feature `model-internals` (off by default; only this crate
  enables it — the `fuzz-internals` precedent) exposes `src/model_internals.rs`, a module of wrappers over
  `prepare_slot`, `claim_envelope`, `phase1_choice` with `set_aside_finished`, `consensus_life::read_slot`, the
  envelope and `electorate_vote_filter`; `ElectorateDecl::quorum` and `contains` are already public.
  `mycelium-model/src/shared.rs` is the bridge: it converts the model's small hashable state to the engine's
  types, calls, and converts back — and caches, since each function is pure. `tests/bridge.rs` holds the bridge
  to the engine's rules.
- **A pinned state count is a tripwire on those functions — a weaker one than an invariant.** A change to a
  shared function that changes the set of reachable states fails a passing run on its pin. Re-run, read whether
  an invariant still holds, and move the pin **with** the ledger row, in the same PR. A pin moved with its row
  is also how a wrong change could be waved through, so the table below says which rules have nothing better.
- **Read this page before changing `prepare_slot`, the accept rule (`claim`, `may_accept`), the phase-1 rule
  (`phase1_choice`, `choose_after_prepare`, `set_aside_finished`, `Carry::report`) or `read_slot`**: the model
  calls them. Since the review of #784 the bridge reads back everything the engine returns — the acceptor after
  a promise or an acceptance, and what a promise reports — so a fault in any of those reaches the model.
  `model_internals::phase1` composes three engine functions in the order `prepare_phase` does; only text ties
  the two (`tests/bridge.rs`, `the_phase_one_wrapper_composes_what_the_engines_prepare_phase_composes`).
- **What the model writes again does not notice.** Where a vote is addressed (the listener's scope choice,
  `phase2_vote_scope`) is written again as `Msg::Vote { to }`. The order of a proposer's steps (`propose_inner`,
  `prepare_phase`), the acceptor's answers around the shared calls, the gate (`claim_gated`) and the migration's
  readiness checks (`successor_ready`, `migration_complete`, `carry_admissible`) are engine methods over a
  `TaskCtx`; the model has its own copy. A change there must be made in the model by hand — the reviewer's
  question for any PR touching those functions is "does `mycelium-model` still describe this?" Sharing them is
  critique plan row CR19 (the `consensus.rs` split).

## What holds each rule — from the review's mutation runs (#784)

The reviewer planted faults in the engine's shared functions and in the model's own rules and ran the suite.
What caught each, at these bounds:

| Rule | Caught by |
|---|---|
| a promise reports what was accepted; a promise keeps the acceptance (`prepare_slot`) | since the bridge fix: `tests/bridge.rs` and `ONE_VALUE_PER_LIFE` (`reuse`, `lease`). Before it: **nothing** |
| phase 1 adopts the highest report | the bridge; `ONE_VALUE_PER_LIFE` in `reuse` only |
| the lapse is `>`, not `>=` (`read_slot`) | the bridge; `ONE_VALUE_PER_LIFE` in three runs |
| the vote filter; the quorum; `set_aside_finished` dropping everything | the bridge; invariants in several runs |
| `set_aside_finished` dropping nothing; `read_slot` ignoring a marker | the bridge; reachability only (no reuse happens) |
| **one value per ballot in the accept rule** | **the bridge test only** — no model run or pin moves |
| **the floor in `claim` and in `prepare_slot`** | the bridge; in the model runs **a pin only** |
| where an acceptance was made — kept by `claim_envelope_in`, reported by `prepare_slot_tagged` — and the carry's rule (`carry_hears`) | the bridge (`where_an_acceptance_was_made_…`, `a_carry_hears_…`); `ONE_VALUE_ACROSS` in `overlap` with every node recording (both seen failing with the fault planted in the wrapper) |
| **an acceptor refuses a proposal while it holds a live decision of another value** (the model's copy) | **a pin only** |
| **a retirement promise closes the group** (the model's copy) | **pins only** |
| **the carry runs above the manifests' ballots** (the model's copy) | `ONE_VALUE_ACROSS` in `contended`; **a pin only** in `rolling` |
| **the top record has not ended before a guard is issued** (the model's copy) | **nothing** — in the model a lapsed top also fails the deadline check, and a holder cannot have released a guard it was not yet issued, so the check never decides |
| a manifest only after closing; manifests from a majority; a carry only with the retirement visible; a completion only after the carry | `ONE_VALUE_ACROSS` or `RETIREMENT_FIRST` |

A promise given twice at one ballot, an acceptance below the promise, and a promise that drops the acceptance
made runs **grow without end** rather than fail (one reached 37 GB): the CI job has a `timeout-minutes` for that.

## What the model does not check — beyond the crate's *not modelled* list

- **Contention inside a reused life, at message grain.** In `reuse_after_lapse` and `reuse_after_release` no
  two proposers are in flight once a first decision exists; only `reuse` (a ballot as one step) contends a
  second and third life. A three-proposer message-grain run did not finish (18.1 million states when stopped).
- **The lease at message grain.** `lease` and `lease_edge` run a ballot as one step; capped message-grain runs
  in review were not exhaustive.
- **Margin δ against δ − 1.** On whole ticks the least margin that holds is δ − 1. `lease` (margin δ) shows δ is
  enough and cannot tell it from δ − 1; `lease_edge` (margin δ − 1) and its planted twin (δ − 2) show the edge.
  None of it speaks to whether a real holder's comparison is strict, or to clocks that run at different rates.
- **The node outside the electorate, in a passing run.** It is inert there — the run without it explores the
  same states. It exists for the plant.
- **`RETIREMENT_FIRST` and `COMPLETION_FIRST` as searches.** They read the flags the model's own guard read in
  the step that set them: no interleaving can break them, only a guard switched off. They are guard
  assertions. `ONE_VALUE_ACROSS` and `COMPLETION_PROVES` are what the checker searches for.
- **Where an acceptance was made, beyond two groups and a restart.** The model has the predecessor and the
  successor only, so a group outside the lineage, an acceptance made outside every group in the migration, and a
  grandparent's lineage are not reached; `Unknown` stands for a pre-2.41.0 node or a restart from a record without
  the group — the conservative direction: the engine keeps the group in memory from 2.41.0 whatever the switch
  says — and no restart is modelled (the review of #792 ran one, above); the record's group is never rewritten (the guard's `group_rewritten`).
- **In the migration:** a completion vote requires the carry done, as one global fact — no acceptor in the
  engine checks that; it is the completer's discipline (`src/agent/migration.rs`). There is one carrier per run —
  node 3, outside the predecessor, or in `overlap_shared_carrier` node 2, a member of both groups; a second,
  racing or restarted completer never occurs; the carry-conflict path
  (`Superseded` → `Conflict`, the completion still proposed, `src/agent/migration.rs:355`–`376`) is not
  modelled; the predecessor closes on a retirement promise or a manifest only (the engine also closes on a
  visible retirement); the retirement is decided by a majority of promises (the engine needs votes); and there
  is no decision record, so no live-record refusal.

## The model can fail — and that is tested

The `planted_*` tests each switch one fault on and require the checker to return a counterexample, then check
the trace's last state: the row's three — votes counted from outside the electorate
(`with_outside_votes_counted`), a lease ended with no margin (`with_no_margin`), a successor deciding early
(`with_successor_deciding_early`) — and two from the review: a margin one tick short of the least, and a
completion that proves nothing (`with_completion_unproven`). A model whose
invariants cannot be broken proves nothing; these are the equivalent of loom's broken twins, but they run, and
pass by failing.

The second plant sets the model's margin to 0, which is what the engine's holder has today (critique finding
L13; the margin is row CR11's and is not built). Its trace is **the model's** — a ballot as one step, the
model's own guard, δ of two ticks — not a run of the engine, whose holder uses a monotonic deadline from the
acquisition's start (`src/agent/consensus_handle.rs:822`). The lease area therefore checks CR11's design, not
the code, and the ledger says so. When CR11 lands, the margin should be one of the shared functions and the plant should stay.

Each passing run must also **reach** what its bound can reach (Stateright's `sometimes` properties: a second
life, a second holder, a carried value), so a configuration that silently stopped deciding anything fails.

## Lore from building it

- **Time needs two ticks of skew.** Readers end a lease at `now > expiry` and a holder stops at
  `now < deadline`, both strict, so on a discrete clock a skew of one tick gives no double grant even with no
  margin. The lease configuration uses δ = 2 ticks for that reason; with δ = 1 the plant is not found. The same
  two strict comparisons are why the least margin on whole ticks is δ − 1.
- **A bound can hide the case it was named for.** `contended` at ballots to 2 could not carry a ballot-2
  decision; the review said so, and raising the bound is what found the 2026-11-14 finding. A reachability
  property for the thing a run is named after is cheap; write it.
- **A bridge that converts must read back everything.** The first bridge kept the model's own copy of what a
  promise reports and retains, and two textbook acceptor faults planted in `prepare_slot` passed every test.
- **"Visible" includes the proof.** The model's first migration run broke `RETIREMENT_FIRST` in the unplanted
  model: a successor member that held the completion but never the retirement record answered. That is the
  design — `predecessor_state` reads a verified completion as proof of the retirement — so the invariant reads
  *the retirement or its proof*. The second break was the model's own: a carry ballot that did not decide was
  counted as carried. `agent::migration` requires `Committed`; so does the model now.
- **The decided floor is left out on purpose.** The model's floor is the ended record's ballot alone, so its
  acceptors refuse *less* than the engine's: the invariants hold without the floor's help.
- **Stateright's `timeout` and `target_state_count` are not bounds to rely on**: the first is checked only
  between jobs, the second counts generated states, not distinct ones. The configurations are finite instead,
  and explored depth-first (the visited set is all that is kept; breadth-first held tens of gigabytes of
  frontier at the same sizes). Planted runs go breadth-first and stop at the first counterexample.
- **Sizes grow fast.** A fourth acceptor, a third ballot or a second call per proposer each multiplied a
  message-level configuration past what a CI job should run; that is why the node outside the electorate is
  stateless (it promises and votes for everything — the worst case for the filter, at no cost when the filter
  works), and why three lives and skewed clocks are checked with a ballot as one step.

## Running it

```bash
cargo test -p mycelium-model --release --locked # CI's `model` job; about a minute and a half on a 12-core laptop
cargo test -p mycelium-model --release -- planted --nocapture   # the three counterexamples, printed
cargo clippy -p mycelium-model --all-targets -- -D warnings     # in `make check`
cargo clippy --lib --no-default-features --features model-internals -- -D warnings   # the exported module
```

Release, not debug: the checker's inner loop is the whole cost. Stateright is pinned (`=0.31.0`) and is in the
root `Cargo.lock` only for this crate — it is not a dependency or a dev-dependency of `mycelium`,
`mycelium-core` or any published crate. Adding it left every existing lock entry as it was; a future
`cargo update` that touches `dashmap` will want to move `lock_api`, `once_cell` and `parking_lot_core` with it.
