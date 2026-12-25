# Phase-2 votes addressed to the proposer: design note

**Status:** **proposed 2026-12-06; the maintainer chose option C on 2026-12-06. PR 1's measurement (#916, merged `4f1ef2c1`) is §6. PR
2, the switch off by default (#938, merged `6b411c1d`), is §7 (2026-12-07); both released in v2.42.0. PR 3's design
(electorate routes) is §8 (2026-12-15), its open questions decided by the maintainer the same day (§8.8), and revised
2026-12-15 for §226 (lead's decision): **PR 3a built** (the mechanism, §227), narrowed by #1016 (verified electorates
only; a copy at the originator only); **PR 3b measured** (§8.10, 2026-12-16): every §8.6 cell ran, and every
measured cell passes except Undialable's send criterion, missed by 48 sends of about 21 700 (0.2 %, within one flood's
variance) while its copy count passes; 4 scope arms *not measured*, their losses explained. The row closes on that
evidence. **PR 4, the default flip for v2.44.0, is §9** (#1003, built on PR 3b; deprecations §229).** Issue #874.
From 2.44.0 the switch is on by default, and a vote goes to the proposer where that is measured cheaper: a `Cluster`
or `Groups` proposal, and a `Group` proposal of a verified electorate the voter holds, whose electorate routes come with
it (the maintainer's decision of 2026-12-16, §9.1); a plain group's vote stays at the group's scope. A node with
`consensus_votes_to_proposer = false` sends every vote at the proposal's scope and opens no route. Line numbers in §1–§6 are
from `origin/main` at `92bc6898`; §7 gives PR 2's own; §8's are at `d93b1d08`. Each fact is marked *code* (read in the
tree), *measured* (run here) or *inferred* (reasoned, not run).

**3.0.0 removed the switch and the second vote form (§5's options C and D, closed).** `phase2_vote_scope` always
applies §9's rule, a configuration that still names the switch is refused at start, and a voter sends the bound
`VoteForValue` alone. Every figure in §6 and §8 was measured with two frames a vote, so a vote costs half of what they
say, at either scope; the ratios between arms are what they show. The measurement's scope arm now runs through a
test-only hook (`TEST_VOTES_AT_PROPOSAL_SCOPE`). The sections below are the record as written
([upgrade note](../guide/deprecations.md#262-consensus_votes_to_proposer-is-removed-a-vote-always-goes-where-2440s-default-sent-it-and-there-is-one-vote-form-300-874)).

**The question.** An acceptor's phase-1 promise and every refusal already go `Individual` to the proposer. Its phase-2
vote goes at the scope of the proposal it answers: `Group(g)` for a group proposal, `Cluster` for a cluster proposal.
Should the vote go `Individual` to the proposer as well?

**The short answer.** Yes, behind a switch, after one measurement. The safety case is clean: the change narrows who
receives a vote and nothing else (§2.6), and no code reads another proposer's votes (§1.3). The cost case is not clean.
A vote with no direct route floods unconditionally. In a partial mesh a flooded `Individual` vote costs **more** link
sends than a `Group` vote does under group-aware forwarding (§2.3). The bandwidth win from #874's "less traffic"
reason holds in full meshes (up to about nine nodes on defaults), for cluster-scoped proposals, and in partial meshes
only where voters have a direct route to the proposer. The CPU win holds everywhere.

---

## 1. Current behaviour

### 1.1 Where votes are emitted, and their scope (*code*)

Found with `git grep -n "consensus_kind::VOTE\|VoteForValue\|VoteWithLocality" -- '*.rs'` and
`grep -n "SignalScope::" src/consensus.rs`.

| Message | Kind | Scope | Where |
|---|---|---|---|
| `VoteForValue` (the bound phase-2 vote, the only form a current proposer counts) | `consensus.vote` | **`sig.scope`**, the scope the `PROPOSE` arrived with | `src/consensus.rs:5751`–`5762`, listener `run_consensus_listener` (`:5574`) |
| `VoteWithLocality` (the legacy unbound vote, sent second, for a proposer older than 2.14.0) | `consensus.vote` | **`sig.scope`** | `src/consensus.rs:5767`–`5777` |
| `PrepareAck` / `PrepareAckTerm` / `PrepareAckTagged` (phase-1 promise) | `consensus.vote` | `Individual(proposer)` | `src/consensus.rs:5394`–`5424` |
| `CarryManifestPage` (a retired member's manifest page) | `consensus.vote` | `Individual(proposer)` | `src/consensus.rs:5516`–`5520` |
| `PromiseTerm` / `Promise` / `Nack` (refusals) | `consensus.nack` | `Individual(proposer)` | `emit_refusal`, `src/consensus.rs:5454`–`5465` |
| `StaleElectorate` | `consensus.nack` | `Individual(proposer)` | `refuse_stale`, `src/consensus.rs:5488`–`5492` |
| `Propose*` / `Prepare*` | `consensus.propose` | the proposal's scope | `src/consensus.rs:2183`, `:3646`, `:3837`; the manifest request `Individual` at `:2976` |
| `CommitTerm` / `Commit` | `consensus.commit` | the proposal's scope | `commit_decision`, `src/consensus.rs:4047`–`4055` |

So the vote is the only acceptor answer sent at the proposal's scope. Every acceptor sends **two** votes per
acceptance, the bound and the legacy form, so every cost below counts twice. The scope is a frame field, not part of
the signed payload (`docs/design/consensus-electorate.md`, D2). Changing it changes no signed bytes and no
certificate.

### 1.2 How the proposer tallies (*code*)

- **Registration.** The proposer registers `vote_rx` (512 deep) and `nack_rx` (64) before it emits, one pair for
  both phases (`src/consensus.rs:2050`–`2057`). The cross-group path does the same (`:3553`–`:3558`), and a carry's
  manifest pull registers `page_rx` (`:2967`).
- **Phase 1.** `prepare_phase` (`:3776`) reads promises from `vote_rx` and refusals from `nack_rx`. On an electorate
  it counts only members (`sent_by_member`, `:3898`).
- **Phase 2.** `collect_one_ballot` (`:4149`) counts a `VoteForValue` only when its digest is this proposal's value
  and its `(slot, ballot)` match (`:4185`–`:4191`). It applies the trust slice, then the member filter on an
  electorate. It dedups by `NodeId` (`voters` map, `:2196`–`:2207`) and calls `try_commit_if_ready` (`:3958`) on
  each new voter. On a certified slot (genesis, retirement, completion) it keeps the signed vote bytes as the
  certificate (`cert`, `:2187`–`:2193`, `:4196`–`:4198`).
- **Cross-group.** `cross_propose_inner` counts distinct voters per group (`:3666`–`:3697`).
- **The proposer never reads a vote's scope.** No `sig.scope` test sits on any vote path. The only `sig.scope`
  reads are the acceptor's admission of a proposal (`electorate_admits`, `:5615`–`:5682`) and the vote emit itself
  (`:5760`, `:5775`). A vote is counted however it arrives.

### 1.3 Who else consumes votes (*code*)

Enumerated with `git grep -n "register_with_capacity\|register(\|register_tap\|watch_drops"` over `src/` and
`mycelium-core/src/`, filtered for consensus kinds, plus `git grep -n "consensus.vote"` over the whole tree.

| Consumer | Reads votes? | What it does with one not addressed to it |
|---|---|---|
| The acceptor/learner task (`start_consensus_listener`, `src/agent/consensus_handle.rs:423`–`428`) | **No.** It registers only `consensus.propose` and `consensus.commit` | A learner learns from `COMMIT` and from the decision record `consensus/life/…`, never from votes |
| Another proposal in flight on the same node (any slot) | Yes, through its own `vote_rx` | Decodes and **verifies the signature** of every vote it receives (`decode_verify`, `:1787`), then discards it unless slot, ballot and digest match. Under `Group` scope every member with a proposal in flight does this for every vote in the group |
| A concurrent proposer **for the same slot at the same ballot with byte-identical envelope** | Yes | Can count votes cast in answer to the *other* proposer's `PROPOSE`. Reachable only when both adopted the same envelope in phase 1 and drew the same ballot. `may_accept` (`:5165`) gives an acceptor one `promised_to` per ballot, so this is a liveness side effect and not a safety one. The comment at `:4177`–`:4183` names "votes are broadcast to the group rather than sent to the proposer" as the reason the vote had to be bound to its value |
| The sender log and `sys/quorum/` evidence (`SignalHandlers::deliver`, `mycelium-core/src/signal.rs:1174`) | It records the sender for any admitted signal | Bounded soft state. `quorum_for_group` is explicitly not used for votes (`:2198`–`:2201`). `sys/quorum/` evidence is written only for a kind with a local worker or query pin |
| Drop counters (`consensus_signal_drops`, #873) | They count losses of `consensus.vote` at every door on every node | At a non-proposer a `handler_full` on `consensus.vote` is a *different* proposal's `vote_rx` (`ConsensusRefused` docs, `:5269`–`:5273`) |
| Metrics `gossip_signals_delivered_total{kind="consensus.vote"}` | Yes, per admitted delivery | Counts every member's admission today |
| The gateway (SSE observe, the mailbox, the six send routes) | **No.** `consensus.vote` is a substrate kind, refused `403 protected_kind` (`src/agent/mod.rs:352`–`360`; `src/agent/http/substrate_kind_tests.rs:703`) | — |
| A hosted WASM component | **No.** Refused (`mycelium-wasm-host/src/confine.rs:109`) | — |
| The Python and TypeScript SDKs | **No.** Refused (`mycelium-py/tests/test_protected_kind.py:192`, `mycelium-ts/tests/protected_kind.test.ts:92`) | — |
| An embedder's in-process Rust code subscribing to `consensus.vote` | Possible: the Rust API does not refuse a substrate kind | Not enumerable from this tree. The one consumer the change could break silently (§5, Q4) |
| The replay kernel | Indirectly | The group-aware forward draws `rng_shuffle(SELECT_STREAM, …)` for non-member extras on each `Group` frame (`src/agent/tasks.rs:439`). An `Individual` forward draws nothing (§2.8) |
| `mycelium-model`, slot area | Models it | `Msg::Vote` is delivered to **every proposer** (`mycelium-model/src/slot.rs:379`): the `Group` behaviour, over-approximated (§2.7) |
| `mycelium-model`, migration area | Models it | `Msg::Vote` is delivered to its role's one proposer (`mycelium-model/src/migration.rs:404`): already the `Individual` behaviour |
| Tests | — | `src/lib_tests.rs:14939`, `:14987`, `:15025` tap phase-1 acks (already `Individual`). `:18399` forges a `VoteForValue` sent `Individual`. `src/consensus_drop_tests.rs` emits `consensus.vote` at `Cluster`/`Individual` to exercise the counters, not the scope of a real vote. `src/agent/http/substrate_kind_tests.rs` classifies the kind. **None asserts that a non-proposer receives a phase-2 vote** (grep for `consensus_kind::VOTE` and `"consensus.vote"` in `src/` and `tests/`) |

**What nothing does:** no learner infers a decision from votes, no auditor records them, no takeover reads them, and
no decision record cites them except the certificates the proposer itself collects. Proposer failure is recovered by
the next proposer's phase 1. The acceptors' durable records (`sys/consensus-accepted/{node}/{slot}`) report what
was accepted, through promises that are already `Individual`.

---

## 2. What `Individual(proposer)` changes

### 2.1 Deliveries, verifications, cross-talk (*inferred* from §1.3)

With an electorate of `g` members, a ballot has `g − 1` remote voters, each sending two votes.

| | `Group` today | `Individual(proposer)` |
|---|---|---|
| Admissions per ballot (deliveries to a node's handler table) | `2(g − 1)·(g − 1)`, every member, so O(g²) | `2(g − 1)`, the proposer only, so O(g) |
| Signature verifications per ballot | `2(g − 1)·(g − 1)·P̄`, where `P̄` is proposals in flight per member | `2(g − 1)·P_p`, where `P_p` is proposals in flight on the proposer |
| `vote_rx` cross-talk | Every proposal in flight on every member receives every vote in the group | Only proposals on the same node share a `vote_rx` stream |

For a `Cluster` proposal, replace `g` with the cluster's size `N`. The cross-talk row matters under load: each
`vote_rx` is 512 deep. A busy member, for example one renewing many leases, fills it with other proposals' votes and
then drops its own as `handler_full`. Of #873's 60 vote sheds in 79 of 450 probed runs, most were at nodes the vote
was not for (*inferred*: the probe did not record which). Under `Individual` a `consensus.vote` loss is always a loss
at its proposer, so the counters read sharper.

### 2.2 The forwarding rule that decides the cost (*code*)

`src/agent/tasks.rs:349`–`452`, with `group_aware_forwarding = true` (the default,
`mycelium-core/src/config.rs:2541`) and `epidemic_extra_peers = 3` (`:2542`):
- **`Group(g)`:** each node that receives the frame sends it to the members among its forwarding targets, plus up to
  three random non-member targets, never back to the sender.
- **`Individual(t)`:** if `t` is a forwarding target or pinned (`connect_peer`), the frame goes to `t` alone.
  Otherwise it goes to **every** forwarding target. Each relay applies the same rule, and the seen-set means each
  node forwards a frame once. This is the unconditional flood fallback of `runtime-invariants.md`, and it counts
  `individual_flood_fallbacks`.
- **`Cluster`:** every forwarding target.
- **Forwarding targets:** `k = resolved_fanout(…)`, which is `max(2⌈log₂ known⌉, 8)` capped at `known`
  (`mycelium-core/src/config.rs:1233`). A cluster of up to nine nodes is therefore a full mesh on defaults. Above
  that, the targets are a random sample that is not aware of the electorate.

### 2.3 Link sends per vote (*inferred*; measured in §6, which corrects the voter count and brackets the partial mesh)

**Full mesh, the electorate is the cluster (`N = g ≤ 9`).**
- `Group`: the voter sends to `g − 1` members, and each re-forwards to the `g − 2` others. That is `(g − 1)²` sends.
- `Individual`: **1** send.

| g | `Group` sends per vote | `Individual` | per ballot, two forms (`Group` → `Individual`) |
|---|---|---|---|
| 3 | 4 | 1 | 16 → 4 |
| 5 | 16 | 1 | 128 → 8 |
| 7 | 36 | 1 | 432 → 12 |

**Partial mesh (`N` large; `k` random targets; electorate of `g`).** A voter has a direct route to an unpinned
proposer with probability of about `k/(N − 1)`. Without one, the `Individual` frame floods. Every node it reaches
with no direct route forwards to all `k` targets, so the flood costs about `(N − k)·k` sends. A `Group` frame reaches
about the whole cluster too, through the three extras, but each node forwards only to its member targets plus three.
That is about `k·g + 3N` sends.

| N | k | g | `Group` ≈ `k·g + 3N` | `Individual`, no route ≈ `(N − k)·k` | P(direct) ≈ `k/(N−1)` | expected `Individual` |
|---|---|---|---|---|---|---|
| 30 | 10 | 5 | 140 | 200 | 0.34 | ≈ 130 |
| 100 | 14 | 5 | 370 | 1 204 | 0.14 | ≈ 1 035 |
| 1 000 | 20 | 5 | 3 100 | 19 600 | 0.02 | ≈ 19 200 |

**Reading.** In a partial mesh with no pinned routes, `Individual` votes cost about as much as `Group` votes at
around 30 nodes, three times as much at 100, and six times as much at 1 000. The deliveries and verifications still
fall to O(g) (§2.1), because relays forward a frame they do not admit. For a `Cluster` proposal, the `Individual`
flood (`≈ (N − k)·k`) is never above the `Cluster` flood (`≈ N·k`), so the change is never worse there. The bandwidth
claim of #874 is therefore true for full meshes and for cluster-scoped proposals. In a partial mesh it holds only
where electorate members hold direct routes to each other. A Layer III use of an existing Layer II verb would give
that (option E, §4), with no forwarding change.

These figures ignore hop TTL, links that are down and the seen-set race between parallel copies. They are what the
first PR must measure, not a result.

### 2.4 What non-proposers lose (*code*, from §1.3)

- **Vote visibility.** Today no code uses it. A member can no longer see that peer X voted for proposal P. Nothing
  reads that, and the gateway, WASM and SDK doors already refuse the kind.
- **A learner role.** None exists. Learning is `COMMIT` plus the decision record. A future "learn from a quorum of
  accepts" optimisation, which saves the commit hop, would need votes broadcast to learners. That is a design choice
  this change would close off unless the vote also goes to them (§5, Q3).
- **Proposer-failure recovery and takeover.** None relies on votes. A new proposer's phase 1 hears every acceptance
  through `Individual` promises, which already carry what a quorum accepted (`choose_after_prepare`, `Carry::report`).
- **The same-envelope concurrent proposer** (§1.3, row 3). It can no longer count votes sent to the other proposer,
  and retries at a higher ballot instead. That is liveness only. The acceptor's `promised_to` (`may_accept`) already
  says the vote at that ballot belongs to one proposer.
- **An embedder's in-process subscriber.** It sees votes only at the proposer. Unknown population (§5, Q4).
- **Redundant copies at the proposer (a liveness trade; added in PR 2's review).** At `Group` scope the proposer
  receives each vote from up to `g − 1` forwarders, so a lost copy costs nothing. With a direct route, an
  `Individual` vote is one `try_send` to one writer: a full writer queue loses it, and the ballot retries after its
  phase timeout. A flooded vote still travels several paths. To weigh before PR 4 flips the default.

### 2.5 The forwarding invariant, admission and opacity (*code*)

- **Forwarding stays unconditional.** The change is a different `SignalScope` chosen by Layer III at emit time.
  `tasks.rs`, `connection.rs` and `Boundary::admits` do not change. Phase 1 already depends on `Individual` delivery
  to the proposer: a ballot cannot finish phase 1 without its promises. Sending votes the same way adds no new kind
  of dependency. It is the same path as the promises.
- **Admission.** `Boundary::admits(Individual(id))` is `id == self` (`mycelium-core/src/signal.rs:140`–`147`). A
  `Group` vote is admitted at the proposer only while its *local* boundary holds the group. An `Individual` vote does
  not depend on the boundary. The proposer's identity is the `proposer` field of the proposal, bound to its signer
  by `signer_authorized` (`:4514`) under `[tls]`.
- **Removed members.** Their frames are dropped at the connection, whatever the scope. No change.
- **Opacity and shedding.** `consensus.*` is never shed (`signal::never_shed`, #878). `abstain_when_opaque` acts at
  the acceptor before it votes. Neither reads the vote's scope. No change.
- **Exposure.** A boundary is not confidentiality: relays still carry the vote's bytes, so nothing becomes secret. A
  relay that rewrites the frame's scope (it is not signed) can at most re-broadcast a vote, which is today's
  behaviour, or redirect it to another proposer at the same ballot and digest, which a `Group` vote already reaches.
  No new attack.
- **Observability.** `individual_flood_fallbacks` will start counting votes in partial meshes. `tuning.md` reads
  that counter as topology pressure for RPC pairs, so an alert on it will fire more. The delivered-signal metric for
  `consensus.vote` falls on non-proposers. Both go in the deprecation entry.

### 2.6 Wire v12 and mixed-version fleets (*code*)

- **No wire change.** `SignalScope::Individual` is in v11 and v12 frames. No `ConsensusMsg` variant changes, so
  `WIRE_VERSION` and `PREV_WIRE_VERSION` stay as they are (`mycelium-core/src/framing.rs:90`–`94`).
- **A new acceptor and an old proposer.** The vote arrives `Individual`, is admitted at the old proposer and
  delivered to its `vote_rx`. The old proposer never checks the scope (§1.2), so it counts the vote. A proposer
  older than 2.14.0 counts the legacy `VoteWithLocality`, which follows the same scope.
- **An old acceptor and a new proposer.** The vote arrives `Group` or `Cluster`. The proposer is a member, so the
  vote is admitted and counted. Other members also receive it, as today.
- **A mixed fleet is the union of both behaviours.** Every vote reaches its proposer either way. Old acceptors'
  votes still reach other proposers in the group. That is the over-approximation the slot model already checks
  (§2.7).
- **Relays.** An old relay forwards an `Individual` frame by the same rule. The fallback dates from 2026-06-12 and
  the routing at the terminal from 2026-07-10, both well inside the v11 window.

### 2.7 The acceptor model (CR10): invariants and pinned counts (*code*; counts *measured*)

- **Safety carries over without a new run.** The slot model's network may delay, duplicate or **lose** any message
  (`mycelium-model/src/slot.rs:4`–`5`), and it delivers each `Vote` to every proposer (`:379`). A vote delivered only
  to its proposer is one of the behaviours already explored: the others' copies are lost. Every trace of the
  `Individual` engine is a trace of the model, so `ONE_VALUE_PER_LIFE`, `GRANT_OUTSIDE_SKEW` and `ONE_HOLDER` hold
  for it at the same bounds. The migration model already sends each vote to one proposer (`migration.rs:404`).
- **Reachability can change.** The `sometimes` properties (`DECIDED`, `REDECIDED`, `REUSED_AFTER_*`,
  `SECOND_HOLDER`) are reached on traces that may use a vote counted by the other proposer. A model with
  `Individual` delivery has fewer traces, so a property could become unreachable at the bound. That is the run to do
  (§4, PR 2).
- **The pins.** Keep the CI configurations on the over-approximation. It is the mixed fleet, which every rolling
  upgrade passes through. A `Vote { to }` variant, behind a model flag, should be run by hand, and pinned only if CI
  is to carry it. Message-grain configurations are where a `Vote` is a message: `acceptor` 7,842,599,
  `reuse_after_lapse` 3,311,813, `reuse_after_release` 4,148,304 (`mycelium-model/tests/model.rs:19`–`33`). The
  whole-ballot configurations (`reuse`, `lease`, `lease_edge`) have no vote messages and do not move. Expect the
  counts to fall (*inferred*: fewer deliveries, and a vote that names its proposer rarely duplicates, because an
  acceptor has one `promised_to` per ballot).
- **What the model writes again.** The vote's addressing is in the listener and the proposer's collect loop. Neither
  is a shared function, so no bridge test notices it. The acceptor-model page's reviewer question ("does
  `mycelium-model` still describe this?") applies, and the answer is "yes, as a superset" until the flag is added.

### 2.8 Replay determinism (*code*)

The group-aware forward draws from the `select` RNG stream for each `Group` frame that has non-member targets
(`tasks.rs:439`). An `Individual` frame draws nothing. The choices trace of a run with consensus therefore changes
shape. A bundle recorded before the change and replayed on a build after it diverges at the first vote forward. D14's
divergence detection reports that, so it is detected and not silent. A whole node does not replay yet anyway (the
scheduler-seam gap in `replay-nondeterminism-inventory.md`). No new nondeterminism site is added, so
`scripts/sim-seams-baseline.txt` is unchanged. The change removes draws.

---

## 3. Promise Theory

**The agents and their promises (who promises what, to whom, about whom).**

1. **The acceptor A promises its own behaviour.**
   - *To the proposer P whose ballot it promised* (`promised_to`, `may_accept`): "I accepted your value `v` at ballot
     `b`." The `VoteForValue` is the message that makes this promise observable to P, and P is the only agent that
     makes a *use* promise for it: it counts it.
   - *To any future proposer*, about itself: "I will not accept below `b`, and I will report what I accepted." That
     promise is kept through the durable record and the phase-1 `PrepareAck`, which already goes `Individual` to
     the proposer who asks.
2. **The proposer P promises the group (or the cluster) the decision:** the `COMMIT` and the decision record under
   `consensus/life/…`. For an electorate's genesis, retirement or completion it also attaches the evidence: the
   signed votes it collected, as a certificate any node checks (`certificate_holds`, `:3006`). P's promise is about
   P's own act ("I decided `v`, here is why"). It is not a promise about the acceptors.
3. **Other members M** promise to answer proposals. They make **no use promise for other proposers' votes**: no
   handler reads them (§1.3).

**Can third parties rely on a vote?** Not as things stand. In Promise Theory an agent can rely on a promise made *to
it*. Observing a promise made to someone else is an assessment, and it binds nobody. A `Group`-scoped vote is sent to
the group, but its body is a promise to P. The scope claims a wider audience than the promise has. The `Individual`
scope makes the address match the promisee: A addresses P, which its own `promised_to` already names. This is the
reason #874 gives.

**What breaks if third parties can no longer observe votes?** In today's code, nothing (§1.3, §2.4). What is given up
is an *option*:
- **Assessment by bystanders.** M could, in principle, check P's claimed decision against the votes it overheard.
  Nothing does, and an overheard vote is unsigned by P and unrecorded, so it would be weak evidence anyway. The sound
  form of this already exists: P publishes the signed votes as a certificate, a promise P makes about its own
  evidence, which any node can verify without having been on the path. If bystander assessment is wanted for ordinary
  slots, extending the certificate is the congruent move. Broadcasting votes is not.
- **Learners that listen to accepts.** A Paxos variant that saves a round by having acceptors send accepts to
  learners is a deliberate promise from A to the learners. It would be a new promise, scoped to them, not an accident
  of the group scope (§5, Q3).

**Holland's medium.** `docs/philosophy.md`'s "key inversion" says the emitter does not need to know who is
listening. For a vote the emitter does know: the proposal names the proposer, and exactly one receptor acts. An
`Individual` signal is still a signal in the medium. It floods when there is no route, and the boundary still decides
who acts. The philosophy's litmus is "if it is higher-order, it must not require changes to the signal propagation or
KV replication machinery." This change passes it: only the scope Layer III chooses changes.

---

## 4. Options

| | What | For | Against |
|---|---|---|---|
| **A** | Keep `Group` (or the proposal's scope) | No change, and no risk to the reachability properties or to embedders | O(g²) admissions and signature checks per ballot, cross-talk into every busy member's `vote_rx`, and `(g − 1)²` sends per vote in a full mesh. The scope over-states the promise (§3) |
| **B** | `Individual(proposer)` flipped at once; the proposer publishes the decision as it already does (`COMMIT`, record, certificates) | Simplest; congruent with the promise; O(g) admissions | A wire-visible behaviour change with no opt-out. In a partial mesh with no pinned routes it costs more bandwidth (§2.3), and that is not measured yet |
| **C** | B behind `GossipConfig::consensus_votes_to_proposer` (env `GOSSIP_CONSENSUS_VOTES_TO_PROPOSER`), off for one MINOR, then on by default, with a deprecation entry | The CR30 precedent (§107: switch first, default later); measured before it becomes the default; an operator can turn it off in a partial mesh | Two releases. One more switch, though `GossipConfig` is `#[non_exhaustive]` since §109, so adding a field breaks no one |
| **D** (adjacent, separate) | Stop sending the legacy `VoteWithLocality` | Halves every vote cost above, A or C | Only proposers older than 2.14.0 count it, and the policy window is the wire window. Its own deprecation entry, and its own decision (§5, Q5) |
| **E** (companion to C) | Electorate members hold direct routes to each other: each member `connect_peer`s the others of an electorate it belongs to (bounded by `g`) | Recovers the one-send vote in partial meshes; also speeds promises and refusals, which are already `Individual` | `g − 1` more connections per member, against the seed-de-pinning reason for random targets. Only worth building if PR 1's numbers call for it |

**Recommendation: C, then E only if the measurement calls for it. D is a separate, smaller question.**

| PR | Content | Order | Deprecation |
|---|---|---|---|
| **1. Measure** (test-only) | An in-process cluster test that counts frames written per ballot at the voter scope (the shard's `send_to_peer!` verdicts, or the writer's sent count) in two topologies: `N = g = 5` full mesh, and `N = 30`, `g = 5` with `gossip_fanout = 4`. Emit with today's scope and with `Individual(proposer)` through a test-only hook, not the switch. Read sends and `individual_flood_fallbacks`. It confirms or corrects §2.3 | first | none |
| **2. The switch, off** | The voter emits both vote forms `Individual(proposer)` when `consensus_votes_to_proposer` is on, in the listener (`:5758`–`:5777` at `92bc6898`; `run_consensus_listener`, the `vote_scope` choice, in PR 2's tree — §7). The proposer is unchanged. Tests, each failing first: a third member's tap sees no phase-2 vote with the switch on and sees it with the switch off; a mixed pair (one node on, one off) commits both ways; the cross-group path commits; a partial mesh commits through relays (beside `test_individual_consumers_over_random_partial_meshes`). The `:4177` comment (`collect_one_ballot`, the "only a vote bound to this value counts" comment) is restated. `mycelium-model` gains a `votes_to_proposer` flag on `SlotModel` (`Msg::Vote { to }`). The three message-grain configurations are run with it by hand, and their reachability is checked; CI keeps the over-approximation and the ledger row says why. The acceptor-model page, `consensus-electorates.md`, `signal-mesh.md`, `runtime-invariants.md` (§ Individual-scope routing) and the registry entry for the field are updated | after 1 | **§197** (written §196 here before §196 was taken by PEN 67762): the switch; with it on, non-proposers stop receiving phase-2 votes, `individual_flood_fallbacks` counts votes, and the delivered metric for `consensus.vote` falls on non-proposers; the default flips in the next MINOR |
| **3. Routes (E)** | Only if PR 1 shows partial-mesh cost above `Group`: electorate route pinning, its own design paragraph and decision. *2026-12-15: PR 1 showed it (§6.4); the design is §8, proposed: a voter routes to the proposers it hears, while the switch is on, in groups of at most `k`, used only while connected, at most `k` routes; after the pin-flood fix (§226), split 3a (mechanism) and 3b (measurement)* | after 1, beside or after 2; before 4 (maintainer, 2026-12-15) | its own number if it changes behaviour: **§227** proposed |
| **4. Default on** | v2.44.0 (moved from 2.43.0 at that release's cut: a consensus default changes in its own reviewed PR, not in a release cut): the default flips. §197 is amended to say so (or a new number, at the release's choice). The switch stays until 3.0.0's ledger. **Built 2026-12-16 (§9), on PR 3b: routes come with the default (§8.8, decision 1); `Individual` only for `Cluster`/`Groups` and verified electorates (the maintainer's decision of 2026-12-16, §9.1)** | one MINOR after 2 | §197 amended, and **§229** for the flip |

§193–§195 were reserved and §196 the next free number when this was written; §196 went to PEN 67762, so the switch
is **§197**.

---

## 5. Open questions for the maintainer

1. **C or B?** Is one MINOR with the switch off worth it, given that the safety argument is a containment (§2.7) and
   the mixed fleet is already the union? Or flip directly once PR 1's numbers are in?
2. **Partial meshes.** If PR 1 confirms that `Individual` votes cost more sends than `Group` above about 30 nodes,
   is the CPU and cross-talk win (§2.1) enough on its own, or must E (route pinning among electorate members) land
   before the default flips? And does E sit well with the seed-de-pinning reason for random forwarding targets?
3. **Learners.** Do you want to keep open a learner that decides from overheard accepts (saving the commit hop)? If
   so, the promise is to the learners, and it should be designed as one. If not, the note records that the option is
   given up.
4. **Embedders.** Do you know of any embedder (NovusLens, the private exporter, Novus-i2's adapter) that subscribes
   to `consensus.vote` in process? The tree cannot enumerate them, and they are the one consumer that would break
   silently.
5. **The legacy vote (D).** Is 2.14.0 (2026-09-24) old enough to stop sending `VoteWithLocality`? It doubles every
   vote cost today. That would be a separate deprecation number.
6. **The model.** Keep CI on the over-approximation (the mixed fleet) and run the `Individual` flag by hand, or pin
   both?

---

## 6. Measured (PR 1, 2026-12-06)

**What was run.** `src/consensus_vote_cost_tests.rs`. Three test-only hooks, none in a shipped build
(`#[cfg(all(test, feature = "consensus"))]` in `src/agent/tasks.rs`, `#[cfg(test)]` in `src/consensus.rs`):
- a per-node tally of the frames a gossip shard hands to peer writers (`ChanVerdict::Sent`), labelled by kind, form,
  scope and origin;
- a count of each phase-2 vote `decode_verify` decodes, which under `[tls]` is one Ed25519 verification;
- `TEST_VOTES_TO_PROPOSER`, which sends both vote forms `Individual(proposer)`. This is the measurement's other arm. It
  is not PR 2's switch. The listener reads it through `votes_to_proposer_for_test`. Outside a test build that is a
  `const fn` returning `false`, so the vote's scope is one line in every build, and the tests run the line that ships.
  *PR 2 removed this hook: the measurement's `Individual` arm now sets `consensus_votes_to_proposer` on each node (§7).*

A tap on `consensus.vote` at every node counts admissions. Listeners run on every node. Readiness is a structural poll:
every node knows `N − 1` peers, holds its full forwarding set and sees the whole roster. The end of a case is also
structural, read on a tally snapshot that holds at one instant (two equal reads in a row; the counters only grow), and
the figures are computed from that same snapshot. Every vote frame a non-proposer emitted was admitted at its proposer. Under `Group`, every frame was
admitted at every other member. Every frame that entered a shard has left it, shown by a `done|` marker counted as the
frame's handling ends. In a full mesh, every frame entered every shard that handles it. A partial mesh has no closed
form for the `Group` admissions or the shard entries. There, those two are not required, and the tally is also read
only once it stops moving.
Ballots are `group_propose` with `ConsensusConfig::default()` and the proposer rotating over the electorate. They run
either one at a time or `g` at once, each member proposing its own slot. No TLS, so a decode is counted, not timed.

**Sizes measured:** a full mesh `N = g` = 3, 5, 7; and partial meshes of **N = 30** (`k = 10`) and **N = 64**
(`k = 12`) on defaults (SWIM on, auto fan-out, nothing pinned), each with `g` = 3, 5, 7. 100 and 1 000 nodes were
**not** measured: §2.3's figures for them stay *inferred*. The 64-node run takes about ten minutes. It ran without a
failure here, and is the largest size run.

**Reproduce:**

```bash
cargo test --lib consensus_vote_cost_tests -- --include-ignored --nocapture --test-threads=1          # full mesh + N = 30
MYCELIUM_VOTE_COST_N=64 MYCELIUM_VOTE_COST_SKIP_FULL=1 \
  cargo test --lib consensus_vote_cost_tests::measure -- --include-ignored --nocapture                # N = 64
```

`vote_sends_in_a_full_mesh_are_the_models` runs in CI and pins the full-mesh counts below. The partial-mesh
measurement is `#[ignore]`d and listed in `scripts/test-coverage-exceptions.txt`.

### 6.1 Full mesh, `N = g` (*measured*, pinned in CI)

| g | `Group` sends per vote frame | `Individual` sends per remote frame | sends per ballot (`Group` → `Individual`) | admissions per ballot | other proposals' decodes per ballot, `g` in flight |
|---|---|---|---|---|---|
| 3 | 4 | 1 | 24 → 4 | 12 → 4 | 7.8 → 0 |
| 5 | 16 | 1 | 160 → 8 | 40 → 8 | 21.5 → 0 |
| 7 | 36 | 1 | 504 → 12 | 84 → 12 | 45.0 → 0 |

§2.3's `(g − 1)²` holds exactly **when every member relays every frame, and the CI test makes that so: its full mesh
runs with a hop budget (`default_ttl`) of `g`** (2026-12-15). A node relays only the first copy of a frame it receives
(the seen-set drops later copies before the forward), and only if that copy has budget left. The chain of first
arrivals visits distinct nodes, so it is at most `g − 1` links long, and a budget of `g` covers it. The default budget,
5, does not cover it at `g` ≥ 6 (here, 7). A member that the origin's direct copy reaches late, behind a busy writer queue, can
first hear the frame through a five-link chain. It then admits the frame and relays it to no one, and the miss is
counted in `relays_hops_spent`. Nothing is lost, since every other member had its own direct copy. That frame costs
`g − 2` sends fewer than the model, and it entered one shard fewer. This was the CI failure of 2026-12-15 (two vote
frames, 6 shard entries of 7, 31 sends of 36, `relays_hops_spent` 2, all six other members admitting both). It was
also #953's earlier symptom, which that issue attributed to a full shard. So on defaults at `g` ≥ 6, a ballot now and
then costs slightly less than the table. **One correction to §2.1 and §2.3:** a ballot has `g` voters, not `g − 1`. The
proposer's own listener answers its own `PROPOSE` and emits both vote forms over the wire like any member. The
proposer counts itself without them (`voters.insert(self…)`, `src/consensus.rs`). Under `Group` those two frames cost
`(g − 1)²` sends each, so a ballot costs `2g(g − 1)²`, not `2(g − 1)³`. Under `Individual` they are addressed to the
node itself and end in its own shard with no send. **The figures assume every member's answer is a vote, and not every
one is** (#951, 2026-12-10). The proposer counts itself, so `⌊g/2⌋` remote votes decide, and it records the decided
floor before it returns. A member that hears the proposal only after that floor reached its node refuses it (`claim`
needs `ballot > floor`): a refusal to the proposer, `PromiseTerm` + `Nack` (`emit_refusal`), no vote. The proposer's own listener is such a member whenever its
queue runs behind the remote votes. A ballot's vote frames are then `2g` less two per refusal. What CI pins: the sends and admissions per vote frame
above, exactly; each ballot's own answer, two vote frames or a refusal at the decided ballot; and that the proposer's
own listener votes on all but at most 5 of a run's 30 ballots (measured under heavy load: at most two refusals
in a run's 30), so the `2g` figure is the run's, not `2(g − 1)`. **The counts assume no frame is lost**, and under
starvation one can be: a frame dropped on a counted door (`dropped_frames`, `frames_fate_unknown`, a relay refused by a
full or stopped shard) while a case runs. Under `Individual` that is a vote the proposer never admits, so the case can
never settle; under `Group` a relay copy, a send short of the model. That is the product's promise (counted, not
delivered; the ballot commits on the quorum's votes), not a count the model gets wrong. So a case that never settles
with frames lost is reported *not measured*, its doors named (in CI, as a `::warning::` and in the step summary),
when the loss explains it. On a final snapshot each vote frame is checked against where the model sends it, node by
node: under `Individual` into its origin's shard and the proposer's, admitted at the proposer only; under `Group` into
every shard and admitted at every other member, once each. A shard entry or admission anywhere else, or more than once
anywhere, fails the case (an excess or a misroute, never a loss); the frames short — (frame, receiver) pairs missing —
must be no more than the frames lost. At most one of the CI test's six cases may be (2026-12-15,
`FULL_MESH_LOST_CASES_MAX`); the own-listener test allows none. A case that settles is measured whatever was lost: under load other traffic loses a frame in about
one case in 25, and those cases matched the model. Votes from one ballot can arrive while the next ballot's proposal is
in flight, even with one ballot at a time. Under `Group` that proposal then decodes them: up to 1.7 decodes a ballot.
Under `Individual` it is 0.

### 6.2 Partial mesh (*measured*): sends per ballot, and per remote vote frame

The cost depends on the electorate's **in-degree**, the number of nodes that hold a member as a forwarding target.
In a freshly formed SWIM mesh it is far from uniform. Each node's active set fills from the peers it learned first, and
it drifts by one swap a tick (`tasks.rs`, the slow shuffle). The nodes that started first were targets of 17–21 of 29
nodes at N = 30, and of 35–50 of 63 at N = 64. The last to start were targets of 5–9. A uniform set would give `k`
(10 and 12). Each row gives both placements, with one ballot in flight.

The table gives two measures. The headline is **per ballot**: every vote frame of the ballot, the proposer's own
included. A **per remote frame** figure leaves out the proposer's own two frames. `Group` pays `(g − 1)²`-order sends
for those two frames, and `Individual` pays nothing for them, so the remote-frame ratio is always the higher of the two.

| N | k | g | electorate (in-degree) | sends per ballot, `Group` → `Individual` | ratio per ballot | ratio per remote frame |
|---|---|---|---|---|---|---|
| 30 | 10 | 3 | first (≈ 20) | 688 → 234 | 0.34× | 0.51× |
| 30 | 10 | 5 | first (≈ 19) | 1 580 → 478 | 0.30× | 0.38× |
| 30 | 10 | 7 | first (≈ 18) | 2 596 → 657 | 0.25× | 0.30× |
| 30 | 10 | 3 | last (≈ 7) | 540 → 759 | **1.41×** | 2.12× |
| 30 | 10 | 5 | last (≈ 7) | 1 046 → 1 557 | **1.49×** | 1.86× |
| 30 | 10 | 7 | last (≈ 7) | 1 756 → 2 091 | **1.19×** | 1.38× |
| 64 | 12 | 3 | first (≈ 45) | 1 145 → 420 | 0.37× | 0.55× |
| 64 | 12 | 5 | first (≈ 43) | 2 651 → 892 | 0.34× | 0.42× |
| 64 | 12 | 7 | first (≈ 36) | 4 606 → 2 320 | 0.50× | 0.59× |
| 64 | 12 | 3 | last (≈ 7) | 767 → 2 292 | **2.99×** | 4.33× |
| 64 | 12 | 5 | last (≈ 9) | 1 442 → 4 147 | **2.87×** | 3.60× |
| 64 | 12 | 7 | last (≈ 7) | 2 453 → 7 794 | **3.18×** | 3.76× |

With `g` ballots in flight, the per-ballot ratios fell in the same bands:
- first placed: 0.25–0.36× at N = 30 and 0.33–0.49× at N = 64;
- last placed: 1.33–1.66× at N = 30 and 2.81–3.23× at N = 64.

**Limits of this comparison:**
- **Unpaired.** Each cell is one run of 14 ballots. The `Group` arm and the `Individual` arm are separate meshes,
  started afresh, so their in-degrees differ (both are in the table). The ratios compare two meshes, not one mesh
  under two scopes. Run-to-run spread is not measured.
- **A fresh mesh.** The skew in in-degree belongs to a mesh seconds old. A mesh that has run long enough for the slow
  shuffle to even out its active sets was not measured. Its in-degree should approach `k`, which would put
  `Individual` near §6.3's model rather than at either end of this table. That is *inferred*.

**Unchanged by topology** (both sizes, both placements):
- **Admissions per ballot:** `2g(g − 1)` under `Group` and `2(g − 1)` under `Individual`, the proposer's only. Every
  emitted vote reached its proposer under `Individual`, through the flood fallback where there was no route.
- **Cross-talk decodes:** with `g` ballots in flight, other proposals decoded 6–9 (g = 3), 20–24 (g = 5) and 45–53
  (g = 7) votes a ballot under `Group`. Under `Individual` they decoded 0.
- **Flood fallbacks:** read from `system_stats` outside the tally snapshot, and reported only, never asserted.
  `individual_flood_fallbacks` (all kinds, every node) read 10–115 a ballot at N = 30 and 10–280
  at N = 64 under `Group`, from the promises and refusals already sent `Individual`. Under `Individual` it read 31–335
  and 44–968. §2.5's observability point is real: that counter's alert will fire.

### 6.3 Against the model

- **Full mesh:** exact, with the `g`-voter correction above.
- **`Group`, partial (per vote frame):** §2.3's `k·g + 3N` gives 120 / 140 / 160 at N = 30 and 228 / 252 / 276 at
  N = 64. Measured, over both placements and both in-flight settings: 88–115 / 101–158 / 120–189, and
  126–196 / 144–298 / 175–339. That is within about 45 %, with the electorate's in-degree deciding which side.
- **`Individual`, partial (per remote frame):** §2.3's expected `(1 − k/(N − 1))·(N − k)·k` is about 130 at N = 30 and
  about 505 at N = 64. A simulation of the forwarding rule on uniform random `k`-out graphs gives 126 and 497
  (*inferred*: a Python model of `tasks.rs`'s rule with TTL 5, not run on nodes). The measured figures bracket it,
  over both in-flight settings, as for `Group`. A high-in-degree electorate measured 54–62 at N = 30 and 105–195 at
  N = 64; one ballot in flight gave 55–60 and 105–193 of those. A low-in-degree electorate measured 174–219 and
  528–657; one ballot in flight gave 174–195 and 528–657. `P(direct)` is the term the mesh's history moves.
- **The ratio:** §2.3 reasoned "about as much at 30 nodes, three times at 100". Measured per ballot, for an electorate
  with below-average in-degree: **1.2–1.5× at 30 nodes and 2.9–3.2× at 64**. For one with above-average in-degree:
  0.25–0.5×. 100 and 1 000 nodes were not measured.

### 6.4 What the numbers decide

**PR 3 (electorate route pinning, option E) is needed before PR 4 flips the default**, if no electorate is to pay
more bandwidth than it does today. Without a direct route, what an `Individual` vote costs depends on how many relays
happen to hold the proposer as a target. That is a property of the mesh's history, not of the electorate. At 64 nodes,
a low-in-degree electorate paid **about three times** today's sends per ballot. That figure comes from a fresh mesh
and an unpaired comparison (§6.2).

Three things hold whatever PR 3 does:
- **Full mesh** (N ≤ 9 on defaults): the change is a clear win, with 4×, 16× and 36× fewer sends per vote frame at
  g = 3, 5, 7, and 6×, 20× and 42× fewer per ballot.
- **CPU:** the win does not depend on topology. Admissions fall from `2g(g − 1)` to `2(g − 1)`, and cross-talk decodes
  fall to zero.
- **PR 2** (the switch, off) is unaffected and can proceed. An operator of a full mesh, or of a mesh whose electorates
  are pinned through `connect_peer`, can turn the switch on today with no bandwidth cost.

### 6.5 Found on the way (outside this note's change): #917

**A node that every other node bootstrapped to receives no signal once the mesh passes `k + k/3` nodes.** Under SWIM,
the continuous de-pin evicts a node's bootstrap from its forwarding set and from its reconcile pool (`tasks.rs`, "SWIM
cutover, part 1"). When every node names the same seed, the seed is in no forwarding set. No frame is sent to it, and
nothing relays one to it. `v2-wsb-scale-transport.md` records that the seed stays current for the KV through its own
anti-entropy pulls. Signals have no such path.

**Evidence:**
- **This measurement's first version, unrecorded.** It bootstrapped every node to node 0 at N = 30. Its first ballot,
  proposed by node 0, failed `Timeout { ballots_tried: 3, votes_last_ballot: 0, quorum_required: 2 }`. The tally showed
  each member's `PrepareAckTerm` (`Individual` to node 0) entering the shards of 29 of the 30 nodes, 87 frames for
  3 ballots, and none at node 0. That run's log is not kept in the tree.
- **The independent reproduction.** PR #916's review reproduced it at N = 14, with node 0's in-degree reaching 0 about
  8.5 s after the mesh settled. Node 0 received neither a `Cluster` nor an `Individual` signal, and its ballot ended
  `Timeout` with 0 votes. The probe was not committed. The details, and the scope of the defect beyond votes, are
  issue **#917**.

The measurement bootstraps each node to a random earlier one instead. The defect bears on option E, and on any
`Individual` traffic to a shared seed (RPC, mailbox). This PR does not change it. Fixed in #921 (released in v2.42.0,
`deprecations.md` §199): three members per bootstrap peer keep it in their forwarding sets; bounded, not guaranteed
(`what-is-proven.md`, *seed-inbound-route-residual*).

---

## 7. Built (PR 2, 2026-12-07): the switch, off

**The switch.** `GossipConfig::consensus_votes_to_proposer` (`mycelium-core/src/config.rs`; env
`GOSSIP_CONSENSUS_VOTES_TO_PROPOSER`, read as its sibling `GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP` is), `false` by
default. In `run_consensus_listener` (`src/consensus.rs`, the `vote_scope` choice above the `VoteForValue` emit) the
listener addresses both vote forms `Individual(proposer)` when it is on, and at `sig.scope` otherwise. Nothing else
in the engine changes: the proposer, the forwarding, admission, the signed bytes. Deprecations **§197**. PR 1's
test-only hook (`TEST_VOTES_TO_PROPOSER`, `votes_to_proposer_for_test`) is gone; the measurement's `Individual` arm
sets the switch.

**Every path that sends or receives a phase-2 vote**, found with
`git grep -n "consensus_kind::VOTE\|VoteForValue\|VoteWithLocality" -- '*.rs'`,
`git grep -n "register_with_capacity(Arc::from(consensus_kind::VOTE)\|register_tap" -- src mycelium-core/src` and
`grep -n "Msg::Vote" mycelium-model/src/*.rs`:

| Path | Sends or receives | With the switch |
|---|---|---|
| `run_consensus_listener`, both vote forms | sends | `Individual(proposer)` — the one emit site of a phase-2 vote in the engine |
| `propose` / `collect_one_ballot` (`vote_rx`, group and cluster proposals) | receives | unchanged; counts a vote whatever its scope. Test: the third-member and mixed-pair tests |
| `cross_propose_inner` (`vote_rx`, `Groups` scope) | receives | unchanged; a proposer outside every group now hears votes. Test: `a_cross_group_proposal_commits_with_votes_to_the_proposer` |
| the proposer's own vote (`voters.insert(self…)`) | not sent | unchanged; its listener's own two frames are addressed to itself and end in its shard |
| a carry's manifest pull (`page_rx`), `CarryManifestPage` | receives `consensus.vote` | not a phase-2 vote; already `Individual` |
| phase-1 promises (`answer_prepare`) | send `consensus.vote` | already `Individual`; unchanged |
| relays (`relay_signal`, the gossip shard's forward) | carry | unchanged rule; an `Individual` vote with no route floods and is not admitted. Tests: the relay-line and random-partial-mesh tests |
| `certificate_holds` / the certificate's votes | read the proposer's collected bytes | unchanged (the bytes are the same) |
| the test forger at `src/lib_tests.rs` (`VoteForValue` sent `Individual`) | sends | unchanged |
| `mycelium-model` slot area, `Msg::Vote` | both | `SlotModel::votes_to_proposer`: `Msg::Vote { to }` delivered to `to` alone |
| `mycelium-model` migration area | both | already one proposer per vote; unchanged |

**Tests** (`src/consensus_votes_to_proposer_tests.rs`), each seen failing first with the scope choice planted back to
`sig.scope`: `a_third_member_admits_no_phase_two_vote_with_the_switch_on_and_does_with_it_off`;
`a_mixed_pair_commits_both_ways_and_each_vote_carries_its_voters_scope` (one on, one off);
`a_cross_group_proposal_commits_with_votes_to_the_proposer`, from a member of one group and from a node in neither
(planted: `Timeout { votes_last_ballot: 0 }`); `a_vote_reaches_an_unpeered_proposer_through_a_relay_that_does_not_admit_it`
(the topology of `test_individual_signal_reaches_unpeered_target_via_relay`);
`ballots_commit_over_random_partial_meshes_with_votes_to_the_proposer` (the topology of
`test_individual_consumers_over_random_partial_meshes`): every ballot commits and only the proposer admits a vote. `mycelium-core`'s
`the_votes_to_proposer_switch_comes_from_the_environment` (planted: the variable not read).

**The model.** `SlotModel::votes_to_proposer` (`with_votes_to_proposer()`), run by hand on the three message-grain
configurations: `acceptor` 7,842,599 states, `reuse_after_lapse` 3,311,813, `reuse_after_release` 4,148,304 —
**exactly the CI pins**, every reachability property reached. §2.7 expected the counts to fall. They do not, because
a vote delivered to a proposer it was not cast for was already a no-op in the model: two proposers never reach phase 2
at one ballot (one promise per ballot, intersecting quorums). The same rule makes §1.3's "same-envelope concurrent
proposer" unreachable at these bounds, and in the engine wherever the two promise quorums intersect (an electorate, or
roster views that agree). CI keeps the over-approximation (also the mixed fleet); the three runs are
`#[ignore]`d tests in `mycelium-model/tests/model.rs`, and the acceptor-model page and the ledger row record them.

**Found in review (#938).** (1) Only the cross-group case gains a proposer outside its groups: a group proposal from
outside the roster is refused `NotAMember` before it is sent (`propose_inner`, since 2.32.0). (2) With a decision sink,
each vote a node addresses to another records a `signal.admission` refusal (`scope_not_admitted`) at the voter's own
local delivery (`mycelium-core/src/ops.rs`, `deliver_locally`), as its promises already do. (3) The liveness trade in
§2.4: one copy per vote over a direct route, against up to `g − 1` at `Group` scope; it should be weighed before PR 4.
§197 states all three.

**Not built here:** route pinning among electorate members (PR 3, option E); the default flip (PR 4); dropping the
legacy vote (option D).

---

## 8. PR 3: electorate routes (design, proposed 2026-12-15; revised after review the same day; revised 2026-12-15 for §226 (lead's decision))

Line numbers in this section are from `origin/main` at `d93b1d08`. The maintainer decided that PR 3 lands before PR 4
flips the default (PR 4 is held as draft #1003). **PR 3a is built** as §8.2 now states it (`src/agent/electorate_routes.rs`;
deprecations §227); PR 3b, §8.6's measurement, is §8.10 (2026-12-16).

**Revised for §226 (lead's decision, 2026-12-15).** The first text assumed every data writer closes at
`writer_idle_timeout_secs`. #1005's review (R2-S1) made a data writer that is backing off stay until it connects or is
evicted (`mycelium-core/src/writer.rs`, the idle arm's hold), so under the first text a route whose writer failed once
was never used, never fed, never released and never re-warmed. Points 2–6, §8.4, §8.6's Restart and Undialable cells,
§8.7's owner-signed paragraph and the paragraph below now give the mechanism that was built: a route backing off is
handled as a pin backing off is under §226, and it is replaceable when the set is full.

**Dependency.** §8.1's finding (a direct route replaces the flood even while its writer cannot send) is fixed in its own
PR, by a separate builder, under deprecations **§226**. That PR makes every direct-route arm follow one rule: send
directly while the writer is connected, and flood otherwise. **PR 3a builds on it.** An electorate route is then one
more arm under the same rule, and the routes take **§227**. PR 3a also assumes that §226 gives a pin a **redial path**.
As built, §226's rule is "direct unless the writer is backing off", and a pin backing off is handed each frame's copy
beside the flood, which is what makes its writer redial. An electorate route takes the same path: a warm leaves a
writer that is backing off alone, and the votes' copies drive its redial (point 3).

### 8.1 What a route is today (*code*)

- **A direct route is a set lookup in the shard, not a connection.** For an `Individual(t)` frame the shard sends to
  `t` alone when `targets.contains(t) || pinned_peers.contains(t)` (`src/agent/tasks.rs:481`). Otherwise it floods to
  every forwarding target (`:496`–`:505`). `targets` is the health monitor's bounded active set (`:421`–`:431`).
  `pinned_peers` is the papaya set behind `connect_peer` / `disconnect_peer` (`src/agent/topology.rs:62`–`:97`).
  **With `group_aware_forwarding = false`**, the shard's other branch (`:462`–`:465`) sends every frame, an
  `Individual` one included, to every target. That branch has no direct route at all.
- **A pinned peer is never a forwarding target.** The shard reads `pinned_peers` only in the `Individual` arm, for the
  frame's own target. A pin carries only `Individual` frames addressed to that peer. It never carries `Cluster`,
  `Group` or `Groups` traffic, and relays never fan out to it.
- **Writers are outbound only, and lazy.** A writer dials on its first frame (`connect_peer` warms one with a `Ping`)
  and idle-closes after `writer_idle_timeout_secs` (30 s by default). The receive side, `handle_connection`
  (`mycelium-core/src/connection.rs:403`), only reads: no frame goes back over an inbound connection.
- **A direct route replaces the flood; it does not add to it.** A target that is pinned, or in `targets`, gets one
  `send_to_peer!`. A writer in its reconnect backoff drops what it takes (`mycelium-core/src/writer.rs:465`–`:469`), and
  nothing floods the frame instead. SWIM's `BecameDead` evicts the writer (`mycelium-core/src/swim.rs:353`–`:359`) but
  leaves the pin. So does the health monitor's `evict_links`, at the de-pin, the shuffle, the reconcile trim and the
  staleness check (`src/agent/tasks.rs:1056`, `:1078`, `:1207`, `:1289`). For a peer in `targets` or a pin, the drop lasts while its
  writer is in backoff, and indefinitely if the peer cannot be dialled. The next frame after a backoff redials. #864's request path does not escape this. With no connected writer it hands the request to
  the shard, and the shard sends it to the same writer when the target is pinned or in `targets`. This is the
  dependency above.
- **What a node knows about an electorate.**
  - For an electorate group: `ElectorateDecl::members`, frozen at genesis and adopted only with a verified certificate
    (`src/agent/electorate.rs:110`; `electorate_view`, `src/consensus.rs:2329`).
  - For a plain group: the roster under `grp/{g}/`, which any admitted member can write (`group_members_ctx`,
    `mycelium-core/src/ops.rs:949`; the shard's own cache, `src/agent/tasks.rs:514`–`:534`).
  - For a `Cluster` proposal: every known peer.
  - The fleet's exclusive electorate, `consensus_electorate`, is a group name, and the group can hold the whole fleet
    (`mycelium-core/src/config.rs:2216`–`:2223`).
  - A `Groups(gs)` proposal forwards as `ForwardHint::All` (`mycelium-core/src/ops.rs:486`), so its proposer may sit
    outside every group.
- **Membership is hearsay without `[tls]`.** A `Ping`'s piggybacked `known_peers` go into `peers` unverified
  (`mycelium-core/src/connection.rs:722`–`:735`). Under `[tls]`, a proposal's `proposer` is bound to its signer by
  `signer_authorized` (`src/consensus.rs:4530`).
- **The connection bounds.** `max_connections` (1 024) caps inbound connections. `max_active_connections` caps the
  active set `k` (`resolved_fanout`, `mycelium-core/src/config.rs:1233`). Pins, control lanes and reply writers sit
  outside `k`.

### 8.2 The mechanism (proposed)

**Only the voter needs a route, and only to a proposer it has heard.** A phase-2 vote travels from voter to proposer.
The cost in §6.2 is the flood of that one hop. §4's option E said "each member `connect_peer`s the others". That holds
`g − 1` routes per member per group, most of them to members that never propose. PR 3 narrows it: a voter opens a
route to a proposer when it admits that proposer's proposal. In a group with one steady leader, that is one route per
member. With rotating proposers, as in the §6 harness, it is at most `g − 1`.

1. **The route set.** A new papaya map on the node, `electorate_routes: papaya::HashMap<NodeId, u64>`, beside
   `pinned_peers`. The value is a **warm stamp**, taken from a per-node `AtomicU64` sequence, so no clock is read. The
   map is separate from `pinned_peers`, so it never adds or removes an embedder's pin.
2. **When a route opens: lazily, at the first proposal heard, decided by Layer III.** In `run_consensus_listener`
   (`src/consensus.rs:5659`), once a `PREPARE*` or `PROPOSE*` is admitted (after `electorate_admits` and, under
   `[tls]`, `signer_authorized`), the listener calls `warm_route(proposer)` when all of the following hold:
   - **`consensus_votes_to_proposer` is on, on this node.** Routes follow the switch (option E3, adopted). This keeps
     PR 3 inert where votes still go at the proposal's scope, and PR 4's flip turns both on together. The cost is that
     promises and refusals, which already go `Individual`, gain routes only where votes do (Q1).
   - **The proposal's scope is `Group(g)`.** `Cluster` and `Groups` open no route (point 7).
   - **The group is a verified electorate** (maintainer's decision, 2026-12-16; §8.8 decision 2): a plain group opens
     no route on any slot.
   - **The group is no larger than `k`:** `g ≤ k`, where `g` is the electorate's member count, and `k` is this node's
     resolved fan-out. A larger group opens no route (point 7).
   - **The proposer is a member:** in `ElectorateDecl::members`.
   - **The proposer is in this node's own view of the membership (`peers`).** Under `[tls]`, the proposer is also the
     signer. Without `[tls]`, an electorate's certificate and `peers` are hearsay (§8.1). A forged `PREPARE` can then make this node
     warm a route to any node another member has named. The worst case is `k` routes, each a connection to a node in
     `peers`. Further forged proposers are refused until those routes idle out (point 4, §8.4).
   - **The proposer is not already in `targets`.** A forwarding target already has a direct route. A route to it would
     only hold a slot.

   **`warm_route` (built as `ElectorateRoutes::warm`) does two things, in this order.** First, it spawns a writer only
   when **no live writer** exists: `get_or_spawn_writer` and a `Ping`, as `connect_peer` does. A writer that is
   dialling or connected is left alone. **An existing entry whose writer is backing off is left alone entirely** (no
   spawn, no `Ping`, no re-stamp): the votes' copies drive its redial (point 3). Then it inserts or re-stamps the
   proposer. A new entry whose writer is already backing off (other traffic spawned it) is inserted without a `Ping`.

   **When the set is full, a new route is refused,** and its votes flood, unless an entry is **replaceable**: its
   writer has ended, **or is backing off**, or its peer is now in `targets` (the published active set) or pinned. An
   entry with another direct route is redundant; one whose writer ended holds no connection; one backing off holds no
   socket, and a set filled with peers this node cannot dial (or, without `[tls]`, forged proposers) would otherwise
   lock out every genuine route. The insert removes that entry first, by the same stamp-checked `compute` as the
   release (point 5).

   **A connected or dialling route is never replaced.** If it were, its writer would keep its socket until it idled
   out, and each new warm would dial again. Route connections would then be bounded by the proposers warmed within one
   idle window, not by `k`, and a genuine connected route could be pushed out.

   Replaceability reads no clock. A connected route that carries nothing idles out within one window and its writer
   ends. When the writer is connected, the warm is two papaya lookups and a stamp. The set has one writer of new
   entries: the cap assumes the node's **one** consensus listener task, so no other insert races the cap check (with
   two listeners it would be best effort, by one). "Never replaced" is approximate: replaceability is judged once, so
   a writer that connects between the judgement and the removal can be replaced, a window bounded by one warm.
   The phase-1 promise sent at that moment still floods: a peer that is only routed takes its route only while the
   writer is **connected** (point 3, #1013's review), and the writer is still dialling. The writer dials during the
   proposer's phase 1, so votes a round trip later should find it connected (*inferred*; §8.6 measures it, under TLS
   too).
3. **When a route is used: only while its writer is connected.** A forwarding target and a pin keep §226's rule
   (`direct_route_usable!`: direct unless backing off). A peer that is **only** routed takes its route only while its
   writer is connected and not backing off (`route_connected!`, #1013's review, S1): a route is warmed at the proposal,
   ahead of the promise, and under §226's rule the promise went into the dialling writer and was lost with a failed
   dial, where before routes it flooded. While the writer is dialling, backing off or gone, the frame floods exactly as
   a frame with no route does (and **only the frame's originator** hands the route's writer the copy described next: a
   relay holding a route floods without it — lead's decision, 2026-12-16, from PR 3b's Undialable cell, about 255
   sends per remote frame with copies at routed relays against about 221 without routes), counted in
   `individual_flood_fallbacks` and `electorate_route_floods`, **and the route's writer is handed its copy too**, last,
   as a pin's is: a writer dials only when it takes a frame, so this copy makes it redial once its backoff ends, and
   the route is direct again when the proposer answers; a dialling writer takes its copy and delivers it if the dial
   succeeds (a duplicate the target's seen-set drops). In the backoff the copy is dropped and counted in
   `dropped_frames`, which overstates loss (the relays carry the frame), as §226 already says of pins. The first text
   said "only while connected" and "no `Ping` into a backoff keeps a dead route alive"; under §226 the writer stays
   alive regardless, so that concern no longer applies.
4. **The bound.**
   - **Routes per node:** at most `k` as resolved when each entry opened (the resolved fan-out, which already honours
     `max_active_connections`); the set does not shrink when `k` falls. Without `[tls]`, hearsay in `peers` can
     inflate `peers.len()` and so `k`, logarithmically (`2⌈log2 n⌉`). A new
     route is refused when the set is full, unless an entry is stale (point 2). Every route connection belongs to an
     entry, except one whose entry was removed — by a replacement (point 2's one-warm window) or by the tick's
     release — while a writer to its peer was started or redialling: each removal judges the entry once, and between
     the judgement and the removal the shard's flood can spawn a writer to the routed peer (`writer_for!`), or a
     backing-off one can redial. That writer connects belonging to no entry and keeps its socket until it idles out.
     So routes add at most `k` outbound connections plus one per such removal. With a non-zero
     `writer_idle_timeout_secs` that is brief, in practice `k + 1`; with `0` such writers persist until an eviction
     ends them and can accumulate (deprecations §227). A writer that other traffic keeps alive would exist without the route.
   - **When `k` shrinks,** the tick trims nothing. New warms are refused until entries release below the new `k`, which
     takes at most one idle window for an entry whose connected writer carries nothing. An entry whose writer is
     backing off is replaceable at once. An entry whose writer other traffic keeps alive is released once its peer is
     in `targets` or pinned; otherwise it holds its slot while that traffic lasts. Pins, control lanes, reply writers
     and the active set's `k` are counted separately, as today.
   - **Routes per peer:** a proposer gains a route only from members of groups no larger than `k`. So its added inbound
     connections are at most `Σ (g_i − 1)`, with each `g_i ≤ k`, over the groups it proposes in.
   - **Fan-in:** for one group, that is fewer than `k`, the order of an ordinary node's forwarding in-degree. It does not
     grow with `N`.
5. **When a route is released.**
   - **Idle.** At each health tick the monitor walks the set (`ElectorateRoutes::release_stale`). For each entry it
     reads the stamp `s`, then checks whether the writer has ended or the peer is now in `targets` or pinned. If so, it
     removes the entry by `compute`, and only if the stamp is still `s`. The closure is a pure comparison, so it is
     safe to retry. **An entry whose writer is backing off stays**, so its redial path (point 3) stays; it leaves by
     replacement (point 2), by an eviction that ends its writer, or when its writer ends.
   - **The race between the two maps.** A concurrent `warm_route` spawns its writer *before* it re-stamps. Take a
     release that read the stamp before the warm. Either it sees the new writer and keeps the route, or its removal
     finds a new stamp and aborts. No fresh route is removed on a stale read (the papaya rule). A connected writer's
     own idle timeout (30 s with no frame) is the route's lifetime.
   - **Leaving a group: idle release only.** Membership leaves by four doors: `MeshHandle::leave_group`
     (`mycelium-core/src/mesh_handle.rs:110`), the gossiped tombstone of this node's own `grp/` key
     (`mycelium-core/src/connection.rs:1222`–`:1227`), `reconcile_boundary_from_store`
     (`mycelium-core/src/signal.rs:1403`) and emergent groups (`src/agent/emergent_groups.rs:585`). A route to a former
     co-member carries only frames addressed to that peer, and it is gone within one idle timeout. So PR 3 hooks none
     of the four doors.
   - **Death and removal.** SWIM's `BecameDead`, the staleness check and a C5 removal evict the writer. The route stops
     being used at once (point 3), and the next tick removes it.
   - **The shuffle.** When a route's peer also rotates out of the active set, `evict_links` closes the shared writer.
     Its next frame respawns the writer (no writer is a usable route under §226), or the next proposal re-warms it
     (*inferred*). PR 3 does not change `evict_links`: its four
     sites are gated (`control_lane_tests.rs:474`–`:476`). The long-run cell in §8.6 measures what this costs.
6. **No reconnect storm.** A proposal re-warms only when no live writer exists (point 2), and never a writer that is
   backing off. **Any broken connection leaves the voter's writer alive and backing off:** a refusal (the proposer's
   `max_connections`, a handshake, a firewall), a write failure (`mycelium-core/src/writer.rs:700`–`:719`) or a
   proposer restart. Under §226 that writer does not close on idle. It redials only when it takes a frame after its
   backoff, and the only frames it takes are the copies the shard hands it beside the flood (point 3). So **a voter
   redials a given proposer about once per reconnect backoff while votes (or other `Individual` frames) to it flow, and
   not at all while they do not**, whatever the proposal rate. After a proposer restart the votes flood for about one
   backoff after it is back, then go direct (*inferred*; §8.6's Restart and Undialable cells measure it, and the CI test
   `a_route_whose_proposer_comes_back_is_direct_again_after_one_backoff` holds it).
7. **No route for the cluster electorate, nor for any group larger than `k`.**
   - **Why.** Routes to `N − 1` peers on every node are the `O(N)` fan-in the de-pin exists to prevent (§8.3). A
     fleet-wide `consensus_electorate` with a steady leader would make all `N − 1` voters warm routes to that leader.
     That load would compete with its `max_connections`.
   - **What the votes cost without routes.** As `g` approaches `N`, a `Group` frame's flood approaches a `Cluster`
     frame's (`k·g + 3N` → `≈ N·k`). An `Individual` flood (`(N − k)·k`) is never above that (§2.3, *inferred*).
   - **The gap.** Between `k` and `N` the comparison is not closed. At N = 30, k = 10, g = 15, §2.3's model gives
     `Group` ≈ 240 sends per vote frame and the unrouted `Individual` ≈ 130–200 (*inferred*). §8.6 adds that cell.
     **Measured (§8.10):** a first-placed group of 15 paid a third of its scope sends unrouted (2 618 against 8 003); a
     last-placed one paid 4 % more (5 194 against 5 001, one unpaired pair). The gap is not closed for a low-in-degree
     electorate. See §8.10's g > k rows.
   - **`Cluster` and `Groups(gs)`.** A `Cluster` proposal's baseline is the full flood. A `Groups(gs)` proposal
     forwards as `All`, so its baseline is the full flood too.
8. **What else stays as it is.**
   - **SWIM and the active set.** Routes never enter `targets`. The active set, the de-pin, the keepers (#917), the
     shuffle and the group-aware forward of `Group` frames are unchanged. The `select` RNG stream draws nothing new.
     SWIM is UDP and never reads writers.
   - **Peer exchange, conditionally.** The warm-up `Ping` carries `known_peers: []`, as `connect_peer`'s does. When
     the proposer does not yet know the voter (`sender_is_new`), its `Ping` arm answers with a ping-back carrying a
     peer sample and an anti-entropy `StateRequest` (`mycelium-core/src/connection.rs:748`–`:812`). Since the voter is
     a member the proposer's own proposal reached, this is rare. It is the same cost as any first contact.

### 8.3 The seed-de-pinning tension

**The reason, quoted.** `src/agent/tasks.rs:423`–`:427`: "Bootstrap peers are NOT re-pinned here — the health monitor
keeps them in the active set only while still discovering, then de-pins them, so a well-known seed stops being a
forwarding target for every node (which would pin O(N) inbound connections on it)." `runtime-invariants.md` adds, after
#917: "**Do not cite the de-pin, or any future load-shedding rule, as licence to empty a node's in-degree:** shed load
by bounding it, never to zero." `connect_peer`'s doc: "general signalling should not [pin] (that is what the seed
de-pinning protects)".

**How the mechanism respects it.**
- **A route is not a forwarding target** (§8.1, *code*). The de-pin protects a seed from carrying every node's gossip
  over `O(N)` inbound connections. A route carries only `Individual` frames addressed to the routed peer: votes,
  promises, refusals and RPC to it. Nothing relays through it.
- **The fan-in is bounded by `k`, not by `N`.** Routes open only within groups of at most `k` members (§8.2, point 2).
  A peer's route fan-in from any one group is below `k`. A shared seed that is also a member gains no more. A
  fleet-wide electorate, or any group larger than `k`, gets no route at all (§8.2, point 7).
- **It is general signalling's opposite case.** `connect_peer`'s doc names the exception: "Any RPC-heavy relationship
  toward a specific peer should pin it". A ballot is one, from each voter to its proposer. Votes, promises and refusals
  all go `Individual` to it.
- **It does not lower anyone's in-degree.** Routes only add direct edges. The #917 keepers and the active set are
  unchanged.

### 8.4 Promise Theory

**What the voter V promises (to the proposer P, about itself).** "Once I admit your proposal, I will try to hold a
direct connection to you, if your group is no larger than my fan-out. I will send you my votes, promises and refusals
over it unless its writer is backing off, and by the flood while it is, handing the writer a copy so it redials." Each part is V's own act: its dial, its choice of
path, its send. V cannot promise that P accepts the connection. P's `max_connections`, a TLS handshake, a firewall
between them, or P's death can each refuse it. V cannot promise that the connection stays up either.

**What V's decision rests on.** V decides inside its own view of the group and the membership. Under `[tls]`, that view
includes a proposer bound to its signer. Without `[tls]`, the view is hearsay (§8.1). A forged `PREPARE` can cost V a
connection to a node in its `peers`, up to `k` of them. While those connections are live (connected or dialling),
every further route is refused, so forged proposers cycled at any rate hold no more than `k` sockets; a connected one
is closed at the idle timeout. A forged proposer V cannot dial leaves a writer backing off, which holds no socket and
is **replaceable**, so a set filled that way cannot lock out a genuine route (§8.2, point 2). It cannot make V's votes
go anywhere but the flood or the proposer they name. No counter attributes a route to a forged
proposal, and none can: without `[tls]`, V cannot tell. The `electorate_routes` gauge shows the set's size.

**What the proposer P promises.** Nothing new. P already promises to count a vote however it arrives (§1.2). It keeps
its general promise to serve inbound connections up to its own caps. That promise is not made to V and does not change.
P does not promise to dial anyone. A proposer-side dial would not help: inbound connections are read-only (§8.1), so
V's votes cannot use a connection P opened.

**What relays promise.** Only their own forwarding rule, unchanged. A relay that holds a connected route to the
target sends to it directly, as it would for a forwarding target.

**When the route cannot be held.**
- **It floods, and keeps trying.** While its writer is backing off, the frame takes the flood fallback and the writer
  is handed one copy, which costs one counted drop and makes it redial after its backoff (§8.2, point 3). A failed
  route costs a bounded flood plus one counted copy per frame, the same as a pin under §226. V keeps a route only
  while it can hold it: a backing-off entry is replaceable. **The unconditional floor stays where it is:** every forwarding target, and every relay applying
  the same rule.
- **What can still be lost.** A route that breaks between the shard's check and the writer's send loses that copy. Any
  direct send has the same exposure. The ballot's retry after its phase timeout recovers it. That is the liveness trade
  already recorded in §2.4: one copy over a direct route, against `g − 1` copies at `Group` scope.
- **Safety is untouched.** No route decides what a vote says or who counts it.

**Nobody promises "the electorate is meshed".** It is a collective outcome that no agent can promise for another. Each
node can only assess its own part, so PR 3 gives it two readings:
- `electorate_routes`, a gauge: the set's size.
- `electorate_route_floods`, a counter: `Individual` frames to a peer in the set that were flooded because its writer was
  not connected (for a target or pin also in the set: backing off).

A sustained rise in the second, beside `individual_flood_fallbacks`, says the routes are not holding.

### 8.5 Alternatives considered

| | What | Why not |
|---|---|---|
| **E1, eager at join** | Each member pins every other member when it joins the group or adopts the electorate, and keeps them warm | `g − 1` connections per member per group, held whether or not anyone proposes, and a keepalive to stop the 30 s idle close. Promises would go direct too, but the cost lasts as long as the membership, not as long as the consensus traffic. That is the "general signalling" pin `connect_peer`'s doc warns against |
| **E2, the proposer dials the electorate for the ballot** | P opens writers to the voters at phase 1 and drops them at commit | Does not help. A voter's vote needs *the voter's* outbound writer, and inbound connections carry nothing back (`handle_connection` only reads, *code*). Using them would be a transport change |
| **E4, the shard opens a route at its first `individual_flood_fallbacks` hit** | The same lazy trigger as §8.2, decided in the Layer II shard | The difference is **who decides**. §8.2's trigger runs in the Layer III listener, which knows that the target is a member's admitted proposer, the group's size and the switch. The shard knows only that an `Individual` frame had no route. It would open routes to any `Individual` target, which is unbounded, unless it learned a consensus fact. Rejected |
| **E5, any connected writer is a direct route** | The shard's test becomes "the target has a connected data writer", for every `Individual` frame | Simple and bounded: no set, no cap. But it changes the route of every RPC reply, mailbox frame and promise in the fleet, not only consensus. A design for votes should not make that change. Worth its own question (Q4) |
| **E6, bias the active set toward group members** | `reconcile` prefers members of this node's groups | Changes the forwarding set of every frame, skews in-degree toward members (the §6.2 problem, made deliberate), and breaks the uniform sample the shuffle maintains. Rejected |

E3 (a route only while the switch is on) is adopted, in §8.2, point 2.

**Recommendation: §8.2.**
- **The trigger.** A voter warms a route to a proposer whose `Group` proposal it admits. This happens only while
  `consensus_votes_to_proposer` is on, only for a group of at most `k` members, and only to a proposer that is not
  already a forwarding target.
- **Use.** Unless the writer is backing off (the dependency's rule); while it is, flood and hand the writer its copy.
- **Bound and release.** At most `k` routes. A new route is refused when the set is full, unless an entry is
  replaceable (writer ended or backing off, or the peer has another direct route). A route is released when its writer
  ends or its peer gains another direct route.
- **No routes** for `Cluster`, `Groups` or larger groups.

### 8.6 The measurement that proves it

**Extend §6's harness** (`src/consensus_vote_cost_tests.rs`, `measure`, `:311`). The `Individual` arm then runs with
routes, which it does whenever the switch is on. Add a third arm, `Individual` with routes disabled through a test-only
hook, so the table keeps §6.2's baseline beside the new figure.

**What is counted.** Each arm counts its sends per ballot: the phase-2 vote frames the shards hand to writers, as in
§6, **plus every warm-up `Ping`**, one send each. The `Group` arm has no warm-ups, so it counts vote frames only. The
whole run is counted, first ballots included. Reported, not asserted: connections opened (`cached_connections` before
and after), `electorate_route_floods`, `individual_flood_fallbacks`, route evictions, and dials per proposer.

**`vote_sends_with_electorate_routes_are_at_or_below_group_scope`.** The test is `#[ignore]`d and listed in
`scripts/test-coverage-exceptions.txt` beside `measure_vote_cost_in_a_partial_mesh`. Run it by hand. Every ballot must
commit in every cell. The cells:

| Cells | Setting | Pass criterion |
|---|---|---|
| **Base** | N ∈ {30, 64}; g ∈ {3, 5, 7}; electorate first or last placed; one ballot and `g` in flight; no TLS, back-to-back ballots | sends ≤ the `Group` arm's in the same cell; admissions stay `2(g − 1)` |
| **TLS** | N = 30, g ∈ {3, 7}, last placed, `[tls]` on both arms | sends ≤ `Group`'s. The handshake must finish within phase 1, or the votes flood |
| **Sparse** | N = 30, g = 5, last placed, `writer_idle_timeout_secs = 1`, a 2 s gap between ballots, so every route has idled out before each ballot | sends ≤ `Group`'s. Every ballot re-warms, so this is the cell where a slow dial shows |
| **Long run, shuffle active** | N = 30, g = 5, last placed, 200 ballots over at least 120 s, so the shuffle swaps one active-set member a tick and `evict_links` closes route writers | sends ≤ `Group`'s; report how often a vote flooded after an eviction |
| **Cap** | N = 30, g = 7 with all seven rotating (six proposers per voter), cap forced to 2 by a test hook | sends ≤ the **no-route** arm's, never above it. At every sample on every node, in the same mesh: `electorate_routes` ≤ 2, and live writers to route-set peers that are neither targets nor pinned ≤ the set's size. Refusals are reported. ≤ `Group` is not expected here: most votes flood by construction |
| **Many groups** | N = 30, each node in three groups of g = 5 with rotating proposers, so a voter hears more than `k` proposers | sends ≤ `Group`'s at the default cap, with refusals active. At every sample on every node, in the same mesh: `electorate_routes` ≤ `k`, and live writers to route-set peers that are neither targets nor pinned ≤ the set's size |
| **Restart** | N = 30, g = 5, last placed. One proposer is killed and restarted mid-run | every ballot after the restart commits. Sends ≤ the no-route arm's over the same ballots. Report how long its voters flooded after it was back, expected about one reconnect backoff (the votes' copies drive the redial; revised for §226) |
| **Undialable** | N = 30, g = 5, last placed. A test hook makes every voter's dial to one proposer fail, while relays reach it | that proposer's ballots commit, and the route still floods (counted in `electorate_route_floods`). Its sends ≤ the no-route arm's plus one copy per vote to the backing-off writer. Dials per voter to it ≤ min(frames to it, ⌈run time / reconnect backoff⌉) + 1, which is no storm (revised for §226). **Measured 2026-12-16** (§8.10): not met by 48 sends of about 21 700 (0.2 %, within one flood's variance), the miss recorded; the copy count added beside it (at most one per vote frame its originator sent, none relayed) passes. The precondition, relays reach it, is asserted (`UNDIALABLE_RELAYS_MIN`) |
| **Larger than `k`** | N = 30 (k = 10), g = 15; no route by design | report `Group` against unrouted `Individual`, which closes or reopens §8.2 point 7's gap |
| **Cluster** | N = 30, `cluster_propose`; no route by design | `Individual` sends ≤ `Cluster`'s, which turns §2.3's "never worse for a cluster proposal" from *inferred* to *measured* |

In the base cell the expectation is about `2(g − 1)` sends per ballot, plus a flood and a `Ping` for each voter's first
ballot to each proposer. That compares with 540–4 606 under `Group` (*inferred*). The margin there is large enough that
§6.2's unpaired-mesh limit does not decide the verdict. The other cells are where the design floods by construction,
and where the criterion can fail.

**In CI** (not ignored), each seen failing first:
- **`a_vote_over_an_electorate_route_is_one_send_in_a_partial_mesh`.** N = 14, `k` = 8, a low-in-degree electorate of
  3. After the first ballot, every remote vote frame costs exactly one send. Planted: the route arm removed, so the
  frame floods.
- **`a_vote_floods_when_its_routes_writer_is_backing_off`** (renamed for §226). `TEST_CONNECT_PAUSE_MS` makes the
  proposer undialable and the voter's route writer backs off. The vote floods, `electorate_route_floods` counts it, the
  ballot commits, and the route stays. That a warm sends no `Ping` into the writer (`Warm::Held`) is held by the unit
  test below. Planted: the backing-off check removed for routes, so the vote is lost in the writer and the ballot
  times out.
- **`a_route_whose_proposer_comes_back_is_direct_again_after_one_backoff`** (added with the revision). From the
  previous test's state the proposer answers dials again; the votes' copies make the writer redial after its backoff,
  it connects, and the next ballot's votes are one send each. Planted: the copy not handed to a route's writer, so the
  writer never redials.
- **`a_first_warm_to_an_undialable_proposer_still_floods_the_promise_and_the_votes`** (#1013's review, S1). The
  proposer is undialable before its first proposal warms the route; the promise and votes flood and the ballot commits
  at its first try. Planted: §226's rule for a route (direct while dialling), so the promise was lost with the dial.
- **`the_listener_opens_a_route_only_to_a_member_of_an_electorate_no_larger_than_k`** (its name since 3.0.0) (#1013's review,
  M1). `warm_electorate_route` itself: the switch, the scope, `g` and membership read from the electorate or the
  roster. Planted: each check removed in turn.
- **`routes_open_only_to_admitted_members_of_groups_no_larger_than_k`.** No route opens for any of these: a proposer
  outside the roster; one outside `peers`; one already in `targets`; a group of `k + 1`; a `Cluster` or `Groups`
  proposal; the switch off.
- **`a_full_route_set_refuses_a_new_route_unless_an_entry_is_stale`.**
- **`a_route_is_released_when_its_writer_ends_and_a_concurrent_warm_survives`.** Idle release, and the stamp-checked
  removal against a warm that lands between the check and the remove.

### 8.7 Effects

- **Surface.**
  - **No new switch.** Routes follow `consensus_votes_to_proposer` (off by default when this was written; on by default since 2.44.0, §9).
  - **No new configuration field.** The cap is the resolved `k`.
  - **`group_aware_forwarding = false`:** routes do nothing. That branch of the shard sends every frame to every target
    and reads no direct route (§8.1). The listener still warms, so the bound and the counters hold, but no frame takes
    a route.
  - **New readings:** `SystemStats::electorate_routes` and `electorate_route_floods`, the same in `GET /stats`, and the
    metrics `gossip_electorate_routes` (gauge) and `gossip_electorate_route_floods_total`. A `SystemStats` literal is
    a source break, as in 2.42.0.
- **Deprecation §227** (§226 is the dependency's). It applies with the switch on:
  - a node opens up to `k` more outbound connections, to proposers of its groups of at most `k` members. Past `k`, a
    new route is refused, and those votes flood until an entry goes stale (its writer ends, or its peer enters `targets` or is pinned);
  - those connections sit outside `max_active_connections`. They are the one exception to that cap besides pins,
    control lanes and reply writers, and are bounded by the same `k`;
  - a proposer receives up to `Σ (g_i − 1)` more inbound connections, each `g_i ≤ k`, which count against
    `max_connections` and `max_connections_per_source`;
  - a group larger than `k`, the fleet-wide `consensus_electorate` included, gets no routes and floods its votes;
  - `individual_flood_fallbacks` falls for consensus traffic.

  `tuning.md`'s reading of that counter and §197's "what you may notice" are amended. With the switch off, nothing
  changes. PR 4's §197 amendment then states that routes come with the default.
- **Wire.** Unchanged. The warm-up is the existing `Ping`. No frame, no `ConsensusMsg` variant, no `WIRE_VERSION`. Mixed
  fleets: a route is a sender-side choice, so an old relay or proposer sees only a direct frame, as from any forwarding
  target.
- **The acceptor model.** Unchanged, and no pin moves. Routing sits below the model's network, which may deliver, delay
  or lose any message (§2.7). The acceptor-model page's reviewer question ("does `mycelium-model` still describe
  this?") has the answer yes: the model has no notion of route.
- **Locks.** None added. `electorate_routes` is papaya, as `pinned_peers` is, and the warm sequence is an atomic, so the
  lock-order table gains no row. The papaya rules hold:
  - the release's removal is a `compute` that only compares a stamp, so it is safe to retry, and it does not act on a
    stale read (§8.2, point 5);
  - a stale read in the shard picks direct or flood, and both deliver (§8.4).
- **Simulation seams and replay.** No new clock, RNG or filesystem call: the stamp is a sequence, not a time.
  `scripts/sim-seams-baseline.txt` is unchanged. A recording made before PR 3 with the switch on diverges at the first
  warm-up's writer event. D14 detects that, as with PR 2 (§2.8).
- **Owner-signed records.** A route decides no authority. It only picks a path for frames that also arrive by the
  flood. A forged `grp/` roster entry, or a forged `PREPARE` without `[tls]`, can cost at most `k` connections to nodes
  in `peers`. Further routes are refused while those connections are live (connected or dialling), and a connected
  one is idle-closed; a forged route this node cannot dial is backing off and replaceable, so it cannot lock the set
  (§8.4). That is availability soft state, outside the rule. §8.2 bounds it, and it is not attributed to forgery by
  any counter.
- **Pages, under rule 5.**
  - `docs/features/consensus-electorates.md` and `signal-mesh.md`: the "pin routes (`connect_peer`) before turning it
    on" advice is replaced.
  - The configuration row for the switch.
  - `runtime-invariants.md` § *Individual-scope routing*: a third kind of direct route, not a carve-out.
  - `tuning.md` and `metrics.md`.
  - This note's §8, restated as built.

### 8.8 Size, PR split, and open questions

**Size** (*inferred*): about 300 lines of engine code and about 700 lines of tests, plus the docs above. The engine
code is the map and its context plumbing, `warm_route` with its conditions and eviction in the listener, the shard's
arm, the tick's release, and two counters. That is more than 15 files, so two PRs, after the dependency:
- **PR 3a, the mechanism — built (2026-12-15):** the map, the trigger, the shard arm, eviction and release, the
  counters, the five CI tests (with the second renamed for §226) and the restart test the revision added, §227 and the
  feature pages. **Not built in 3a:** `tuning.md`, `metrics.md` and `runtime-invariants.md`'s *Individual-scope
  routing* (§8.7's page list), left to 3b. **After #1013's review:** a peer that is only routed is direct only while
  its writer is connected (point 3); `runtime-invariants.md` is updated here; `tuning.md`, `metrics.md`,
  `configuration.md`, the switch's field doc and `owner-signed-records.md` are left to the docs PR.
- **PR 3b, the evidence — measured (2026-12-16, §8.10):** the harness extension with §8.6's cells, run by hand. Every
  measured cell passes, except Undialable's send criterion, not met by 48 sends of about 21 700 (0.2 %, within one
  flood's per-frame variance); its copy count, which measures the promise directly, passes. 4 scope arms are *not
  measured*, their losses explained by counted drops. **The row closes on this evidence.** PR 4 (#1003) rebases on 3b.

**Decided by the maintainer, 2026-12-15** (the questions as first put are in the PR's history):
1. **Routes follow `consensus_votes_to_proposer`.** No separate switch: one knob, and PR 4 turns both on.
2. **The bounds are `k`.** A group gets routes only when `g ≤ k`, and a node holds at most `k` routes, `k` its resolved
   fan-out. No new config field.
   **Amended by the maintainer, 2026-12-16: verified electorates only; plain-group routes wait for proposals that
   carry a signed group and freshness.** The scope is outside the signed payload and `grp/` is not owner-signed, so a
   member could re-scope a proposer's genuine `PREPARE` under a forged two-member group and aim about every node's
   route at one proposer; and a `PREPARE` carries no freshness, so even a slot-bound `leader/{g}` one replays for ever
   to rotating forged members (an exception for leader slots, first built, was dropped the same day). Under `[tls]` the
   per-proposer bound then holds per electorate (`g − 1 ≤ k − 1`; the union of the members, minus itself, for a
   proposer in several): the membership is committed, `electorate_admits` checks the digest and that this node is a
   member, and the warm's own check that the proposer is one and `g ≤ k`. Caveat, predating this note: once adopted an
   electorate's membership is fixed, but `genesis_acceptable` accepts a genesis whose members equal the forgeable
   `grp/{g}` roster a node sees, so a member can steer which nodes form an electorate; the bound still holds. Without
   `[tls]` it does not: forged proposals under forged electorates can aim routes at a proposer from about every node
   with `[persistence]` (only such a node adopts a genesis), bounded by its `max_connections`. Built in the follow-up to #1013 (`warm_electorate_route`); tests
   `a_plain_group_proposal_on_an_ordinary_slot_opens_no_route`, `a_prepare_re_scoped_under_a_forged_group_opens_no_route`,
   `a_plain_groups_leader_slot_opens_no_route`, `a_genesis_prepare_under_a_plain_group_opens_no_route`.
3. **A pin's flood floor** is the dependency's own PR (§226).
4. **E5** ("any connected writer is a direct route" for every `Individual` frame) is not part of this row; it would be
   its own question.
5. **Warm at the first proposal heard** (§8.2), accepting one flooded promise round per idle period; not at join (E1).
   As built after #1013's review, that flooded round is also what a failed first dial costs: nothing is lost to it.
6. **All of §8.6's cells** close the row, TLS, the long run and many groups included.

### 8.9 Against §4, §6.4 and the feature page

- **Pinning is not free of loss.** §6.4 and `consensus-electorates.md` say a mesh whose electorates are pinned through
  `connect_peer` can turn the switch on "with no bandwidth cost". That is true of sends. But a pin replaces the flood
  (§8.1, *code*). While the pinned writer backs off, or when the voter cannot dial the proposer although relays can
  reach it, the vote is dropped in the writer and the ballot retries. Nothing floods it. The dependency (§226) fixes
  this for pins, forwarding targets and #864's request path.
- **§4's option E is wider than the cost needs.** It says "each member `connect_peer`s the others … (bounded by `g`)".
  Only voter-to-proposer routes carry votes, so §8 narrows E to the proposers a voter hears.
- **"Bounded by `g`" is no bound when `g` is near `N`.** A fleet-wide `consensus_electorate` is a group. §8 also bounds
  by `k` (§8.2, point 7).
- **E is not only about electorates.** E says "electorate", but a group without an electorate (a `grp/` roster) pays
  the same partial-mesh cost. §8 covers both.
- **§2.3's "never worse for a cluster proposal" is not measured.** §6 ran only `group_propose`. §8.6 adds the arm.
- **A pin keeps a route, not a connection.** The de-pin, the shuffle, the reconcile trim and the staleness check close a
  pinned peer's writer when it leaves the active set (§8.1). The pin stands and the next frame redials.
  `runtime-invariants.md`'s "keeps a direct route" is right. Its "actively warms" holds only until the peer next leaves
  the active set.

### 8.10 Measured (PR 3b, 2026-12-16)

**What was run.** `vote_sends_with_electorate_routes_are_at_or_below_group_scope` (`src/consensus_vote_cost_tests.rs`,
`#[ignore]`d, run by hand), on `main` after #1016 (routes for verified electorates only; a routed writer handed a copy
at the frame's originator only). The base cells, Cap, Many groups, Sparse, Long run, g > k, Cluster and the roster
control ran at `381e6e4a`; TLS and Restart at `cd16b27d`, after two harness fixes that touch only those cells (a vote
lost before the restart is *not measured*, not a panic; one `[persistence]` root per node, which `[tls]`'s identity
journals need); Undialable at `899aca9e`, after #1017's review (all four voters undialable, the precondition asserted).
One laptop (12 cores, load average about 9 from other work), `cargo test
--lib --features tls` in a debug build.

**How the harness runs a cell** (the lead's decisions of 2026-12-16):
- **Arms.** The scope arm (votes at the proposal's scope) runs on a mesh of its own: `consensus_votes_to_proposer` is
  configuration, read at start, so it cannot share a mesh with the other two. The no-route arm (`TEST_ROUTE_CAP` = 0)
  and the routes arm are **paired on one mesh**, no-route half first, so the comparison that decides Cap, Restart and
  Undialable is not between two fresh meshes (§6.2's limit). Undialable interleaves the two ballot by ballot.
- **Electorates.** Every group declares a verified electorate (`declare_electorate`) before its ballots, so every
  node has `[persistence]` (a member without it refuses the genesis, `acceptor_guard`). The roster control runs the
  same ballots on a plain group.
- **Sends** are the phase-2 vote frames the shards hand to writers plus every warm-up `Ping`, per ballot, over the
  arm's whole half, first ballots included.
- **Not measured** (tightened by #1017's review). A partial-mesh arm whose votes did not all reach their proposers,
  while every ballot committed, is *not measured* and its loss doors named, as #1012 does for the full mesh — but only
  when the shortfall is no more than the frames dropped on counted doors. Relays not made with the hop budget spent
  (`relays_hops_spent`, #1008) are named and explain nothing: background traffic spends hop budget too. Only a
  comparison arm (scope or no-route) may be not measured: the routes arm must be, and a cell must keep at least half
  its arms, or the test fails. A residual looseness: the counted drops are node-wide frames of any kind, not vote
  frames, so the excuse a comparison arm gets is loose; the routes arm, which may not be excused, is unaffected. Seen
  failing first: a planted silent drop of one routed vote in the shard failed the base
  cell N = 30, g = 3, last ("1 vote(s) never reached their proposer, and the 0 frame(s) lost on counted doors do not
  explain it (79 relays not made with the hop budget spent are not an explanation)"); under the first rule those 79
  relays made it *not measured*. `measure_vote_cost_in_a_partial_mesh` keeps PR 1's assertion under the same rule: its
  `Individual` arm is always measured.
- **Every ballot committed** in every arm of every cell (the harness fails otherwise).

**Reproduce:**

```bash
MYCELIUM_VOTE_COST_CELLS=base30,tls,sparse,long,cap,many,restart,undialable,bigg,cluster,roster \
  cargo test --lib --features tls consensus_vote_cost_tests::vote_sends_with -- --include-ignored --nocapture
MYCELIUM_VOTE_COST_CELLS=base64 cargo test --lib --features tls consensus_vote_cost_tests::vote_sends_with -- --include-ignored --nocapture
```

The first run **ends FAILED by design**: Undialable's send criterion is a recorded miss (below), and the test reports it
as one. Both need `--features tls`; without it the `tls` cell fails ("run with --features tls").

#### Base cells (N = 30, k = 10; N = 64, k = 12; 14 ballots an arm)

Sends per ballot, scope arm → routes arm (no-route arm in brackets); electorate in-degree in the routes arm's mesh.
Admissions in the routes arm: `2(g − 1)` a ballot, every one at the proposer, in every measured cell (11.57–12.00 at
g = 7 and 7.43–8.00 at g = 5 where a member that heard the proposal after the decision refused it, #951).

| N | g | placement | in flight | scope | routes (pings) | no-route | criterion |
|---|---|---|---|---|---|---|---|
| 30 | 3 | first | 1 | 700.2 | 4.1 (0.07) | 110.4 | pass |
| 30 | 5 | first | 1 | 1 600.3 | 8.4 (0.43) | 402.3 | pass |
| 30 | 7 | first | 1 | 2 584.4 | 12.6 (0.64) | 605.1 | pass |
| 30 | 3 | first | g | 684.6 | 4.1 (0.14) | 288.3 | pass |
| 30 | 5 | first | g | 1 507.3 | 8.3 (0.29) | 315.4 | pass |
| 30 | 7 | first | g | 2 639.4 | 12.6 (0.64) | 880.0 | pass |
| 30 | 3 | last | 1 | 512.6 | 4.4 (0.43) | 935.1 | pass |
| 30 | 5 | last | 1 | 1 050.9 | 8.9 (0.93) | 1 582.9 | pass |
| 30 | 7 | last | 1 | 1 667.9 | 14.1 (2.07) | 2 464.1 | pass |
| 30 | 3 | last | g | 512.0 | 4.3 (0.29) | 959.6 | pass |
| 30 | 5 | last | g | 977.0 | 9.0 (1.00) | 1 467.7 | pass |
| 30 | 7 | last | g | *not measured* | 13.6 (1.71) | 2 402.6 | not measured |
| 64 | 3 | first | 1 | 1 035.4 | 4.1 (0.14) | 1 347.7 | pass |
| 64 | 5 | first | 1 | 2 362.2 | 8.3 (0.29) | 1 795.6 | pass |
| 64 | 7 | first | 1 | 4 036.1 | 12.7 (0.71) | 3 173.1 | pass |
| 64 | 3 | first | g | 1 043.4 | 4.1 (0.14) | 1 191.5 | pass |
| 64 | 5 | first | g | 2 488.4 | 8.2 (0.21) | 2 143.1 | pass |
| 64 | 7 | first | g | 3 761.1 | 12.3 (0.71) | 2 726.4 | pass |
| 64 | 3 | last | 1 | 810.9 | 4.3 (0.29) | 2 180.1 | pass |
| 64 | 5 | last | 1 | *not measured* | 9.2 (1.21) | 4 985.1 | not measured |
| 64 | 7 | last | 1 | 2 381.9 | 14.4 (2.36) | 7 498.4 | pass |
| 64 | 3 | last | g | *not measured* | 4.4 (0.36) | 2 445.6 | not measured |
| 64 | 5 | last | g | 1 585.6 | 8.4 (1.00) | 3 891.7 | pass |
| 64 | 7 | last | g | *not measured* | 14.4 (2.43) | 7 438.3 | not measured |

**The four scope arms not measured**, each a vote that never reached its proposer, all on a last-placed (low
in-degree) electorate. Each is explained under the tightened rule (shortfall ≤ counted drops), and each cell kept 2 of
its 3 arms; no routes arm was lost:
- N = 30, g = 7, g in flight: 1 vote short; 3 frames dropped, all as a writer was evicted (`frames_dropped_on_evict`);
  341 relays not made with the hop budget spent.
- N = 64, g = 5, 1 in flight: 1 short; 20 dropped, all on eviction; 2 230 relays out of hop budget.
- N = 64, g = 3, g in flight: 1 short; 3 dropped, all on eviction; 1 717 relays out of hop budget.
- N = 64, g = 7, g in flight: 2 short; 3 dropped, all on eviction; 2 914 relays out of hop budget.

**§8.6's reported items, base cells, routes arm** (from the same runs; totals over the 14 ballots).
`individual_flood_fallbacks` counts every `Individual` frame (promises and refusals too); the no-route arm's is in
brackets. *Route evictions* are the sampler's routed writers that ended while their peer was routed. **Dials per
proposer: not built** for the base cells (counted only in the Undialable cell). The routes arm ran after the no-route
half on its mesh, and its promises rarely flooded; why it was 0 in most cells is not established.

| N | g | placement | in flight | connections before → after | `electorate_route_floods` | `individual_flood_fallbacks` (no-route arm) | routed writers ended while routed |
|---|---|---|---|---|---|---|---|
| 30 | 3 | first | 1 | 472 → 473 | 0 | 0 (165) | 0 |
| 30 | 5 | first | 1 | 469 → 475 | 0 | 0 (717) | 0 |
| 30 | 7 | first | 1 | 466 → 475 | 0 | 0 (1133) | 0 |
| 30 | 3 | first | g | 452 → 454 | 0 | 0 (492) | 0 |
| 30 | 5 | first | g | 452 → 456 | 0 | 0 (543) | 0 |
| 30 | 7 | first | g | 481 → 490 | 0 | 0 (1704) | 0 |
| 30 | 3 | last | 1 | 460 → 466 | 0 | 0 (1950) | 0 |
| 30 | 5 | last | 1 | 467 → 480 | 0 | 0 (3304) | 0 |
| 30 | 7 | last | 1 | 465 → 494 | 0 | 0 (5155) | 0 |
| 30 | 3 | last | g | 443 → 447 | 0 | 0 (2012) | 0 |
| 30 | 5 | last | g | 472 → 486 | 0 | 0 (3073) | 0 |
| 30 | 7 | last | g | 467 → 491 | 0 | 0 (5026) | 0 |
| 64 | 3 | first | 1 | 1290 → 1294 | 0 | 0 (2258) | 0 |
| 64 | 5 | first | 1 | 1320 → 1324 | 0 | 0 (2976) | 0 |
| 64 | 7 | first | 1 | 1345 → 1376 | 0 | 0 (5393) | 0 |
| 64 | 3 | first | g | 1314 → 1316 | 0 | 0 (1982) | 0 |
| 64 | 5 | first | g | 1319 → 1322 | 0 | 0 (3613) | 0 |
| 64 | 7 | first | g | 1305 → 1327 | 0 | 0 (4641) | 0 |
| 64 | 3 | last | 1 | 1322 → 1353 | 1 | 59 (3803) | 0 |
| 64 | 5 | last | 1 | 1340 → 1368 | 1 | 55 (8807) | 0 |
| 64 | 7 | last | 1 | 1312 → 1352 | 1 | 50 (13105) | 0 |
| 64 | 3 | last | g | 1372 → 1377 | 0 | 0 (4354) | 0 |
| 64 | 5 | last | g | 1305 → 1332 | 0 | 0 (7032) | 0 |
| 64 | 7 | last | g | 1348 → 1401 | 0 | 0 (13175) | 0 |

#### The other cells (N = 30)

**§8.6's reported items, the other cells** (from the same runs; totals over each arm's ballots): connections
(`cached_connections`, summed) before → after, and `individual_flood_fallbacks`, per arm. **Not built** for these cells:
dials per proposer (Undialable only) and route evictions outside Long run's sample (its 8).

| Cell | scope arm | no-route arm | routes arm (route floods) |
|---|---|---|---|
| TLS g = 3 | 463 → 467, 533 | 457 → 454, 1 972 | 454 → 467, 135 (7) |
| TLS g = 7 | 476 → 481, 1 358 | 462 → 468, 5 370 | 468 → 499, 638 (65) |
| Sparse | 359 → 321, 1 139 | 332 → 323, 3 105 | 317 → 316, 198 (13) |
| Long run | 444 → 446, 12 639 | 458 → 471, 29 541 | 483 → 452, 19 (1) |
| Cap | 453 → 454, 1 669 | 441 → 441, 5 490 | 441 → 449, 3 444 (1) |
| Many groups | 466 → 506, 8 410 | 446 → 496, 24 160 | 481 → 625, 419 (3) |
| Restart | 442 → 463, 6 402 | 464 → 465, 15 959 | 465 → 499, 1 305 (126) |
| g > k, first | 453 → 453, 1 713 | 441 → 441, 5 320 | 441 → 441, 5 336 (0) |
| g > k, last | 454 → 477, 3 749 | 463 → 463, 10 843 | 463 → 464, 10 811 (0) |
| Cluster | 185 → 304, 3 410 | — (not run) | 185 → 304, 9 940 (0) |

| Cell | Criterion | Measured | Verdict |
|---|---|---|---|
| **TLS**, g = 3, last | sends ≤ scope's | 4.4 (pings 0.43) ≤ 525.8 (no-route 946.9; 0.50 route floods a ballot); admissions 4.00 | pass |
| **TLS**, g = 7, last | sends ≤ scope's | 74.1 (pings 2.21) ≤ 1 746.5 (no-route 2 567.9); admissions 11.71. **Not the base margin:** 74.1 against 14.1 without TLS, with 4.64 route floods a ballot — the handshake often did not finish within phase 1, so votes flooded | pass |
| **Sparse**, g = 5, last, idle 1 s, 2 s gap | sends ≤ scope's | 10.8 (pings 2.79) ≤ 1 009.2 (no-route 1 483.0); 37 routes opened, 43 re-stamped; 0.93 route floods a ballot | pass |
| **Long run**, g = 5, last, 200 ballots 610 ms apart | sends ≤ scope's, over ≥ 120 s | 8.1 (pings 0.09) ≤ 1 119.0 (no-route 1 000.4); 122 s; one route flood in 200 ballots; 8 routed writers ended while routed (5 668 samples × 30 nodes) | pass |
| **Cap**, g = 7, last, cap 2 | sends ≤ no-route's | 1 646.3 (pings 0.57) ≤ 2 634.4 (scope 1 585.2); 96 refusals, 14 opened | pass |
| Cap | every sample: routes ≤ 2, live writers ≤ the set | at most 2 routes and 2 live writers; 0 over in 111 samples × 30 nodes | pass |
| **Many groups**, five groups of 5 a node (§8.6 says three; five by the lead's decision, since three gave no refusal), 150 ballots, every group at once | sends ≤ scope's | 27.5 (pings 1.29) ≤ 1 146.5 (no-route 1 079.3); admissions 7.95 | pass |
| Many groups | refusals > 0 (lead's decision) | 22 refusals; 279 opened, 470 re-stamped, 429 direct | pass |
| Many groups | every sample: routes ≤ k, live writers ≤ the set | at most 10 routes (k = 10) and 10 live writers; 0 over in 1 094 samples × 30 nodes | pass |
| **Restart**, g = 5, last, 80 ballots 250 ms apart, a proposer down for 5 ballots in each half | sends after the restart ≤ no-route's | 9 434 (every `Ping` of the half charged here) ≤ 72 208 over the 55 ballots after it (scope 58 322) | pass |
| Restart | direct again after it is back (about one backoff) | sends per remote frame of its ballots, by time since it was back: 193, 187, 180 (0.2–1.0 s), 116, 116, 107, 94, 94, 46 (to 6.8 s), then 1.00 from 8.0 s; backoff 5 s, jittered to 2.5–7.5 s | pass |
| **Undialable** | see below | | send criterion **not met** by 48 of about 21 700; copy count pass |
| **g > k** (g = 15), first | report | scope 8 002.7 against unrouted `Individual` 2 617.8 (no-route 2 610.1); no route opened | reported |
| **g > k** (g = 15), last | report | scope 5 001.2 against 5 194.0 (no-route 5 208.3); no route opened | reported |
| **Cluster** | `Individual` ≤ `Cluster`'s | 4 794.0 ≤ 17 147.6; no route opened | pass |
| **Roster control** (plain group, ordinary slots) | no route opens (after #1016) | no warm at all | pass |

**g > k closes §8.2 point 7's gap only in part.** A first-placed group of 15 paid a third of its scope sends unrouted;
a last-placed one paid 4 % more (5 194 against 5 001). §8.2 point 7's *inferred* "never above" does not hold for an
electorate of low in-degree at g = 15, N = 30; it is a single unpaired pair, within the spread the base cells show.

#### Undialable: the send criterion missed by 0.2 %; the copy count passes

**The cell as §8.6 describes it** ("every voter's dial to one proposer fails, while relays reach it"), as run at
`899aca9e`: 120 ballots 250 ms apart (29.8 s, about six nominal backoffs), the two `Individual` arms **interleaved
ballot by ballot** on one mesh (`TEST_ROUTE_CAP` flipped, and the route sets emptied before each no-route ballot), 12 of
the proposer's ballots in each.
- **All four voters undialable.** A per-source pause (`TEST_CONNECT_PAUSE_FROM_MS`) fails each voter's dial to the
  proposer past the connect bound; each voter's writer to it is then evicted, and the cell starts only once no voter
  holds a connected one (a structural poll). Every other node dials it as usual.
- **The precondition, asserted** (the lead's decision): the proposer is the member most non-voters hold as a forwarding
  target, and at least `UNDIALABLE_RELAYS_MIN = 5` non-voters must hold a connected writer to it when the cell starts,
  or the cell fails as a setup failure, not *not measured*. It held: **7** relays on the paired mesh, **6** on the scope
  arm's. That makes the proposer the most favourably placed member, the one most non-voters forward to; the opposite
  case, a proposer forwarded to mostly by its own voters, is the open item below and its `what-is-proven.md` row.
- Every ballot committed, and every vote reached its proposer, in both meshes.

| Criterion | Measured | Verdict |
|---|---|---|
| **As first stated:** its sends ≤ the no-route arm's plus one copy per vote | routes ballots 21 706 + 4 pings = 21 710, 222–231 sends a remote frame; no-route ballots 21 566 + 96 = 21 662, 221–230 a remote frame (scope arm 12 527) | **not met** by 48 sends of about 21 700 (0.2 %) |
| copies to a routed writer that is not connected: ≤ 1 per originated vote frame, none relayed | 96 originated (4 voters × 2 frames × 12 ballots), 0 relayed, at most 1 for any vote frame | pass |
| the route floods, counted | 575 `electorate_route_floods` | pass |
| dials per voter ≤ min(frames on routes ballots, ⌈T / backoff⌉) + 1 | 2, 2, 2, 2 against a bound of 7; T = 29.8 s, backoff 5 s | pass |

**The send criterion is not met by 48 sends of about 21 700 (0.2 %), within one flood's per-frame variance (±5 sends a
frame); the copy count, which measures the promise directly, passes; the row closes on that evidence** (the user's
decision of 2026-12-16: the miss is recorded, no tolerance added after the fact).

**What the copy count is, and is not.** It pins #1016's gate: `run_gossip_shard` hands a routed, unconnected writer its
copy only when this node originated the frame (`src/agent/tasks.rs`, the `originated` test), so in shipped code the
*relayed* half cannot be non-zero; the count holds that gate by construction. Fail-first: with the rule planted back to
a copy at every routed node (`pinned || routed`), the cell failed with 48 originated copies, 48 relayed and 2 for one
vote frame. It does not measure §8.6's cost promise; that rests on the send comparison above.

**The dial bound** counts only the frames of routes ballots, those whose copy could make the writer redial. Interleaving
halves those redial opportunities against §8.6's setting, where every ballot is a routes ballot.

**The earlier runs were not §8.6's cell, and are recorded as such:**
- **Three failures of the send criterion, on an over-broad fault** (every node's dial to the proposer paused, the
  relays' included): 20 ballots on separate meshes before #1016, 5 756 + 3 pings against 5 519 + 32; the same again,
  8 160 + 4 against 7 068 + 32 (about 255 sends a remote frame against 221, when a relay holding a route also handed a
  copy — the finding behind #1016); after #1016, 80 ballots paired, 32 145 + 2 against 30 018 + 128. Both arms were full
  floods whose reach varied by about 30 sends a frame. With that fault held for 120 ballots, the relays' writers closed
  one by one and no vote reached the proposer after about 30 s (both arms *not measured*, 5 117 and 4 300 frames
  dropped).
- **A "pass as restated" run** (`298d5252`, per-source pause) **had one voter that was never undialable**: the pause
  acts only inside a new connect, and that voter's writer was already connected (its dials 0; 72 copies = 3 voters ×
  2 × 12). Its routes ballots cost 149–156 a remote frame against 214–215: on routes ballots that voter went direct
  (about one send a frame), on no-route ballots it flooded. That explains the gap; with all four undialable the two
  ranges are level (222–231 against 221–230).
- **A run with all four undialable and no precondition** lost votes in both arms (scope 18, routes 16; 101 and 5 286
  frames dropped), every ballot committed: see the open item below.

#### Open, outside this row

- **An undialable proposer whose inbound forwarding is mostly its own voters loses votes at any scope** (*inferred*).
  Seen at `Group` scope with every voter undialable and no precondition: 18 of the remote vote frames never reached it
  (101 frames dropped, 10 on eviction; 2 926 relays out of hop budget), and 16 at `Individual` scope with routes (5 286
  dropped); every ballot still committed. Its relays were its voters, whose writers back off; the flood did not find the
  others within the hop budget. `docs/operations/what-is-proven.md` lists it.
- **g > k, last placed:** unrouted `Individual` paid 4 % more than at scope (5 194 against 5 001, one unpaired pair),
  so §8.2 point 7's *inferred* "never above" is not shown for a low-in-degree electorate larger than `k`.

#### What the numbers decide

- **The row closes on this evidence.** Every cell ran; every measured cell passes its criterion except Undialable's send
  criterion, which missed by 0.2 %, within one flood's variance, while the copy count that measures the promise
  passes. Four scope arms are *not measured*, their loss explained by counted drops.
- In every base cell measured, at both sizes, both placements and both in-flight settings, a routed vote costs about
  one send, plus about one `Ping` per voter and proposer for the run: 4.1–14.4 sends a ballot against 512–4 036 at the
  group's scope. The long run passes by the same margin. TLS passes by a smaller one at g = 7 (74.1), where handshakes
  outlasted phase 1.
- Where routes cannot help, Cap and Restart's window cost no more than the no-route flood; Undialable cost 0.2 % more;
  at g > k and for `Cluster` no route opens.
- **With the switch on, an undialable proposer's votes cost more than at group scope.** In the run of record (all four
  voters undialable) its ballots cost about 21 700 sends, with or without routes, against 12 527 at scope: **about
  1.7×**. In the earlier run (`298d5252`, one voter still dialable) its routes ballots cost 14 824 against 12 938 at
  scope: **about 1.15×** (its no-route ballots 20 648, about 1.6×). "With or without routes" holds only for the run of
  record; in the earlier run the dialable voter went direct on routes ballots. Each scope arm is on a mesh of its own,
  unpaired. This bears on PR 4's default flip: a proposer its
  voters cannot dial pays the flood per vote, more than at group scope (§9 and deprecations §229 disclose it).
- **PR 4 (#1003, the default flip) can rebase on PR 3b.** It did: §9.

---

## 9. Built (PR 4, 2026-12-16): the default on, votes to the proposer only where measured cheaper

### 9.1 The decision, and why

**The maintainer's decision of 2026-12-16** (from #1003's first review): with `consensus_votes_to_proposer` on — now the
default — a voter sends its phase-2 votes `Individual` to the proposer **only where that is measured cheaper**:
- a **`Cluster`** proposal: §8.10's Cluster cell, 4 794.0 sends a ballot against 17 147.6 at the cluster's scope;
- a **`Group(g)`** proposal when **this voter holds a verified electorate for `g`** (`electorate_view(g)` is `Some`)
  **and a route can carry the vote**: the electorate has at most `k` members (`electorate_routes::group_fits`, the
  routes' own size test), or the proposer is already a forwarding target or pinned at this voter
  (`ElectorateRoutes::direct_otherwise`, the routes' own test). There an electorate route, or the direct route that
  already exists, carries the vote (§8, §227): 4.1–14.4 sends a ballot against 512–4 036 at the group's scope in every
  measured base cell (§8.10). The proposer's own listener addresses its vote to itself, which stays local.

**An electorate larger than `k` keeps the group's scope** at a voter with no direct route to its proposer (#1003's
review, round 2): no route opens there, and an unrouted `Individual` vote was not shown cheaper — §8.10's g > k cells
(g = 15, N = 30, k = 10) measured 2 618 sends against 8 003 at scope first placed, but 5 194 against 5 001 (4 % dearer)
last placed ([`what-is-proven.md`, the g > k row](../operations/what-is-proven.md#unrouted-vote-above-group-scope-past-k)).
This also keeps a fleet-wide `consensus_electorate` larger than `k` from flooding its lock votes by default. The
direct-route clause is what keeps a full mesh's electorate of every node (`g = N`, `k = N − 1`) voting `Individual`:
there every member is a forwarding target (§6.1's one send a vote).

A `Group` proposal on a **plain `grp/` roster** keeps the group's scope, as before #874. With the switch off every vote
goes at its proposal's scope, as before #874.

**The reason is §6.4's own precondition.** §6.4 says PR 3 is needed before PR 4 "if no electorate is to pay more
bandwidth than it does today". PR 3 as built (after #1016) opens routes for **verified electorates only**; a plain group,
the common case, gets none, so its `Individual` votes flood. Where they flood they cost more than the group's scope:
§8.10's no-route arm against the scope arm, 946.9 against 525.8 (TLS, g = 3), 2 567.9 against 1 746.5 (TLS, g = 7),
1 483.0 against 1 009.2 (Sparse), and §6.2's 1.2–1.5× at 30 nodes and 2.9–3.2× at 64 for a low-in-degree group. The
precondition holds only where a route can hold, so the default sends `Individual` only there.

**`Groups(gs)`, the cross-group path, goes `Individual` like `Cluster`** (*inferred*, not measured; the lead may
narrow it). A `Groups` frame forwards as `ForwardHint::All` (`mycelium-core/src/ops.rs`), the same full flood as a
`Cluster` frame, so the Cluster cell's comparison is the one that applies. It also keeps the delivery §197 made
possible: a cross-group proposer in none of its groups hears no vote at `Groups` scope
(`a_cross_group_proposal_commits_with_votes_to_the_proposer`).

**What the rule gives up.** A full mesh of a plain group voted `Individual` with the switch on in 2.42.0 and 2.43.0,
at one send a vote instead of `(g − 1)²` (§6.1). It now votes at the group's scope again unless the group is declared
an electorate (`declare_electorate`). An operator who opted in on 2.42.0 or 2.43.0 sees a plain group's votes return to
the group's scope (§229 says so).

### 9.2 Promise Theory

**The voter promises the proposer delivery of its vote by the cheapest channel it can keep**, judged from its own view:
- with a verified electorate in hand, a route it holds (§8.4's promise) — or, while the route cannot be held, the
  flood, with the route's writer handed a copy to redial;
- for a `Cluster` or `Groups` proposal, the `Individual` flood, never above the proposal's own full flood;
- otherwise the proposal's own scope, which every admitted member relays, as before #874.

**The proposer promises nothing new.** It counts a vote however it is addressed (`collect_one_ballot`,
`cross_propose_inner`, §1.2). So the choice is each voter's alone and needs no agreement: a voter whose electorate view
differs from the proposer's (one that has not adopted the electorate yet, or a genesis ballot's voters, who vote before
any member holds it) votes at the group's scope and is counted; a fleet with the switch on and off on different nodes
commits in either direction. No signed byte, frame, wire version or `ConsensusMsg` variant changes.

### 9.3 The change

**One place chooses a vote's scope:** `ConsensusEngine::phase2_vote_scope` (`src/consensus.rs`), called once in
`run_consensus_listener` and used for both forms (`VoteForValue`, `VoteWithLocality`). Enumerated with
`git grep -n 'consensus_kind::VOTE' -- src mycelium-core/src` (outside tests) and `git grep -n 'VoteForValue {\|VoteWithLocality {' src/consensus.rs`:
- `run_consensus_listener`'s accepted-proposal arm: the two phase-2 votes, for every proposal kind (`Propose`,
  `ProposeTerm`, `ProposeIn`, `CarryPropose`). A re-sent proposal re-enters the same arm. **The only phase-2 emit.**
- `answer_prepare` (phase-1 promises), `emit_refusal` (refusals) and `answer_manifest` (carry manifest pages): already
  `Individual(proposer)`, unchanged.
- The proposer's own vote in a certificate (`propose_inner`, `cert`) is signed into the commit, not emitted.
- The `vote_rx`/`page_rx` registrations only receive.

**The flip** is as first built: `GossipConfig::default()` sets `consensus_votes_to_proposer = true`, and the field's own
`#[serde(default)]` is removed, so a file that does not name the key takes the new default (a field-level default fills
a missing key from `bool::default()`). Routes follow the switch (§8.8, decision 1): `warm_electorate_route` reads the same
field, so there is no second default to flip. #1003's review (finding 5) also removed the same attribute from
`consensus_record_acceptance_group`, whose default is not flipped, and added a test that an empty configuration file is
`GossipConfig::default()` field for field.

**Test-only hooks** (`#[cfg(test)]`, `src/consensus.rs`): `TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS` forces the
`Individual` address on a plain group, for the two places the cost harness measures that address on one: PR 1's
full-mesh model (`vote_sends_in_a_full_mesh_are_the_models`, which declares no electorate; seen failing without the hook,
its `Individual` arm's votes at `group`) and §8.10's roster control;
`TEST_NO_ELECTORATE_VIEW_FOR_VOTES` makes one voter's choice read no electorate view, as a voter that has not adopted it.
PR 1/2's tests that send votes `Individual` on a `Group` proposal now declare the group a verified electorate
(`Nodes::declare`), so they run the shipped path; the cost harness's base cells already did.

### 9.4 The degraded cases, stated plainly

- **A proposer its voters cannot dial**, in a verified electorate: no route holds, and every vote floods. §8.10's
  Undialable run of record (N = 30, g = 5, all four voters undialable, 12 ballots): **about 21 700 sends, with or
  without routes, against 12 527 at the group's scope — about 1.7×**, the scope arm unpaired. Every ballot committed.
- **A full route set:** §8.10's Cap cell (cap forced to 2, six proposers a voter): **1 646.3 sends a ballot against
  1 585.2 at the group's scope**, about 4 % more, and below the no-route arm's 2 634.4.
- **A `Cluster` or `Groups` proposal** has no route by design; its `Individual` flood measured below the cluster's.
- **An electorate larger than `k`** opens no route and keeps the group's scope where the voter has no direct route to the
  proposer (§9.1): its unrouted vote measured 2 618 against 8 003 first placed and 5 194 against 5 001 last placed, not
  shown cheaper ([the g > k row](../operations/what-is-proven.md#unrouted-vote-above-group-scope-past-k)).

An operator sees the first two as `electorate_route_floods` rising beside `individual_flood_fallbacks`, and opts the
electorate's members out with `consensus_votes_to_proposer = false` (§229).

### 9.5 The liveness trade (#1003's review, finding 2)

§197 and §2.4 record the trade: at a group's scope the proposer receives a vote from up to `g − 1` relaying members, so
one lost copy costs nothing; over a direct route the vote is one hand-off to one writer, and a full queue loses it
(counted at the sender in `dropped_frames`), so the ballot waits a phase timeout and retries. **Weighed, in part:** in
§8.10 every ballot committed in every arm of every cell — the base cells at N = 30 and 64, TLS, Sparse, the 200-ballot
long run, Cap, Many groups, Restart and Undialable — and a lost copy is counted, not silent. **Not weighed:** how many of
those ballots needed a retry after a phase timeout because a copy was lost; §8.10 counts commits and sends, not retries.
The trade applies only where the vote goes `Individual`, which is now a verified electorate or a `Cluster`/`Groups`
proposal.

### 9.6 Tests

Each seen failing first (2026-12-16):
- `a_plain_group_votes_at_the_groups_scope_with_the_switch_on` (a) and
  `a_group_scope_vote_beside_an_individual_one_is_counted_and_both_commit` (e; it forces one voter's scope with a
  hook, so it tests that the proposer counts both scopes, not the rule, which (a), (b) and the g > k test gate): failed on the PR's previous
  rule, every vote `Individual` with the switch on (planted back in `phase2_vote_scope`): "node 1's votes at node 0:
  [("bound", "individual"), ("legacy", "individual")], want group"; "node 2 (no view): [… "individual" …]".
- `a_default_voter_in_a_verified_electorate_votes_individual_and_warms_a_route` (b, on the default configuration) and
  `a_cluster_ballot_votes_individual_by_default` (c): failed with every proposal's scope kept ("node 2's votes at node 0:
  [("bound", "group"), …]"; "[("bound", "cluster"), …]").
- `an_electorate_larger_than_k_votes_at_the_groups_scope_without_a_direct_route` (round 2; N = 14, k = 8, g = 9):
  failed on the round-1 rule, every verified electorate's vote `Individual`: "node 1's votes at node 0: [("bound",
  "individual"), ("legacy", "individual")], want group". With the direct-route clause planted out,
  `a_third_member_…` (a full mesh, g = 3 > k = 2) failed with its voters' votes at `group`; without the proposer's
  self-address it failed with node 0's own vote admitted at nodes 1 and 2.
- `with_the_switch_off_every_vote_goes_at_the_proposals_scope` (d): failed with the switch check removed ("electorate:
  node 1's votes at node 0: [("bound", "individual"), …], want group").
- `an_empty_configuration_file_is_the_default_configuration` (`mycelium-core`): failed with the field-level
  `#[serde(default)]` put back on `consensus_votes_to_proposer`.
- From the first build of this PR, seen failing with the default still `false`:
  `a_default_node_votes_to_the_proposer_beside_one_that_opts_out`, `the_votes_to_proposer_switch_comes_from_the_environment`,
  `a_file_without_the_votes_to_proposer_key_keeps_the_default_and_a_file_can_opt_out`.

`test_individual_consumers_over_random_partial_meshes` (`src/lib_tests.rs`) pins the switch off, so the proposal-scope
path keeps its partial-mesh gate.

**Not built here:** dropping the legacy vote (option D); a route for a proposer its voters cannot dial; plain-group
routes, which wait for proposals that carry a signed group and freshness (§8.8, decision 2).
