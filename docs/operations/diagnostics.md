# Diagnosing a coordinator-free fleet (Legible Emergence)

A Mycelium cluster has no control plane, so there is no central place that "knows" the fleet is
unhealthy. Instead **every node computes the diagnosis itself**, from the gossiped KV it already
holds — no collector, no daemon. Kill any node and you lose nothing; ask any surviving node and it
answers. This is the operator surface for that.

Three verbs, three endpoints (all scope `fleet:read`; `localize` + `diagnose` are also in-process —
`explain` is gateway-only by design, see below):

| Verb | "…" | Endpoint | API |
|---|---|---|---|
| **localize** | *what* is off, and *where* | `GET /gateway/fleet` | `agent.fleet_snapshot()` |
| **guarantees** | which guarantees this node enforces, and why not the rest | `GET /gateway/guarantees` | `agent.guarantee_report()` |
| **explain** | the *sequence* that produced it | `GET /gateway/explain?since=` | *(cross-node event ring)* |
| **diagnose** | *why*, and what to do | `GET /gateway/diagnose` | `agent.fleet_diagnosis()` |

> **`explain` is gateway-scoped by design.** `localize` and `diagnose` are pure node-local reads,
> exposed in-process as `agent.fleet_snapshot()` / `agent.fleet_diagnosis()`. `explain` is
> different: it is a **best-effort cross-node fan-out** (a bounded `sys.explain` RPC to peers) that
> stitches the causal event sequence together fleet-wide, so it lives at the gateway
> (`GET /gateway/explain?since=`) rather than as an in-process call — the temporal fan-out is an
> HTTP-scoped operation, not a local read. In-process you have a node's *own* event ring (the local
> slice); the cross-node stitch is the endpoint's job.

Start with **diagnose**. It runs a rule engine over the snapshot and returns a plain-English,
most-severe-first list of findings — the artifact an on-call engineer who did not build the system
can act on:

```json
{ "observer": "10.0.0.7:9000",
  "summary": "1 condition(s) detected (1 warning).",
  "findings": [
    { "pathology": "governed_group_conflict", "severity": "Warning",
      "cause": "Group 'rush-pool': live membership 4 is outside the governor's band [1, 2] (steady, not flapping). Action: reconcile the governor intent with the actual pool size." }
  ],
  "caveat": null }
```

## Before you start: `mycelium doctor`

`mycelium doctor [config.toml] [--units <dir>] [--format text|json]` says what `start()` would say, before any node
runs: the configuration loaded as the binary loads it (the file, then `GOSSIP_*` overrides), `validate()`, the same
preflight chain `start()` runs (the tables this build cannot enforce, the OIDC issuer against the egress list, the
credential bindings, an audit sink without `[tls]`, the gateway's exposure), the guarantee report, and the profile
check — in `start()`'s words, because it is `start()`'s code (`src/agent/lifecycle.rs` `preflight`, `profile_check`).
It binds no port, creates no directory and attaches nothing (an embedder's program runs the same doctor over its own
attachments with `mycelium::doctor::run_attached`, below). Exit 0 means `start()` would start (and, with `--units`,
`wire-check` found no error); 1 means it would refuse, naming the stage and the field; 2 is a usage error, or a file
`wire-check` could not read. `--format json` prints one document on stdout (schema `mycelium.doctor/1`; the log lines
go to stderr) and is refused together with `--units`, whose `wire-check` has its own `--format json`. Its `attached`
field says whether the node was built with an embedder's code attachments (`run_attached`) — always `false` from this
command.

It also prints the **effective configuration**: every field with its source — `default`, `file` or `env` — so a value
that came from an environment override is seen as such. The source is the layer that set the field, not the layer
whose value differs: a key written in the file is `file` even at its default value, and a field a set `GOSSIP_*`
variable overrides is `env` even when the value equals the file's or the default (engineering review ER46). An option
given without its value (`--units`, `--format`, `--library`, `--schemas` last on the line, or followed by another
option) is a usage error, exit 2, naming it. A secret (`gateway_auth_token`, a `token` in either table)
prints as `set` or `unset`, never as its value, in the text and the JSON form.

What it cannot see, stated: an attachment made in code (an evaluator, an evidence journal, an audit sink) — it reads
what the `mycelium` binary reads, which attaches none. An embedder that attaches them runs
`mycelium::doctor::run_attached(path, attach)` with the function its program runs before `start()`: the same load,
preflight, report and profile check, over the node as that program builds it, never started — but the attaching
function runs as written, so a journal it opens is opened, and a doctor run beside the running node is refused by the
journal's owner lock (the two-domain scaffold's `doctor` is this, and reads stopped nodes); or it reads its own
`guarantee_report()` after attaching. Two journals `start()` would refuse are checked and
their refusal named in its words: the audit head journal (`{base_path}/{node}/audit/head.journal`, with `[tls]` and
`[persistence]`, in a `compliance` build) is only read; `[authority]`'s epochs journal is read and checked for
writing (an existing file opened for append, or a probe file created and removed). Run `doctor` as the node's user, or
a permission error reads as a refusal `start()` would not make. Also
unseen: other unreadable persisted state (the WAL and snapshot), which only opening the directory finds, so that
refusal stays with `start()` (R7). The persistence directory is reported as found — absent, present, read-only by its mode bits (not an
access check) — and never created.
Feature page: [`docs/features/doctor.md`](../features/doctor.md).

`doctor` reads the file and then the `GOSSIP_*` environment, as the node does; it takes none of the node's start
flags (`-p`, `--host`, `--peers`), so a node started with them runs a configuration that differs from the one
`doctor` printed by those fields.

## Before the fleet carries anything: `mycelium test --faults`

`mycelium test --faults [<class>,…] <units-dir> [--config <node.toml>] [--against <units-dir>] [--format text|json]`
builds a fleet of in-process nodes from a declaration directory and a configuration — one node per unit file, three
at least — and runs the fault classes the repository already proves against *that* fleet (`src/faults.rs`,
adopter-surface X6):

| Class | What it does to the fleet | What must hold |
|---|---|---|
| `revoke` | one node rotates its identity on compromise; a holder of the old key sends a signed write, offers the old certificate at a peer's handshake and publishes a sealed identity record chained through the old key; the declaration's first `[[mandate]]` is granted, then revoked by a checkpoint | the write refused, the handshake refused naming the revocation, no key merged; the mandate established, then not established |
| `restart` | a write requiring sync on every node; every node stopped and restarted over its own directory; a record that does not decode appended to one WAL | rung 2 on every receipt; every write replayed; the start refused by name (or the files moved aside under `on_unreadable = "quarantine"`) |
| `partition` | the node offering something — a member of a governed group where there is one — has its runtime dropped (no departure, sockets closed); later it comes back under the same identity | evicted from every survivor's membership; its offers gone after 3 × `ttl_secs`; each declared `[[group]]`, governed to a band of one, re-filled by an eligible survivor (a survivor's own join decision after the cut); back, a peer again with its offers resolving |
| `replay` | each unit's node, alone, recorded under the kernel then replayed with the clock paused (the schedule between nodes is outside the seams, inventory §3.1.1) | the recording consumed to its end, the decisions identical; else the first divergence, where the seam raised it. **The `sim` build only** (`cargo build --bin mycelium --features cli,sim`); any other reads `not_in_build` naming `sim` |
| `policy-diff` | the declaration's call set decided under its `[[rule]]`s and recorded under one correlation id; each record re-decided under `--against`'s `[[rule]]`s; records from `--decisions` journals re-decided from what they carry | no call the declared revision refused is permitted by the proposed one; a record a proposed rule reads values for, which no evidence record carries, is *unattributable* |
| `recovery` | three nodes, each with a reconciler, an evidence journal and the evaluator, send to one mock destination in the process that loses an answer; the node that lost it is restarted over its WAL, and a second node goes dark | the record is found `unknown`; a retry without a probe is refused; the probe finds it done and the destination holds one effect; the closure says INCOMPLETE while a journal is withheld, then holds every dependent and no independent; each member is recovered by its class as a new record. Needs `[persistence]` and a `gateway` + `tls` build ([selective recovery](../features/selective-recovery.md)) |
| `grant` | the declaration's first `[[rule]]` with `requires_grant = true`, driven on the agent's node with an evaluator built from the declared rules; the node stopped before it reads an answer and restarted over its WAL | a plain transition and silence refuse; a principal no rule names is refused the issue; the declared issuer's grant admits the call once; after the restart the request and the grant replay and the agent does not ask twice. Needs `[tls]`, `[persistence]`, a `compliance` build and a rule admitting someone to `grant.issue`, else `not_applicable` naming which ([grants](../features/grants.md)) |

Every class lists the guarantee and rule ids it exercised, each with its resolution on the fleet's node, and the
ones it could not exercise and why, in the guarantee report's words (`enforced`, `not_configured`, `not_in_build`,
`not_applicable`, `not_verifiable_here`). A class that cannot run here says so and fails the run only when it was asked
for by name. Exit 0 when every class that ran passed; 1 when a check did not hold, a named class could not run, a
class's fleet could not be built or started (`refused`, with the node's own words, asked or not), or `wire-check`
refused the declaration (its findings printed first, the same words); 2 on a usage error or a file that does not
load.

What the fleet is, stated: the configuration's nodes with loopback addresses and free ports, persistence and TLS
material under a temporary directory the run removes (nothing of the adopter's is written), no gateway port, every node
bootstrapping to every other, a one-second health check and governor cooldown, and **the declared profile not
applied** — the fleet runs under `dev` and the report names the profile declared: a profile needs a gateway and code
attachments the fleet has not, and `mycelium doctor` is what checks a profile. `--config` replaces the environment
(`GOSSIP_*`), as `-c` does. `--keep` leaves the run's directory (its journals and persistence) in place and the
report names it; `--decisions <evidence.log>` hands `policy-diff` records written elsewhere. **It runs no
activation**: a `[[activation]]` is counted and reported `not_applicable`. An attachment made in code is not in its view, as it is not
in `doctor`'s. The scaffold's own configuration has no `[persistence]`, so `restart`, `recovery` and `grant` read `not_configured` against it (and `grant` without `[tls]` too)
until one is added; CI runs the classes against the scaffold with one.
Feature page: [`docs/features/test-faults.md`](../features/test-faults.md).

## Read the `caveat` first (RT1/RT2)

A diagnosis is **one node's best-effort estimate, not fleet ground truth**. The `caveat` field is
that node telling you its own view is partial:

- `partial view — heard 2 of 5 peers …` — the observer is only hearing part of the fleet (it may be
  the partitioned one). Pathologies on the unheard nodes are invisible from here. **Cross-check by
  asking another node.** At convergence, independent nodes produce the *same findings* while each
  keeps its own caveat.
- `this observer is itself opaque/shedding …` — the observer is overloaded, so its own inputs may be
  degraded.

A clean diagnosis from a blind node is **not** a healthy fleet. When a caveat is present, treat the
findings as a floor, not a complete picture.

## The pathologies — how to read each, and what to do

Each detector is a node-local scan of gossiped KV (taxonomy tier (b)); the `/metrics` gauge is the
alertable scalar, the snapshot field is the relational detail, and the diagnosis is the action.

### Governed-group conflict / thrash (the #56 pattern)

- **Means:** a group's live membership is outside the governor's `[min, max]` band. Escalates to
  **thrash** (Critical) when membership is *also* flapping — the governor caps the group while
  auto-join keeps re-adding nodes, so the count oscillates with no steady state.
- **Read:** gauge `mycelium_emergent_governed_group_conflicts` (> 0) and
  `mycelium_emergent_membership_flaps` (> 0 ⇒ thrash); snapshot `governed_groups[]` (`min`/`max` vs
  `observed`, and `flaps`, the group's own flapping pairs); `explain` shows the onset event naming the group and band.
  The diagnosis escalates a group on its own `flaps` (ER31); the two gauges are fleet-wide, so the alert pair below
  can match one group's conflict with another's flapping — read `governed_groups[].flaps` before acting.
- **Do:** align the governor intent with the intended size, or pause auto-join for that group. A
  *steady* conflict (no flap) is usually a stale intent — reconcile it.

### Fleet-opacity storm

- **Means:** a large fraction of nodes are opaque (overloaded / shedding load), so work pools onto
  the nodes that remain. **≥ 34 %** is a storm (Critical); anything above 0 is worth watching.
- **Read:** gauge `mycelium_emergent_opaque_node_pct`; the diagnosis names the **throttle graph**
  edges (`sender→observer @ N fps`) as the likely *reason* the nodes are shedding.
- **Do:** add capacity, or raise the rate limits that are shedding. The named throttle edges tell
  you *which* senders are being rate-limited.

### Capability-coverage gap

- **Means:** a demand (`req/…`) has no fresh provider visible. Consumers of that capability will
  stall. **NB:** "not visible *from here*" — a partitioned provider looks identical to a crashed one
  (this is why the detector is hysteresis-confirmed past a provider's refresh window).
- **Read:** gauge `mycelium_emergent_capability_coverage_gaps`; snapshot `capability_coverage_gaps[]`.
- **Do:** check whether the providers crashed or were never deployed; (re-)advertise the capability.
  If the observer's `caveat` shows a partial view, confirm from a node that *should* hear the
  provider before concluding it is gone.

### A coordinator by accretion (P10)

- **Means:** one node holds most of the fleet's **single-writer roles** — tuple-space primaries,
  blackboard primaries, wiki curators. Nothing is failing, and **that is the point**: this reads as
  healthy on every other detector (no churn for the flap detector, no gap for the coverage
  detector), so it is invisible until the node goes away and takes every one of those roles with it.
- **Read:** gauge `mycelium_emergent_role_concentration_pct`; snapshot `role_concentration`
  (`node`, `roles_held`, `roles_total`, `holders`, `share_percent`). The gauge is published
  **whether or not it trips** — watch it move rather than waiting for the alert.
- **Do:** first, check the fleet is electing under the **rendezvous** rule. Rings elect through
  `mycelium::election`, and the rule is negotiated from the candidate set — **one node too old to
  advertise `election_rule` pins the whole ring to `lowest id wins`**, which concentrates by
  construction. Finish the upgrade and the rings spread themselves. Second, ask whether every node
  needs to be a candidate for every ring: a node that does not run a companion is not a candidate
  for it, and deliberate asymmetry is a legitimate answer.
- **Do not** read a *low* reading as safety on a small fleet: three rings over three nodes leave a
  ~78% chance somebody holds two even when everything is working as designed. The rule spreads,
  it does not bound — which is why this gauge exists at all.
- **Partition caveat:** a node that has lost sight of its peers sees only its own roles, which is
  this pathology's exact shape. The detector withholds the reading below two visible holders for
  that reason, so a `0` from a node with a degraded `view_confidence` means *cannot say*, not *no
  concentration*.

### Stale bridged advert (provider shows live but is dead)

- **Means:** the *inverse* of a coverage gap — a `cap/…` advert stays fresh though its real provider
  (a gateway-bridge client: a Python/TS worker behind `POST /gateway/capability/advertise`) has
  crashed. The refresh task runs in the **node**, so evaporation tracks the node's liveness, not the
  client's.
- **Read:** the capability resolves but RPCs to it fail / its queue stalls, while the advertising
  node's own `/health` is fine.
- **Do:** restart the advertising node (kills the refresh task and tombstones on shutdown), or
  `DELETE /gateway/capability/{handle_id}` if the handle survived. **Prevent:** bridge clients
  advertise with `lease_secs` and heartbeat (`POST /gateway/capability/{handle_id}/heartbeat`,
  beat at ~`lease_secs`/3) so a crashed client's advert retracts within one lease window.

### Opacity oscillation

- **Means:** node/kind pairs are flipping in and out of the overload state — unstable back-pressure
  ("pheromone hunting"), the offered load sitting right at a rate threshold.
- **Read:** gauge `mycelium_emergent_opacity_oscillations`.
- **Do:** widen the rate hysteresis or smooth the offered load so nodes settle.

### Consensus commit conflict

- **Means:** two proposals committed for the same slot — a sign of split-brain proposing or a
  partition healing.
- **Read:** gauge `mycelium_consensus_commit_conflicts` (`delta > 0`) or the `commit_conflicts`
  tripwire on `/stats`; snapshot `commit_conflict_slots[]` (the hot slots).
- **Do:** check consensus membership and whether the cluster recently rejoined after a split — or whether a
  group's roster changed during an election: quorums are counted from each proposer's view, so views that differ
  by two or more members, a joiner nobody lists yet, or a fixed `quorum_size` at or below half the group can let
  two proposers commit different values (guide 04 § *Changing an electorate*; the supported profile is threat
  model §7). The counter is per node and partial — only a member that receives the second COMMIT while holding
  the first counts it — so sum it across nodes. Confirm the work the slot guards is fenced on the epoch.
  On a node older than 2.30.0 a conflict can also come from two concurrent proposers on a stable roster (no
  prepare phase); upgrade.

### Consensus split decision

- **Means:** this node holds two live decided values for one `consensus/life/` slot. The node does not
  say who lied. Read the kind and the cause hint first:
  - `above_live`: a record of another value above a lower record that no release marker ends and that was live when
    the higher one arrived here. Live means permanent, or a lease with more than `max_clock_drift_ms` left by this
    node's clock. It is confirmed only after a grace, the anti-entropy resync window plus the drift bound and at least
    60 s, so a marker in flight resolves it.
  - `same_ballot` and `against_own_acceptance`: one ballot, two decisions, on an electorate's slot. No marker makes
    these honest, so they confirm at once.
  - `outside_safety_profile`: the same on a slot that is not an electorate's. A healed partition or two views of a
    changing roster produce it with no member lying.
- **The lease rule, stated plainly**, with `t` this node's arrival time of the higher record and `d` its
  `max_clock_drift_ms`. A lower lease is:
  - **live** when `t + d < expiry`, which may confirm;
  - **lapsed** when `t − d > expiry`, which is no split;
  - **otherwise undeterminable**, counted once, evidence kept, never confirmed.

  In the undeterminable window an honest handoff and a plant look alike. With the default 300 s bound, that is every
  plant over a 30 s leadership lease or a lock with under five minutes left. It is reported on
  `consensus_split_undeterminable`, and is **not** on the split gauge or its alert. Honest failovers after a holder died without releasing land there too, so read that counter as a report.
  A smaller `max_clock_drift_ms` narrows the window.
- **Expected trips that are not lies:**
  - two merged defaults, and a migration that [carried an outvoted value](../features/consensus-electorates.md#what-a-migration-does-not-cover),
    wherever this node holds both records;
  - a partition longer than the grace (the row notes the marker if it comes later; the count stands);
  - this node's clock lagging its peers by more than `max_clock_drift_ms`. Each row carries the drift bound and this
    node's `kv_future_stamps`.

  A carry conflict whose other value was only accepted in the predecessor, never recorded (a forced drop racing a
  retirement), leaves no second record: it shows on `commit_conflicts` and not here.
- **Read:**
  - `/stats` `consensus_split_decisions`, `consensus_split_decisions_by_kind` and `consensus_split_decisions_pending`;
  - the gauge `mycelium_consensus_split_decisions{kind}`;
  - the `warn!` naming the slot, both ballots, the door each record came through and the quorum basis;
  - `consensus_split_undeterminable`, the rows this node could not judge (above; a replay of a record its own
    collector already collected, and an acceptance known only by digest, count there too);
  - `consensus_same_value_other_identity`, the same value under another proposer or lineage above a live record. It is
    not a split and has its own gauge outside the alert, but the lower holder's release cannot end it;
  - `consensus_split_evidence_dropped` and `_by_bound`, which mean a bound left detection incomplete. `deferred` is a
    slot over 256 keys, judged by the collector's pass rather than on every arriving copy.
- **What the doors in the `warn!` mean:**
  - `Proposed`: this node committed it.
  - `Committed`: a COMMIT this node verified, kept verbatim. It proves its signer committed that envelope once, not
    that it lied.
  - `SignedCopy`: the node that signed that gossip copy, which is the first holder seen and never the author.
  - `AntiEntropy`: no writer.
  - `Unsigned`: the sender a frame without `[tls]` claims.
  - `Restored`: a local write or WAL replay, seen by the collector.

  The evidence is in memory, bounded, and lost at a restart; the collector finds a split again while both records
  survive. This release has no route to read it.
- **Do:** compare across nodes. The counter is per node and partial: the collector tombstones the lower record within
  a minute, so only a node that held both records, or accepted at that ballot, counts it. Check whether the slot's
  roster changed or the cluster recently healed, check `kv_future_stamps` for clock skew, and confirm the work the
  slot guards is fenced on its token. Do not quarantine a member on this count alone: this count does not say which
  member wrote the record, and nothing here attributes it yet.

### Consensus stalled — quorum unavailable

- **Means:** proposals are timing out without committing — fewer than `⌊n/2⌋+1` voters of the
  consensus group are contributing. Consensus is **CP**: the overlay *blocks* rather than lie — a
  `propose` returns `ConsensusResult::Timeout` and a `consistent_get` serves the last committed
  value; neither fabricates a commit. This is the common production failure (distinct from a
  *commit conflict*, which is the opposite — two commits, not zero).
- **Read:** counter `mycelium_consensus_timeouts_total` by `reason`, which since 2.31.0 counts what **other**
  acceptors answered on the last attempt — `no_voters` ⇒ **none did**: a **partition**; `promise_short` ⇒ some promised,
  too few (a partial partition); `contended` ⇒ another proposer holds
  a higher ballot — contention, not failure; `blocked` ⇒ the slot's top acceptance is known only by digest (a
  record from before 2.30.0 — deprecations §21); `quorum_short` ⇒ members heard but **quorum not met**
  (overloaded members, or the quorum set is larger than live membership); `all_opaque` ⇒ every
  member is shedding load (cross-check [fleet-opacity storm](#fleet-opacity-storm)); and since 2.32.0
  `unrecorded` ⇒ this node could not make its own promise or vote durable before sending it (a persistence fault —
  read `/health`'s `persistence` block), `ballot_exhausted` ⇒ the slot's decided floor sits at the ballot ceiling,
  which no history reaches — a forged floor (`/stats` `consensus_decided_floor_anomalies`). Dev-side, the
  returned `ConsensusResult::Timeout { ballots_tried, votes_last_ballot, quorum_required }` does **not**
  carry the label: in a single-group proposal `votes_last_ballot` counts the votes of the latest attempt whose vote
  phase ran out, the proposer's own included (`0` if none did), so a timeout whose last attempt ended earlier —
  in the prepare phase (a partition, a promise shortfall) or refused — reads `0` or an earlier attempt's count. In a
  cross-group proposal both are totals: `votes_last_ballot` sums each group's accepts and `quorum_required` each group's
  quorum (before ER36 it was the number of groups; deprecations §217), so neither names the group that fell short. The
  metric's `reason` is the per-cause signal.
- **Do:** for `no_voters` or `promise_short` during an upgrade, check the group's versions first — finish
  it; for `contended`, nothing is broken — other proposers kept taking the
  higher ballot and none of them had a decision by the time this one stopped waiting for it: try again, or have fewer
  concurrent proposers for the slot; for
  `no_voters`, restore member reachability / heal the partition (membership is
  peer-exchange + CA admission — check both); for `quorum_short`, add capacity or confirm the
  quorum is `⌊n/2⌋+1` of the **consensus group**, not the whole cluster; for `all_opaque`, relieve
  load. A **leased** commit self-heals on the next round once quorum returns — no manual repair.

### Consensus refused — `topology_unsatisfied`

- **Means:** a Hard-topology group (`topology_policies`) had quorum by headcount, but its voters did not
  span `spread_min_distinct` domains at `spread_depth`; nothing was committed. Seen as `ConsensusResult::TopologyUnsatisfied` from `group_propose`, `CommitError::TopologyUnsatisfied` from `group_propose_receipt`, `ConsistencyError::TopologyUnsatisfied` from `elect_leader` / `elect_leader_with`, and from `consistent_set` and `distributed_lock` when their `exclusive_propose` goes to an exclusive electorate group (`group_propose`) whose name has a policy; over HTTP, **409** `topology_unsatisfied` from `POST /gateway/overlay/elect`, and from `/overlay/lock/acquire` and `/overlay/consistent/set` in the same electorate case — the gateway reads the same `topology_policies[group]` (`overlay_make_engine`, `src/agent/http/overlay.rs`; [§224](../guide/deprecations.md#224-the-gateways-group-consensus-routes-apply-the-nodes-topology-gate-2430);
  [locality](../features/locality.md)).
- **Read:** `GET /gateway/mesh/group?group=G` for the roster this node sees; `GET /gateway/govern`
  (`govern:read`) for whether an override is in force — `topology_overrides` lists the groups whose override is
  engaged on this node's view (the raw KV routes refuse `sys/`, [deprecations §99](../guide/deprecations.md)).
  The override is an unsigned record any admitted member can write or tombstone, reported as the gate reads it: a
  group listed here that no operator engaged (the audit trail has no `sys/topology-override/G` record) was
  written by a member, not through the route.
- **A log-group subscription that delivers nothing** (`GET /gateway/overlay/log/group/subscribe`) can be this
  refusal with no error to show for it, when the fleet's exclusive electorate group has a `Hard` policy whose
  domains are missing: the single-consumer claim is refused, each attempt taking `max_ballots × phase1_timeout`
  (about 15 s), and the subscriber retries without end while its stream stays open and empty. A holder whose
  renewals start being refused keeps delivering until its 30 s lease lapses (about 35 s in), then its stream ends
  ([§224](../guide/deprecations.md#224-the-gateways-group-consensus-routes-apply-the-nodes-topology-gate-2430)).
- **Do:** restore nodes in the missing domains. If the group must commit meanwhile, `POST
  /gateway/govern/topology-override` with `{"group":"G","override":true}` (`govern:write`, `Content-Type:
  application/json`). It does **not** lapse — unlike a governance intent it has no lease — so release it with
  `"override": false` once the domains are back ([tuning.md](tuning.md) § Operator surface).

### Stuck / contended distributed lock

- **Means:** callers block on `lock(name, …)` or repeatedly get `Superseded` for the same lock.
  Either the holder crashed mid-section (the lock clears at **lease expiry**, not before), the
  critical section is overrunning its `ttl`, or there is genuine high contention on one lock.
- **Read:** inspect the lock's authoritative slot — `GET /consensus/lock/{name}` (the slot is
  `lock/{name}`; the route captures the path tail, so hierarchical slots are typed as-is — the
  percent-encoded form works too; send the gateway bearer when a token is set, scope `consensus:read`) →
  `{committed, ballot, lease_ms, lease_expired}`. (A lock's slot and a leader's, `leader/{group}`, stay readable
  on this route; a component's slot — a commitment's award, a consumer group's claim, an electorate, a fleet
  counter's seat, a capability's authorisation policy — is refused `403 protected_slot`,
  [deprecations.md §102](../guide/deprecations.md).) A non-null `committed` with a live `lease_ms` ⇒
  **held**; `lease_expired: true` ⇒ the lease lapsed and the slot has **reopened** — the lock is
  effectively free (a stale holder cannot win). Repeated `Superseded` in caller logs is
  contention, **not** a bug — the converged-holder discipline rejecting a loser. Watch
  `mycelium_consensus_timeouts_total{reason=~"quorum_short|promise_short|no_voters|contended|blocked"}` if acquisition itself is timing out —
  `contended` is the usual one for a lock: another acquirer is ahead
  (a consensus-throughput problem, not lock semantics).
- **Do:** a crashed holder's lock **self-clears at lease expiry** — wait up to the `ttl` you set;
  don't force it. If sections routinely overrun, raise `ttl` above the observed hold time and keep
  sections short. If many callers queue on one lock, that is the wrong shape — a lock is
  coarse-grained mutual exclusion, not a work queue; re-check the
  [when-to-use guidance](../guide/04-consensus.md#which-primitive-dont-reach-for-a-lock-when-you-want-something-else).

### Schema mismatch

- **Means:** a consumer saw a capability whose schema version has **no registered migration path**
  to what it expects (`NoMigrationPath`) — real version skew across nodes, not additive drift. The
  consumer **routes around** the mismatched provider (detection-not-prevention); it never silently
  coerces.
- **Read:** gauge `mycelium_schema_mismatch` (`delta > 0`), or the `schema_mismatch` tripwire on
  `/stats`. Cross-reference registered schemas/migrations across nodes (`list_schemas()`).
- **Do:** publish the missing `vN → vN+1`
  [`SchemaMigration`](../guide/12-schema-lifecycle.md#detection-tier-2-and-registered-migrations-tier-3),
  or roll the lagging producer/consumer to a compatible version. Never force-coerce across an
  unregistered gap.

## Prometheus alert recipes

Requires the `metrics` feature. Every series carries a `cluster` label when `cluster_name` is set,
so these generalise across environments. The `_peers_heard`/`_peers_known` gauges let you **qualify**
an alert by the observer's own view health (the RT1/RT2 caveat, in PromQL form). In the JSON
(`/stats`, `/gateway/fleet`) the same caveat is `view_confidence.staleness_known`: when `false`, no peer was
heard inside the window and `max_staleness_ms` is a placeholder `0` — read it as *unknown*, never as fresh. On
`/metrics` the same node exports **no** `mycelium_emergent_max_staleness_ms` sample at all
([deprecations §190](../guide/deprecations.md)); `mycelium_emergent_peers_heard == 0` is the alert for it.

```yaml
groups:
- name: mycelium-emergent
  rules:
  # Governed-group thrash — a conflict that is ALSO flapping (the #56 pattern). Critical.
  - alert: MyceliumGovernedGroupThrash
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps > 0
    for: 2m
    labels: { severity: critical }
    annotations:
      summary: "Governor-vs-auto-join thrash on {{ $labels.cluster }}"
      runbook: "docs/operations/diagnostics.md#governed-group-conflict--thrash-the-56-pattern"

  # Steady governed-group conflict (intent vs reality) — warning.
  - alert: MyceliumGovernedGroupConflict
    expr: mycelium_emergent_governed_group_conflicts > 0 and mycelium_emergent_membership_flaps == 0
    for: 5m
    labels: { severity: warning }

  # A coordinator by accretion — one node holding most single-writer roles. Warning, and a long
  # `for:` on purpose: this is a standing structural condition, not an incident, and it should not
  # page. It is the thing you want noticed at the next review rather than at 3am.
  - alert: MyceliumCoordinatorByAccretion
    expr: mycelium_emergent_role_concentration_pct >= 60
    for: 30m
    labels: { severity: warning }
    annotations:
      summary: "One node holds {{ $value }}% of single-writer roles on {{ $labels.cluster }}"
      runbook: "docs/operations/diagnostics.md#a-coordinator-by-accretion-p10"

  # Fleet-opacity storm — a third or more of the fleet shedding load. Critical.
  - alert: MyceliumOpacityStorm
    expr: mycelium_emergent_opaque_node_pct >= 34
    for: 2m
    labels: { severity: critical }

  # Capability-coverage gap — a demand with no provider, sustained.
  - alert: MyceliumCoverageGap
    expr: mycelium_emergent_capability_coverage_gaps > 0
    for: 5m
    labels: { severity: warning }

  # Unstable back-pressure — opacity oscillating.
  - alert: MyceliumOpacityOscillation
    expr: mycelium_emergent_opacity_oscillations > 0
    for: 5m
    labels: { severity: warning }

  # RT1/RT2: a node whose own view is badly partial — its diagnoses are a floor, not the whole
  # picture. Not a fleet pathology; a signal to cross-check, or that THIS node is the partitioned one.
  - alert: MyceliumObserverPartialView
    expr: mycelium_emergent_peers_heard < mycelium_emergent_peers_known * 0.5
    for: 5m
    labels: { severity: info }
    annotations:
      summary: "{{ $labels.instance }} hears < half its peers — diagnoses from here are partial"

- name: mycelium-consensus
  rules:
  # Consensus rounds timing out — the CP overlay is blocking (no quorum). Partition (or an unfinished 2.30.0 upgrade) if reason=no_voters / promise_short.
  # `contended` is left out: another proposer was ahead — contention, not a stall (deprecations §22).
  - alert: MyceliumConsensusStalled
    expr: rate(mycelium_consensus_timeouts_total{reason!="contended"}[5m]) > 0
    for: 3m
    labels: { severity: warning }
    annotations:
      summary: "Consensus timing out on {{ $labels.cluster }} (reason={{ $labels.reason }})"
      runbook: "docs/operations/diagnostics.md#consensus-stalled--quorum-unavailable"

  # Two live decisions for one slot (#1133 step 1): a gauge per split kind, at 0 from the listener's start, so the
  # first split is seen. Same-value and undeterminable rows have their own gauges, outside this alert.
  - alert: MyceliumConsensusSplitDecision
    expr: delta(mycelium_consensus_split_decisions[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      summary: "Split consensus decision on {{ $labels.instance }} (kind={{ $labels.kind }})"
      runbook: "docs/operations/diagnostics.md#consensus-split-decision"

  # Split-brain double-commit (healed partition). Gauge mirrors the /stats scalar → alert on delta.
  - alert: MyceliumCommitConflict
    expr: delta(mycelium_consensus_commit_conflicts[10m]) > 0
    for: 1m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operations/diagnostics.md#consensus-commit-conflict"

  # Schema version skew — a provider is being routed around.
  - alert: MyceliumSchemaMismatch
    expr: delta(mycelium_schema_mismatch[10m]) > 0
    for: 2m
    labels: { severity: warning }
    annotations:
      runbook: "docs/operations/diagnostics.md#schema-mismatch"
```

Because the diagnosis is coordinator-free, **scrape every node** and let the `cluster` label group
them: at convergence the findings agree, and a *disagreement* between nodes is itself the signal that
one of them is partitioned.

## Turning it on

The five detectors and the event ring run only under `GossipConfig::emergent_detectors_enabled`
(env `GOSSIP_EMERGENT_DETECTORS=1`), off by default — zero overhead when off. The **snapshot and
diagnosis** (`fleet_snapshot()` / `fleet_diagnosis()`, `/gateway/fleet` / `/gateway/diagnose`) work
whether or not the loop runs; the flap/oscillation counters simply read 0 without it. Enable the loop
in production so `explain` has history and the temporal detectors (flap/oscillation) fire.

## Capturing a replay bundle from production

The three verbs above tell you what the fleet is doing *now*. When a failure depends on timing and
you need it again later, capture a **bundle** — see [guide 19](../guide/19-replay-and-simulation.md)
for what one is and why a seed is not a substitute.

A bundle is a directory with a fixed layout:

```text
bundle/
  build.json        # crate versions, commit, features, target, rustc
  config.json       # every config field per node, SECRETS REPLACED BY PLACEHOLDERS
  initial/          # disk images per node, or the fixture ids they came from
  inputs/           # every external input, in arrival order, REDACTED
  choices.trace     # the ordered choice log — the reproduction itself
  decisions.jsonl   # the decision trace (2.20.0): one record per decision the node took, by rule id
  coverage.json     # which rules were traced, and `trace_unavailable` where the sink was absent
  decisions.stats.json  # the sink's bounds and what it dropped (newest first, counted)
  witness.json      # the assertion that failed, and the toggle that makes it fail again
```

A bundle **without** `decisions.jsonl` + `coverage.json` means *trace unavailable*, never *no decisions*
(the recording predates 2.20.0, or no sink was attached). Read one with
`mycelium explain <bundle>/decisions.jsonl --catalogue docs/reference/rule-catalogue.json`; the rule ids
are the generated [rule catalogue](../reference/rule-catalogue.md).

**Two operational rules, and neither is optional.**

**A bundle travels.** It goes to whoever is debugging, which may be outside the team that captured
it. `config.json` carries every field with bearer credentials and keys replaced by stable
placeholders, and `inputs/` is redacted — tokens, key sets, and model or tool responses. The threat
model's §6 governs what may not be redacted at all, which is a **protected-artefact class**: if a
reproduction genuinely needs it, the bundle does not leave the boundary that holds it.

> A bundle carrying a signing key is an incident, not an artefact.

**Check the witness before you trust a green replay.** `can_prove_its_failure()` is the call. A
bundle with no witness replays a run in which nothing went wrong, and reproducing that proves only
that the harness works. In the witness, a `null` toggle means *the failure needs no toggle* — it does
**not** mean nobody checked.

**Capture is not on by default and does not ship enabled — it is a build, then a variable.** The
seam routes through the kernel only under the `sim` feature, off in every shipped build. The node
binary built with `--features cli,sim` and started with **`GOSSIP_RECORD_BUNDLE_DIR=<dir>`** runs on
a current-thread runtime under the seams and writes the bundle there at shutdown (`SIGTERM`/`^C`;
`GOSSIP_RECORD_SEED` fixes the seed). The bundle carries **no witness** — it reproduces the run's
timing; whoever debugs it adds the assertion that failed — and its `config.json` is **empty**: the
node writes `build.json`, `choices.trace` and the three trace files, and the redacted config (secrets replaced, as above) is
attached by hand before the bundle travels. An *embedded* agent (your own binary)
records the way guide [19 § Recording a node](../guide/19-replay-and-simulation.md) shows; nothing
starts a recording on a node built without `sim`, and no route starts one at runtime. (Until
2026-09-26 this paragraph implied a capture path the tree did not have — doc-coverage run 17.)

### Reading what a node decided — the trace, the catalogue, `mycelium explain`

Beside the three verbs, a node can keep a bounded **decision trace**: for each catalogued decision point
what it read, how it ended and the typed reason. The decision points are the generated
[rule catalogue](../reference/rule-catalogue.md) — an `instrumented` entry records, a `catalogue only`
entry does not, and `coverage.json` beside a trace says which. The trace is off unless attached, changes
no decision and never waits (a saturated sink drops the newest record and counts it). A stem writes it
with `mycelium-stem … --trace-dir <dir>` when it shuts down — on SIGINT or, since 2.31.0, SIGTERM (`docker stop`);
before 2.31.0 SIGTERM killed it without one ([capability-lifecycle.md](capability-lifecycle.md)); the node
binary built `--features cli,sim` and started with `GOSSIP_RECORD_BUNDLE_DIR=<dir>` writes
`decisions.jsonl`, `coverage.json` and `decisions.stats.json` into the bundle beside `build.json` and
`choices.trace`. Read either with:

```bash
mycelium explain <dir>/decisions.jsonl --catalogue docs/reference/rule-catalogue.json [--target <capability-or-group>]
mycelium rules [--format md|json]     # the decision points *this binary* registers; the stem host's are in the reference
```

A bundle **without** `decisions.jsonl` means the trace was unavailable, never that nothing was decided.
Records the sink dropped are counted in `decisions.stats.json`, not shown.

### Reading one run across nodes: `--correlation` and `--closure`

A request that carries the [causal fields](../features/causal-records.md) — `correlation` and `parent` under
`params._meta` — leaves them on every record its work produces, at every node. Two reads put the pieces back together
from the evidence journals and decision traces you collect from the nodes:

```bash
mycelium explain --correlation <id> node-a/evidence.log node-b/evidence.log node-b/decisions.jsonl
mycelium explain --closure <hash, or a unique prefix of 8+> node-a/evidence.log node-b/evidence.log
```

The flag comes first and the files after it: a file given first is read as the single-trace form above, and the call
is a usage error (exit 2). So is any option given without its value — `--target`, `--catalogue`, `--correlation`,
`--closure`, `--fleet` or `--format` last on the line, or followed by another option — named on stderr; a trailing
`--target` once explained every target (engineering review ER47). `--correlation` renders one run as one chain; `--closure` renders the dependency closure of
one record — every record that names it as its parent, or names one that does — marking each line captured,
reconstructed or unattributable, naming every hole, and saying first when it was given fewer journals than the fleet
has nodes. `--closure` takes a record's full 64-character hash (its `journal_sha256`) or any prefix of at least 8 characters
that exactly one record in the files has — so the 12 characters `--correlation`'s chain prints can be pasted in; a
prefix no record has, or more than one shares, is refused by name. A parent the chain marks `(hole)` is in no file
given, so its prefix resolves to nothing; give its full hash to render the hole.

## See it: the induce-and-diagnose demo

`cargo run -p mycelium-coop-examples --bin diagnostics` stands up a two-depot mesh, induces a
governed-group conflict on one depot, and has the **other** depot diagnose it from its own gossiped
KV — the coordinator-free property, end to end, Docker-free. Covered in CI by the coop smoke suite.

---

*Design: [`docs/plans/legible-emergence.md`](../plans/legible-emergence.md); code:
`src/agent/emergent.rs`; developer view (adding a detector): the wiki's
[dev/diagnostics](../wiki/dev/diagnostics.md) page and
[guide/14 · patterns and pitfalls](../guide/14-patterns-and-pitfalls.md).*


## An election was refused: `not_a_member`

`POST /gateway/overlay/elect` answering **403 `not_a_member`** means this node is **not in the group's roster**,
so it did not propose: a proposer counts its own vote toward a quorum drawn from the roster, and from outside it
that vote is one the electorate does not contain (until 2.32.0 a stranger to a one-member group elected itself
its leader). The body names the group; join it and retry — `POST /gateway/mesh/group`, or
`POST /gateway/govern/group` (`govern:write`) for a governed group.

```json
{"ok": false, "error": "not_a_member", "group": "G", "detail": "…"}
```

## A lock or an election was refused: `electorate_not_governed`

`POST /gateway/overlay/elect`, `/overlay/lock/acquire` or `/overlay/consistent/set` answering **403
`electorate_not_governed`** means this node requires an **electorate group** for an exclusive outcome
(`consensus_require_electorate`, required by `secure-single-domain` rev 4) and the scope was not one — `"group"` names
an undeclared group, or is `null` for the whole cluster. Nothing was proposed. Declare the group
(`POST /gateway/govern/electorate {"group":"G"}`, `govern:write`, from a member, every member running the consensus
listener), and for the lock and consistent-write routes mark one group `"exclusive_default": true`; this node must be
a member of it ([guide 04 § Discovery is not an electorate](../guide/04-consensus.md#discovery-is-not-an-electorate)).

```json
{"ok": false, "error": "electorate_not_governed", "group": null, "detail": "…"}
```

**503 `clock_apart`** — this node gets no lock, leader or other decision of its own, because its clock does not agree with the others'; `detail` says by how much. Set the clock right
(NTP): this node's, or that of the node it names. If this node's was more than ten minutes ahead, restart it too. The others go on while a quorum's clocks agree ([guide 04](../guide/04-consensus.md#the-proposers-clock-must-agree-with-the-others)).

**409 `electorate_mismatch`** — the electorate and this node's view disagree; `detail` says how. Most often the group
roster differs from the members (`GET /gateway/govern` lists each electorate's `members`;
`GET /gateway/mesh/group?group=G` the roster): a node joined or left an electorate, whose membership is fixed at
genesis — undo the move, or migrate the group (declare a successor naming it, `retire_to`, `complete`:
[guide 04](../guide/04-consensus.md#discovery-is-not-an-electorate)). `mycelium::electorate_roster_mismatches` counts
these. During a migration `detail` names the step: *waiting for its predecessor …'s retirement* (the successor's
members have not seen it — gossip, retry), *the carry is not complete here — complete the migration* (run
`{"group": "G2", "complete": true}` on a member of the successor), *cannot retire: its predecessor …'s retirement to
it is not visible / retired to …* (complete the carry, or `{"group": "G2", "drop_predecessor": "P"}` for one that
will never retire), *is retired; its successor is …* (propose there),
*is closing: this node promised its retirement* (a retirement attempt in flight or abandoned — `retire_to` again from
any member completes it; `mycelium::electorate_retirements_undecided` counts the abandoned ones). An acceptor that
refuses for the same reasons counts `mycelium::electorate_waiting_refusals`; `GET /gateway/govern` shows each
electorate's `predecessors`, `retired_to` and `migration` (`waiting` · `closed` · `carrying` with `carried`/`total` ·
`complete`); `mycelium::migration_slots_carried`, `migration_completions` and `migration_manifest_pages` count the
carry. A completion whose `conflicts` is not zero names slots the carry found already decided to another value in the
successor — two values chosen for one slot (a forced drop that raced a retirement, a 2.32.0 member, two merged
defaults); each is counted on `commit_conflicts` (`SystemStats`) and `mycelium_electorate_carry_conflicts_total` and logged;
the successor's value stands. The counter is a tripwire, the completion record the count: a completion run that is
retried re-carries the slot and counts the conflict again, while the completion's `conflicts` stays exact. **409 `electorate_stale`** — a member holds a later electorate than this proposer (a superseded genesis);
retry. **409 `membership_frozen`** from `/gateway/govern/electorate` — the roster differs from an adopted electorate.
**409 `refused`** — a second default while one is held, or a door refusal. **409 `persistence_required`** — this
node would be a member and has no `[persistence]`: configure it (an electorate member's promises must survive a
restart; `mycelium::electorate_persistence_refused` counts every door's refusal). **409 `not_decided` on a genesis
whose members all look live** — one of them may lack `[persistence]`: such a member answers nothing to a genesis and
the declarer only times out; the refusal is on *that* member's log and its `electorate_persistence_refused` counter.
A rising
`mycelium_electorate_records_refused_total` means an electorate record arrived that did not come through consensus —
a forgery, or a write by hand.

**The acceptor's memory guard** (`GET /stats` → `electorate_persistence_refused`,
`acceptor_memory_empty_for_electorate`, `acceptor_promises_forgotten`, `consensus_votes_without_persistence`; `mycelium_acceptor_guard_total{event}`). The
event `group_rewritten` (the metric only, 2.41.0) counts a copy of this node's own acceptor record that named another
electorate group, or none, for an acceptance the node holds — a record it did not write, since an acceptor record is unsigned
and any member can overwrite it; the node writes its record back from memory and withholds nothing (on a slot already withheld it writes nothing:
the record there is the repaired one). That write is last-writer-wins like any other, so a copy stamped ahead of this
node's clock, within the drift bound, outlasts it until the clock catches up — watch
`mycelium_kv_future_stamps_total` beside it (critique plan CR13). A
non-zero `acceptor_memory_empty_for_electorate` means this node is a member of a decided electorate and holds no
acceptor record for its genesis — it is running over an **empty or older** store than the fleet's record of it: stop
it, restore `{persistence.base_path}/{node_id}/kv/` at its latest state, or retire it onto the removal ledger
([guide 04 § Changing an electorate's members](../guide/04-consensus.md)). A non-zero `acceptor_promises_forgotten`
means a peer's copy of this node's own acceptor record carried a promise or acceptance the node had forgotten; the
named slot is **withheld** — no answer, no vote, no proposal from this node — until the next start, which reads the
repaired record (the merged record is written to the node's own key at detection, so that start holds it). A peer
writing a forged copy with a higher ballot trips the same wire (one slot, liveness; counted as a `sys/` namespace
violation). A proposal on a withheld slot ends `Timeout` (`mycelium_consensus_timeouts_total{reason="acceptor_withheld"}`).

**A node that takes part in no vote** (`GET /stats` → `votes_withheld`, the reason; `null` on a node that votes). A start set its files aside, or could not
repair them, under `on_unreadable = "quarantine"`. Proposers get no answer from it and wait for the others until their timeout; what it is asked to
propose ends `Timeout` at once. Retire it and take in a new node ([persistence modes](deployment.md#persistence-modes)).

## An election was refused: `electorate_unavailable`

`POST /gateway/overlay/elect` answering **409 `electorate_unavailable`** means the node **did not
decide**, deliberately. Two shapes, and the body tells you which:

```json
{"ok": false, "error": "electorate_unavailable", "observed_members": 0, "declared_min": 0}
```

- **`observed_members: 0`** — this node sees **no members** in the group. Either nobody has joined
  it, or the group name is wrong. Join it and retry:

  ```bash
  curl -s -X POST -H 'content-type: application/json' \
       -d '{"group":"G"}' localhost:PORT/gateway/mesh/group
  curl -s 'localhost:PORT/gateway/mesh/group?group=G'   # roster + declared_min
  ```

- **`observed_members` below `declared_min`** — the group is governed (under a membership intent), so a node joins it
  through `POST /gateway/govern/group` (`govern:write`) — `/gateway/mesh/group` refuses a governed group 403
  `governed_group`. A fresh `MembershipIntent` (fresh = written within
  the last **30 s**, `ELECTORATE_INTENT_TTL_MS`; the governor's own TTL on the same key is 5 min)
  says the group should hold at least `declared_min` and this node sees fewer, so its **view is
  partial**. Before v2.15.1 that intent never expired on this reader. Wait for the
  roster to converge (check `GET /gateway/mesh/group` on each node), or investigate why members are
  missing — a partition, or nodes that have not joined yet.

**This is not a fault to route around.** Before 2026-09-24 the same call returned a leader: an
empty roster counted as one member with a quorum of one, satisfied by the proposer's own vote, so
every node elected *itself* and the fleet agreed only if gossip happened to reconcile before anyone
looked. A refusal is the honest answer to a question that has no answer yet.

**An explicit one-member group elects normally** — what is refused is inferring authority from
absence, never solo authority somebody actually established.


## "Who leads this group?" — and what the answer is worth

A leadership answer now says **which rung it reached**, because the two answers people conflate are
genuinely different:

| `basis` | What a quorum did | Safe to… |
|---|---|---|
| **`Decided`** | a quorum voted for **this** value at this ballot, bound to it by digest | act on, **fenced by `epoch`** |
| **`Observed`** | nothing — this is what *this node's replica* currently holds | *follow* a leader; not to claim exclusivity |

```rust
let l = agent.consensus().elect_leader_receipt("my-group").await?;
if l.was_decided_here() {
    // A quorum chose us. Carry `l.epoch` to the resource.
    resource.write_fenced(l.epoch, payload)?;
}
```

`l.deadline` is when this node must stop leading, or have renewed: the end of the lease that was decided.

**Neither rung is an exclusive grant that stays true**, and no coordinator-free protocol can offer
one. Leadership can be superseded at any later ballot. The instrument for exclusivity is the
**fencing token**, `Leadership::epoch` — the commit's HLC, monotonic across successive holders, so a
resource that refuses a lower token is genuinely fenced. Do **not** fence on the ballot: it
regresses under gossip lag.

**The failure this prevents, stated plainly.** LWW can decide which *record* survives. It cannot
undo work two callers each performed after being told they had won. If your resource cannot refuse a
stale token, no election result — from this substrate or any other — will save you.

### If the answer is slow

The election polls for the committed slot to converge, bounded by one second. A fast cluster answers
in milliseconds. If you routinely wait the full budget, the slot is not converging: check roster
completeness (`GET /gateway/mesh/group?group=G`) on every node, and look for a partition.

This used to be a fixed one-second sleep, so *every* election took a second and a slow cluster
silently got whatever was present when the timer fired.
