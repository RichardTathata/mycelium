# Phase-2 votes addressed to the proposer: design note

**Status:** **proposed 2026-12-06; the maintainer chose option C on 2026-12-06. PR 1's measurement (#916, merged `4f1ef2c1`) is §6. PR
2, the switch off by default (#938, merged `6b411c1d`), is §7 (2026-12-07); both released in v2.42.0. PR 3's design
(electorate routes) is proposed in §8 (2026-12-15), not built; the maintainer decided it lands before PR 4 (the default
flip, draft #1003), which is not merged.** Issue #874. By default votes stay at the proposal's scope; with
`consensus_votes_to_proposer` on they go to the proposer. Line numbers in §1–§6 are from `origin/main` at `92bc6898`;
§7 gives PR 2's own; §8's are at `d93b1d08`. Each fact is marked *code* (read in the tree), *measured* (run here) or *inferred* (reasoned, not run).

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
| **3. Routes (E)** | Only if PR 1 shows partial-mesh cost above `Group`: electorate route pinning, its own design paragraph and decision. *2026-12-15: PR 1 showed it (§6.4); the design is §8, proposed: a voter routes to the proposers it hears, while the switch is on, used only while connected, bounded by `k`; split 3a (mechanism) and 3b (measurement)* | after 1, beside or after 2; before 4 (maintainer, 2026-12-15) | its own number if it changes behaviour: **§226** proposed |
| **4. Default on** | v2.44.0 (moved from 2.43.0 at that release's cut: a consensus default changes in its own reviewed PR, not in a release cut): the default flips. §197 is amended to say so (or a new number, at the release's choice). The switch stays until 3.0.0's ledger | one MINOR after 2 | §197 updated |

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

§2.3's `(g − 1)²` holds exactly. **One correction to §2.1 and §2.3:** a ballot has `g` voters, not `g − 1`. The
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
in a run's 30), so the `2g` figure is the run's, not `2(g − 1)`. Votes from one ballot can arrive while the next ballot's proposal is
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

## 8. PR 3: electorate routes (design, proposed 2026-12-15)

Line numbers in this section are from `origin/main` at `d93b1d08`. The maintainer decided that PR 3 lands before PR 4
flips the default (PR 4 is held as draft #1003). Nothing here is built.

### 8.1 What a route is today (*code*)

- **A direct route is a set lookup in the shard, not a connection.** For an `Individual(t)` frame the shard sends to
  `t` alone when `targets.contains(t) || pinned_peers.contains(t)` (`src/agent/tasks.rs:481`), and otherwise floods to
  every forwarding target (`:496`–`:505`). `targets` is the health monitor's bounded active set (`:421`–`:431`).
  `pinned_peers` is the papaya set behind `connect_peer` / `disconnect_peer` (`src/agent/topology.rs:62`–`:97`).
- **A pinned peer is never a forwarding target.** The shard reads `pinned_peers` only in the `Individual` arm, for the
  frame's own target. A pin carries only `Individual` frames addressed to that peer. It never carries `Cluster`,
  `Group` or `Groups` traffic, and relays never fan out to it.
- **Writers are outbound only, and lazy.** A writer dials on its first frame (`connect_peer` warms one with a `Ping`)
  and idle-closes after `writer_idle_timeout_secs` (30 s by default). The receive side, `handle_connection`
  (`mycelium-core/src/connection.rs:403`), only reads: no frame goes back over an inbound connection.
- **A pin replaces the flood; it does not add to it.** A pinned target gets one `send_to_peer!`. A writer in its
  reconnect backoff drops what it takes (`mycelium-core/src/writer.rs:465`–`:469`), and nothing floods the frame
  instead. SWIM's `BecameDead` evicts the writer (`mycelium-core/src/swim.rs:353`–`:359`) but leaves the pin. So does the
  health monitor's `evict_links`, at the de-pin, the shuffle, the reconcile trim and the staleness check
  (`src/agent/tasks.rs:1056`, `:1078`, `:1207`, `:1289`). The next frame respawns the writer, which dials again.
- **What a node knows about an electorate.** For an electorate group, `ElectorateDecl::members`, frozen at genesis and
  adopted only with a verified certificate (`src/agent/electorate.rs:110`; `electorate_view`, `src/consensus.rs:2329`).
  For a plain group, the roster under `grp/{g}/`, which any admitted member can write (`group_members_ctx`,
  `mycelium-core/src/ops.rs:949`; the shard's own cache, `src/agent/tasks.rs:514`–`:534`). For a `Cluster` proposal,
  every known peer. A `Groups(gs)` proposal forwards as `ForwardHint::All` (`mycelium-core/src/ops.rs:486`), so its
  proposer may sit outside every group.
- **The connection bounds.** `max_connections` (1 024) caps inbound connections. `max_active_connections` caps the
  active set `k` (`resolved_fanout`, `mycelium-core/src/config.rs:1233`). Pins and the control lane sit outside `k`.

### 8.2 The mechanism (proposed)

**Only the voter needs a route, and only to a proposer it has heard.** A phase-2 vote travels from voter to proposer.
The cost in §6.2 is the flood of that one hop. §4's option E said "each member `connect_peer`s the others". That holds
`g − 1` routes per member per group, most of them to members that never propose. PR 3 narrows it: a voter opens a
route to a proposer when it admits that proposer's proposal. In a group with one steady leader, that is one route per
member. With rotating proposers, as in the §6 harness, it is at most `g − 1`.

1. **The route set.** A new papaya set on the node, `electorate_routes: papaya::HashMap<NodeId, ()>`, beside
   `pinned_peers`. It is separate so that it never adds or removes an embedder's `connect_peer` pin.
2. **When a route opens: lazily, at the first proposal heard.** In `run_consensus_listener` (`src/consensus.rs:5659`),
   once a `PREPARE*` or `PROPOSE*` is admitted (after `electorate_admits` and, under `[tls]`, `signer_authorized`),
   the listener calls `warm_route(proposer)` when all of the following hold:
   - `consensus_votes_to_proposer` is on, on this node. Routes follow the switch (§8.5, Q1).
   - the proposal's scope is `Group(g)`. `Cluster` and `Groups` open no route (§8.2, point 6).
   - the proposer is a member: in `ElectorateDecl::members` when `g` has an electorate, otherwise in the `grp/{g}/`
     roster;
   - the proposer is in `peers`, the node's live membership. So a forged `proposer` field, possible without `[tls]`,
     cannot make members dial an address outside the membership;
   - the set holds fewer than the cap (point 4), or already holds the proposer.

   `warm_route` inserts the proposer and, when its data writer is not connected, does what `connect_peer` does: it
   calls `get_or_spawn_writer` and sends a `Ping`. When the writer is connected it does nothing, so the per-proposal
   cost is two papaya lookups. The phase-1 promise sent at that moment still floods. The writer dials during the
   proposer's phase 1, so votes a round trip later find it connected (*inferred*; §8.5 measures it).
3. **When a route is used: only while its writer is connected.** The shard's test becomes
   `targets.contains(t) || pinned_peers.contains(t) || (electorate_routes.contains(t) && connected(t))`, where
   `connected(t)` reads `WriterEntry::connected` in `peer_writers` (`mycelium-core/src/writer.rs:834`). An electorate
   route that is dialling, backing off or gone is not a route: the frame floods exactly as today. This is the rule
   `rpc::call_framed` already uses (#864, `ops::emit_request`): a connected writer, otherwise the shared path. The
   `connect_peer` pin keeps its own semantics (§8.7, Q3).
4. **The bound.** At most `cap` entries, where `cap` is the node's resolved fan-out `k`. That already honours
   `max_active_connections`, so a node's outbound connections stay at or below `2k`: `k` forwarding targets plus at most
   `k` routes. A proposal that would exceed the cap opens no route, and its votes flood. A proposer's added inbound
   connections are at most the number of members that admitted its proposals, so at most `Σ (g_i − 1)` over the groups
   it proposes in. That does not grow with `N`.
5. **When a route is released.**
   - **Idle.** At each health tick the monitor removes every entry with no live writer, beside
     `reap_finished_writers` (`mycelium-core/src/writer.rs:1045`). The writer's own idle timeout (30 s with no frame) is
     the route's lifetime. Steady consensus keeps it open, and an idle group closes it.
   - **Leaving a group.** `leave_group` clears the whole set. Routes for groups still held reopen at their next
     proposal. That is simpler than per-group bookkeeping, and the cost is one flooded ballot.
   - **Death and removal.** SWIM's `BecameDead`, the staleness check and a C5 removal evict the writer, so the route
     stops being used at once (point 3), and the next tick removes it.
   - **The shuffle.** When a route's peer also rotates out of the active set, `evict_links` closes the shared writer.
     The route floods until the next proposal re-warms it (*inferred*). PR 3 does not change `evict_links`: its four
     sites are gated (`control_lane_tests.rs:474`–`:476`), and the cost is one flooded ballot. If the measurement shows
     it matters, skipping writer eviction for a routed peer is the follow-up.
6. **The cluster electorate (`N` members) gets no routes.** Pinning `N − 1` peers on every node is the `O(N)` fan-in
   that the de-pin exists to prevent (§8.3). It is not needed: §2.3's `(N − k)·k` for an `Individual` flood is never
   above a `Cluster` flood's `N·k` (*inferred*; §6 measured only `group_propose`, so PR 3's harness adds a
   `cluster_propose` arm, §8.5). The fleet's exclusive default electorate (`consensus_electorate`) is a group, so it
   gets routes. A `Groups(gs)` proposal forwards as `All`, so its baseline is the cluster flood too. No route.
7. **SWIM, peer exchange and the random-target refresh are untouched.** Routes never enter `targets`. The active set,
   the de-pin, the keepers (#917), the shuffle and the group-aware forward of `Group` frames are unchanged. The
   `select` RNG stream draws nothing new. The warm-up `Ping` carries `known_peers: []`, as `connect_peer`'s does, so it
   adds nothing to peer exchange. SWIM is UDP and never reads writers.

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
- **The fan-in is bounded by electorate size, not by `N`.** A peer gains a route only from members of a group it
  proposes in, so at most `Σ (g_i − 1)`. A shared seed that is also an electorate member gains at most `g − 1`. No route
  exists for a `Cluster` proposal, which is the one case where the fan-in would be `N − 1` (§8.2, point 6).
- **It is general signalling's opposite case.** `connect_peer`'s doc names the exception: "Any RPC-heavy relationship
  toward a specific peer should pin it". A ballot is one, from each voter to its proposer. Votes, promises and refusals
  all go `Individual` to it.
- **It does not lower anyone's in-degree.** Routes only add direct edges. The #917 keepers and the active set are
  unchanged.

### 8.4 Promise Theory

**What the voter V promises (to the proposer P, about itself).** "Once I admit your proposal, I will try to hold a
direct connection to you. I will send you my votes, promises and refusals over it while I hold it, and by the flood
while I do not." Each part is V's own act: its dial, its choice of path, its send. V cannot promise that P accepts the
connection. P's `max_connections`, a TLS handshake, a firewall between them, or P's death can each refuse it. V cannot
promise the connection stays up either.

**What the proposer P promises.** Nothing new. P already promises to count a vote however it arrives (§1.2). It keeps
its general promise to serve inbound connections up to its own caps. That promise is not made to V and does not change.
P does not promise to dial anyone. A proposer-side dial would not help: inbound connections are read-only (§8.1), so
V's votes cannot use a connection P opened.

**What relays promise.** Only their own forwarding rule, unchanged. A relay that holds a connected route to the
target sends to it directly, as it would for a forwarding target.

**When the route cannot be held.** Then it is not used. A route is a route only while its writer is connected (§8.2,
point 3). Otherwise the frame takes the flood fallback: **the unconditional floor stays where it is**, every forwarding
target, every relay applying the same rule. A route that breaks between the shard's check and the writer's send loses
that copy. Any direct send today has the same exposure: a forwarding target's writer in backoff drops too. The ballot's
retry after its phase timeout recovers it. That is the liveness trade already recorded in §2.4: one copy over a direct
route against `g − 1` copies at `Group` scope. Safety is untouched: no route decides what a vote says or who counts it.

**Nobody promises "the electorate is meshed".** It is a collective outcome that no agent can promise for another.
Each node can only assess its own part, so PR 3 gives it two readings: `electorate_routes` (a gauge, the set's size)
and `electorate_route_floods` (a counter: `Individual` frames to a peer in the set that were flooded because its writer
was not connected). A sustained rise in the second, beside `individual_flood_fallbacks`, says the routes are not
holding.

### 8.5 Alternatives considered

| | What | Why not, or why |
|---|---|---|
| **E1, eager at join** | Each member pins every other member when it joins the group or adopts the electorate, and keeps them warm | `g − 1` connections per member per group, held whether or not anyone proposes, and a keepalive to stop the 30 s idle close. Promises would go direct too, but the cost lasts as long as the membership, not as long as the consensus traffic. That is the "general signalling" pin `connect_peer`'s doc warns against |
| **E2, the proposer dials the electorate for the ballot** | P opens writers to the voters at phase 1 and drops them at commit | Does not help: a voter's vote needs *the voter's* outbound writer. Inbound connections carry nothing back (`handle_connection` only reads, *code*). Using them would be a transport change |
| **E3, a route only while the switch is on** | Routes follow `consensus_votes_to_proposer` | **Adopted** as the trigger condition (§8.2, point 2). It keeps PR 3 inert where votes still go at the proposal's scope, and PR 4's flip turns both on together. The cost is that promises and refusals, already `Individual`, gain routes only where votes do (Q1) |
| **E4, lazy at the first `individual_flood_fallbacks` hit** | The shard opens a route when a frame floods for lack of one | Puts a Layer III fact (this target is my electorate's proposer) into the Layer II shard, or opens routes for any `Individual` target, which is unbounded. It also floods the first vote of every idle period, where §8.2 floods only the first promise. Rejected |
| **E5, any connected writer is a direct route** | The shard's test becomes "the target has a connected data writer", for every `Individual` frame | Simple and bounded: no set, no cap, and it gives every `Individual` frame the route #864 gives an RPC request. But it changes the route of every RPC reply, mailbox frame and promise in the fleet, not only consensus, and a design for votes should not make that change. Worth its own question (Q4) |
| **E6, bias the active set toward group members** | `reconcile` prefers members of this node's groups | Changes the forwarding set of every frame, skews in-degree toward members (the §6.2 problem, made deliberate), and breaks the uniform sample the shuffle maintains. Rejected |

**Recommendation: §8.2.** A voter warms a route to a proposer whose `Group` proposal it admits, while
`consensus_votes_to_proposer` is on. The route is used only while its writer is connected, bounded by `k`, and released
with the writer. `Cluster` and `Groups` proposals get no route.

### 8.6 The measurement that proves it

**Extend §6's harness** (`src/consensus_vote_cost_tests.rs`, `measure`, `:311`). The `Individual` arm then runs with
routes, which it does whenever the switch is on. Add a third arm, `Individual` with routes disabled through a test-only
hook, so the table keeps §6.2's baseline beside the new figure.

- **`vote_sends_with_electorate_routes_are_at_or_below_group_scope`** (`#[ignore]`d, listed in
  `scripts/test-coverage-exceptions.txt` beside `measure_vote_cost_in_a_partial_mesh`; run by hand at
  `MYCELIUM_VOTE_COST_N` = 30 and 64). **Pass criterion:** in every cell (N ∈ {30, 64}; g ∈ {3, 5, 7}; electorate first
  or last placed; one ballot and `g` ballots in flight), the phase-2 vote sends per ballot under `Individual` with
  routes are **at or below** the `Group` arm's in that cell, counted over the whole run, first ballots and warm-ups
  included. Also: admissions stay `2(g − 1)`, and every ballot commits. Reported, not asserted: `electorate_route_floods`,
  `individual_flood_fallbacks`, the warm-up `Ping`s, and the connections opened (`cached_connections` before and
  after). The expectation is about `2(g − 1)` sends per ballot plus the first ballot to each proposer, against
  540–4 606 under `Group` (*inferred*). The margin is large enough that §6.2's unpaired-mesh limit does not decide the
  verdict.
- **The `Cluster` arm**, same test, N = 30: `cluster_propose` sends per ballot under `Individual` (no routes) at or below
  `Cluster` scope. That turns §2.3's "never worse for a cluster proposal" from *inferred* to *measured*.
- **In CI** (not ignored), each seen failing first:
  - `a_vote_over_an_electorate_route_is_one_send_in_a_partial_mesh`: N = 14, `k` = 8, a low-in-degree electorate of 3.
    After the first ballot, every remote vote frame costs exactly one send. Planted: the shard's route test removed,
    so the frame floods.
  - `a_vote_floods_when_its_route_is_not_connected`: a test hook holds the voter's writer to the proposer unconnected.
    The vote floods, `electorate_route_floods` counts it, and the ballot commits. Planted: the `connected` check
    removed, so the vote is lost in the writer and the ballot times out.
  - `routes_are_bounded_by_k_and_open_only_to_admitted_members`: a proposer outside the roster, outside `peers`, or
    beyond the cap opens no route. A `Cluster` or `Groups` proposal opens none.
  - `routes_are_released_with_their_writer_and_on_leave_group`.
  - `the_votes_to_proposer_switch_off_opens_no_route`.

### 8.7 Effects

- **Surface.** No new switch: routes follow `consensus_votes_to_proposer` (off by default today, on when PR 4 flips
  it). No new configuration field; the cap is the resolved `k`. New readings: `SystemStats::electorate_routes`
  and `electorate_route_floods`, the same in `GET /stats`, and the metrics `gossip_electorate_routes` (gauge) and
  `gossip_electorate_route_floods_total`. A `SystemStats` literal is a source break, as in 2.42.0.
- **Deprecation §226.** With the switch on, a node opens up to `k` outbound connections to proposers of its groups,
  outside `max_active_connections`. A proposer receives up to `Σ (g_i − 1)` more inbound connections, which counts
  against `max_connections` and `max_connections_per_source`. `individual_flood_fallbacks` falls for consensus traffic.
  `tuning.md`'s reading of that counter and §197's "what you may notice" are amended. With the switch off, nothing
  changes. PR 4's §197 amendment then states that routes come with the default.
- **Wire.** Unchanged. The warm-up is the existing `Ping`. No frame, no `ConsensusMsg` variant, no `WIRE_VERSION`. Mixed
  fleets: a route is a sender-side choice, so an old relay or proposer sees only a direct frame, as from any forwarding
  target.
- **The acceptor model.** Unchanged, and no pin moves. Routing sits below the model's network, which may deliver, delay
  or lose any message (§2.7). The acceptor-model page's reviewer question ("does `mycelium-model` still describe
  this?") has the answer yes: the model has no notion of route.
- **Locks.** None added: `electorate_routes` is papaya, as `pinned_peers` is, so the lock-order table gains no row.
  Papaya rules: insert and remove only, no `compute`. A stale read in the shard picks direct or flood, and both deliver
  (§8.4).
- **Simulation seams and replay.** No new clock, RNG or filesystem call. `scripts/sim-seams-baseline.txt` is
  unchanged. A recording made before PR 3 with the switch on diverges at the first warm-up's writer event. D14 detects
  that, as with PR 2 (§2.8).
- **Owner-signed records.** A route decides no authority: it only picks a path for frames that also arrive by the
  flood. A forged `grp/` roster entry can cost at most a bounded, counted connection to a node already in `peers`. That
  is availability soft state, outside the rule, and §8.2 bounds it.
- **Pages, under rule 5.** `docs/features/consensus-electorates.md` and `signal-mesh.md` (the "pin routes
  (`connect_peer`) before turning it on" advice is replaced), the configuration row for the switch,
  `runtime-invariants.md` § *Individual-scope routing* (a third kind of direct route, not a carve-out), `tuning.md`,
  `metrics.md`, and this note's §8 restated as built.

### 8.8 Size, PR split, and open questions

**Size** (*inferred*): about 250 lines of engine code (the set and its context plumbing, `warm_route` in the listener,
the shard's test, the tick's release, two counters), about 500 lines of tests, and the docs above. That is more than 15
files, so two PRs:
- **PR 3a, the mechanism:** the set, the trigger, the shard rule, release, the counters, the five CI tests, §226 and
  the pages.
- **PR 3b, the evidence:** the harness extension and the `Cluster` arm, run at N = 30 and 64, with results in this note
  (§8 *measured*). It closes the row. PR 4 (#1003) rebases on 3b.

**Open questions for the maintainer.**
1. **Routes follow the switch, or their own switch?** Following it keeps one knob and makes PR 4 flip both. A separate
   `consensus_electorate_routes` would let promises and refusals use routes with votes still at `Group`, and let an
   operator refuse the extra connections while keeping `Individual` votes.
2. **The cap.** The resolved `k` (at most doubling outbound connections), or a fixed number, or a field?
3. **`connect_peer`'s pin drops a frame when its writer is down (§8.1).** Should the same "connected, otherwise flood"
   rule apply to an embedder's pin? It would restore the floor, for example for a tuple-space secondary whose primary is
   unreachable directly but reachable by relays. It also changes a public verb's behaviour, so it needs its own PR and
   its own § number.
4. **E5.** Is "any connected writer is a direct route" wanted later, for every `Individual` frame?
5. **Warm at the proposal, or at join?** §8.2 accepts one flooded promise round per idle period. E1 would remove it
   for a group whose ballots are rare but latency-bound.
6. **The `Cluster` arm.** Measure it in PR 3b as proposed, or leave §2.3's inference standing?

### 8.9 Against §4, §6.4 and the feature page

- **§6.4 and `consensus-electorates.md` say a mesh whose electorates are pinned through `connect_peer` can turn the
  switch on "with no bandwidth cost".** That is true of sends. But a pin replaces the flood (§8.1, *code*): while the
  pinned writer backs off, or when the voter cannot dial the proposer although relays can reach it, the vote is dropped
  in the writer and the ballot retries. Nothing floods it. §197 and the page should say so until Q3 is answered.
- **§4's option E says "each member `connect_peer`s the others … (bounded by `g`)".** Only voter-to-proposer routes
  carry votes, so §8 narrows E to the proposers a voter hears. E also says "electorate", but a group without an
  electorate (a `grp/` roster) pays the same partial-mesh cost. §8 covers both.
- **§2.3's "never worse for a cluster proposal" is not measured.** §6 ran only `group_propose`. §8.6 adds the arm.
- **A pin keeps a route, not a connection.** The de-pin, the shuffle, the reconcile trim and the staleness check close a
  pinned peer's writer when it leaves the active set (§8.1). The pin stands and the next frame redials.
  `runtime-invariants.md`'s "keeps a direct route" is right. Its "actively warms" holds only until the peer next
  leaves the active set.
