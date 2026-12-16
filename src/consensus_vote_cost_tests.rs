//! **What a phase-2 vote costs today, measured** (#874 PR 1; `docs/design/consensus-votes-individual.md` § Measured).
//! Changes no behaviour: two test-only hooks count, per node, the frames its gossip shard hands to peer writers
//! (`agent::tasks::send_tally`) and the consensus messages its engine decodes, each one a signature verification
//! under `[tls]` (`ConsensusEngine::decode_verify`). A tap on `consensus.vote` at every node counts admissions. The
//! measurement's other arm addresses the votes `Individual` to the proposer through the switch PR 2 added,
//! `GossipConfig::consensus_votes_to_proposer` (PR 1 used a test-only hook in its place, removed with PR 2).
//!
//! Two topologies, each with electorates of `g` = 3, 5 and 7:
//! - a **full mesh**, `N = g` (every node a forwarding target of every other: `resolved_fanout` is all known peers up
//!   to nine nodes). [`vote_sends_in_a_full_mesh_are_the_models`] runs in CI and pins the counts the note's model
//!   gives, for both scopes.
//! - a **partial mesh** of `N` nodes on defaults (SWIM discovers every node; each forwards to `resolved_fanout`
//!   targets from the peers it knows; nothing pinned), the electorate the first `g` nodes to start or the last `g`.
//!   [`measure_vote_cost_in_a_partial_mesh`] is `#[ignore]`d, a measurement run by hand. Its figures are recorded in
//!   the note. Environment: `MYCELIUM_VOTE_COST_N` (default 30), `MYCELIUM_VOTE_COST_BALLOTS` (default 14),
//!   `MYCELIUM_VOTE_COST_G` (default `3,5,7`), `MYCELIUM_VOTE_COST_SKIP_FULL` (skip the full-mesh rows),
//!   `MYCELIUM_VOTE_COST_DUMP` (print every node's tally).
//!
//! Reproduce (both, with the table printed):
//! `cargo test --lib consensus_vote_cost_tests -- --include-ignored --nocapture --test-threads=1`
//! and the 64-node rows:
//! `MYCELIUM_VOTE_COST_N=64 MYCELIUM_VOTE_COST_SKIP_FULL=1 cargo test --lib consensus_vote_cost_tests::measure -- --include-ignored --nocapture`

use crate::agent::tasks::send_tally::{Tally, TALLIES};
use crate::consensus::{consensus_kind, decode_consensus_msg, ConsensusConfig, ConsensusListenerHandle, ConsensusMsg, ConsensusResult};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId, SignalScope};
use bytes::Bytes;
use mycelium_core::framing::WireMessage;
use std::{collections::BTreeMap, sync::Arc, time::Duration};

const GROUP: &str = "votecost";

/// Polls `f` until it holds or `within` passes; the caller asserts on what it returns.
async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() { return true; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    f()
}

/// A phase-2 vote's form and slot, or `None` for any other consensus message.
fn phase2(payload: &Bytes) -> Option<(&'static str, String)> {
    match decode_consensus_msg(payload)? {
        ConsensusMsg::VoteForValue { slot, .. } => Some(("bound", slot.to_string())),
        ConsensusMsg::VoteWithLocality { slot, .. } => Some(("legacy", slot.to_string())),
        _ => None,
    }
}

fn scope_label(scope: &SignalScope) -> &'static str {
    match scope {
        SignalScope::Cluster => "cluster",
        SignalScope::Group(_) => "group",
        SignalScope::Individual(_) => "individual",
        SignalScope::Groups(_) => "groups",
    }
}

/// `send|slot|form|scope|origin`: one frame handed to one peer writer. The shard hook also counts each frame once as
/// it enters a node's shard (`frame|send|…`): at its origin that is its emission.
fn classify_frame(_me: &NodeId, buf: &[u8]) -> Option<String> {
    let WireMessage::Signal { sender, scope, kind, payload, .. } = mycelium_core::codec::decode_wire(buf).ok()? else {
        return None;
    };
    if !kind.starts_with("consensus.") { return None; }
    // A member's refusal of a proposal: the `Nack` that only a refused proposal carries (`emit_refusal`, beside its
    // `PromiseTerm`), counted as `refuse|slot|seen_ballot|scope|origin` — the answer of a member that heard the
    // proposal after its node had decided, when `seen_ballot` is the decided ballot (`answers`).
    if &*kind == consensus_kind::NACK
        && let Some(ConsensusMsg::Nack { slot, seen_ballot }) = decode_consensus_msg(&payload) {
            return Some(format!("refuse|{slot}|{seen_ballot}|{}|{sender}", scope_label(&scope)));
        }
    match phase2(&payload) {
        Some((form, slot)) => Some(format!("send|{slot}|{form}|{}|{sender}", scope_label(&scope))),
        // Any other consensus message, by kind and variant, for the dump.
        None => {
            let variant = decode_consensus_msg(&payload).map(|m| {
                let d = format!("{m:?}");
                d.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_string()
            }).unwrap_or_else(|| "undecoded".into());
            Some(format!("other|{kind}|{variant}|{}|{sender}", scope_label(&scope)))
        }
    }
}

/// `decode|slot|form|node`: one phase-2 vote decoded by a proposal in flight on `me`.
fn classify_decode(me: &NodeId, sig: &crate::Signal) -> Option<String> {
    if &*sig.kind != consensus_kind::VOTE { return None; }
    let (form, slot) = phase2(&sig.payload)?;
    Some(format!("decode|{slot}|{form}|{me}"))
}

struct Mesh {
    agents:     Vec<Arc<GossipAgent>>,
    members:    Vec<usize>,
    tallies:    Vec<Arc<Tally>>,
    _listeners: Vec<ConsensusListenerHandle>,
    taps:       Vec<tokio::task::JoinHandle<()>>,
}

impl Mesh {
    /// `n` nodes on defaults (SWIM on, auto fan-out), each bootstrapped to one earlier node; the first `g` to start
    /// (or, `late`, the last `g`) join the group.
    /// Ready when every node knows every other, holds its full forwarding set, and sees the whole roster.
    async fn start(n: usize, g: usize, to_proposer: bool, late: bool) -> Mesh {
        let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
        let ids: Vec<NodeId> = ports.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
        let mut agents = Vec::with_capacity(n);
        let mut tallies = Vec::with_capacity(n);
        let mut tree = fastrand::Rng::with_seed(874);
        for i in 0..n {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = ports[i];
            // Each node bootstraps to one random earlier node (a random spanning tree). Not one shared seed: under
            // SWIM a node evicts its bootstrap from its forwarding set once it knows more than `k + k/3` peers
            // (`tasks.rs`, the continuous de-pin), so a seed every node bootstrapped to is no one's forwarding
            // target, receives no frame, and as a proposer collects no promise (seen here: N = 30, every ballot
            // `Timeout` with 0 votes).
            cfg.bootstrap_peers = if i == 0 { vec![] } else { vec![ids[tree.usize(0..i)].clone()] };
            cfg.health_check_max_jitter_ms = 50;
            // A full mesh's model has every node relay each frame once (`assert_the_model`'s `(g − 1)²`). A node relays
            // only the first copy it receives (the seen-set drops the rest before the forward), and only if that copy
            // has hop budget left: at hop `h` along the chain of first arrivals it holds `ttl − h + 1`, and relays if
            // that is above 1 (`connection.rs`, the signal arm). The chain visits distinct nodes, so it is at most
            // `n − 1` links, and a budget of `n` covers it. The default, 5, does not at `n` ≥ 6 (here, 7): a member reached
            // first by a five-link chain (the direct copy from the origin late in a busy writer queue) admits the
            // frame and relays it to no one, counted `relays_hops_spent` — no loss (every other member had its own
            // direct copy), but one shard entry and `g − 2` sends short of the model (the CI flake on PR #1004).
            if n == g { cfg.default_ttl = cfg.default_ttl.max(n as u8); }
            let t = Arc::new(Tally { classify_frame, classify_decode, counts: papaya::HashMap::new() });
            TALLIES.pin().insert(ids[i].to_string(), Arc::clone(&t));
            cfg.consensus_votes_to_proposer = to_proposer;
            tallies.push(t);
            agents.push(Arc::new(GossipAgent::new(ids[i].clone(), cfg)));
        }
        for a in &agents { a.start().await.unwrap(); }
        // Listeners on every node before any proposal (testing.md § Multi-node consensus tests).
        let listeners = agents.iter().map(|a| a.consensus().start_consensus_listener(ConsensusConfig::default())).collect();
        // A tap on every node counts the votes it admits from another node; it never counts toward the kind's fill.
        let taps = agents.iter().zip(&tallies).map(|(a, t)| {
            let mut rx = a.task_ctx.signal_handlers.register_tap(Arc::from(consensus_kind::VOTE), 65_536);
            let (me, t) = (a.node_id().clone(), Arc::clone(t));
            tokio::spawn(async move {
                while let Some(sig) = rx.recv().await {
                    if sig.sender == me { continue; }
                    if let Some((form, slot)) = phase2(&sig.payload) {
                        t.count(&format!("deliver|{slot}|{form}|{me}|{}", sig.sender));
                    }
                }
            })
        }).collect();
        let members: Vec<usize> = if late { (n - g..n).collect() } else { (0..g).collect() };
        for &m in &members { agents[m].mesh().join_group(GROUP); }

        let k = mycelium_core::config::resolved_fanout(0, 0, n - 1);
        let ready = until(Duration::from_secs(60), || agents.iter().all(|a| {
            a.peers().len() == n - 1
                && a.peer_list_tx.borrow().len() == k
                && a.mesh().group_members(GROUP).len() == g
        })).await;
        assert!(ready, "the mesh of {n} never settled: peers {:?}, forwarding sets {:?} (want {k}), rosters {:?}",
            agents.iter().map(|a| a.peers().len()).collect::<Vec<_>>(),
            agents.iter().map(|a| a.peer_list_tx.borrow().len()).collect::<Vec<_>>(),
            agents.iter().map(|a| a.mesh().group_members(GROUP).len()).collect::<Vec<_>>());
        Mesh { agents, members, tallies, _listeners: listeners, taps }
    }

    fn counts(&self) -> BTreeMap<String, u64> {
        let mut out = BTreeMap::new();
        for t in &self.tallies {
            for (k, v) in t.snapshot() { *out.entry(k).or_insert(0) += v; }
        }
        out
    }

    async fn stop(self) {
        for t in &self.taps { t.abort(); }
        for a in &self.agents {
            TALLIES.pin().remove(&a.node_id().to_string());
        }
        for a in self.agents { a.shutdown().await; }
    }
}

/// Every node's tally: `(node, sorted (label, count))`.
type Snapshot = Vec<(String, Vec<(String, u64)>)>;

/// The tally as it stood at **one instant**, or `None` if it moved while being read. Reading the nodes one after
/// another, and each node's labels one after another, is not atomic: a frame being handled meanwhile can be torn
/// across the read (its `frame|` and `done|` counted, its sends not, say). So it is read twice in a row and kept
/// only if the two reads are equal. Every counter only grows, so a label equal in both reads held that value over the
/// whole interval between them, and every label did at the instant the first read ended: the first read *is* the
/// state at that instant (a double collect). A label new in the second read makes the two unequal. The argument
/// needs each counter's increments seen in program order: `Tally::count` is Release and `Tally::snapshot` Acquire.
fn consistent_snapshot(mesh: &Mesh) -> Option<Snapshot> {
    let read = || -> Snapshot {
        mesh.agents.iter().zip(&mesh.tallies).map(|(a, t)| {
            let mut v = t.snapshot();
            v.sort();
            (a.node_id().to_string(), v)
        }).collect()
    };
    let first = read();
    (first == read()).then_some(first)
}

/// Polls until a consistent snapshot satisfies `done`, and returns that snapshot.
async fn settle(mesh: &Mesh, done: impl Fn(&Snapshot) -> bool) -> Option<Snapshot> {
    let mut found = None;
    until(Duration::from_secs(30), || match consistent_snapshot(mesh) {
        Some(snap) if done(&snap) => { found = Some(snap); true }
        _ => false,
    }).await;
    found
}

/// Each node's answer to one slot's proposal, decided at `decided`, read where it was emitted (a frame entering its
/// origin's shard): its `(bound, legacy, refusal at the decided ballot, refusal at any other)` frames. Only nodes that
/// emitted one appear.
fn answers(per_node: &Snapshot, slot: &str, decided: u64) -> BTreeMap<String, (u64, u64, u64, u64)> {
    let mut out: BTreeMap<String, (u64, u64, u64, u64)> = BTreeMap::new();
    for (node, snap) in per_node {
        for (key, cnt) in snap {
            match key.split('|').collect::<Vec<_>>().as_slice() {
                ["frame", "send", sl, form, _, origin] if *sl == slot && origin == node => {
                    let e = out.entry(node.clone()).or_default();
                    if *form == "bound" { e.0 += cnt; } else { e.1 += cnt; }
                }
                ["frame", "refuse", sl, seen, _, origin] if *sl == slot && origin == node => {
                    let e = out.entry(node.clone()).or_default();
                    if seen.parse::<u64>().ok() == Some(decided) { e.2 += cnt; } else { e.3 += cnt; }
                }
                _ => {}
            }
        }
    }
    out
}

/// A whole answer: both vote forms (`voted`), or one refusal at the decided ballot (`refused`) — #951's case: the
/// listener heard the proposal after its node had recorded the decided floor at that ballot, and `claim` refused it.
/// `None` for anything else: half emitted, which the settle waits out, or a shape the model has no place for — a
/// refusal at another ballot among them, which says something else refused — which it never settles on.
fn answer((bound, legacy, refusal, other): (u64, u64, u64, u64)) -> Option<&'static str> {
    match (bound, legacy, refusal, other) {
        (1, 1, 0, 0) => Some("voted"),
        (0, 0, 1, 0) => Some("refused"),
        _ => None,
    }
}

/// **A refusal counts as an answer only at the decided ballot** (#954's review). A node's `Nack` for the slot at
/// another ballot is not #951's case — the floor refuses at the ballot it records — and is no whole answer, so the
/// settle never takes it. Seen failing first with `answers` reading every refusal as one at the decided ballot.
#[test]
fn a_refusal_at_another_ballot_is_not_an_answer() {
    let snap = |label: &str| -> Snapshot { vec![("p".into(), vec![(label.to_string(), 1)])] };
    let at = |label: &str| answers(&snap(label), "s", 3).get("p").copied().and_then(answer);
    assert_eq!(at("frame|refuse|s|3|individual|p"), Some("refused"), "a refusal at the decided ballot is an answer");
    assert_eq!(at("frame|refuse|s|9|individual|p"), None, "a refusal at a later ballot is not");
    assert_eq!(at("frame|refuse|s|2|individual|p"), None, "a refusal at an earlier ballot is not");
}

/// One case's result, per ballot unless named otherwise.
#[derive(Debug, Clone)]
struct Cost {
    n:           usize,
    g:           usize,
    k:           usize,
    scope:       &'static str,
    /// Every member proposing its own slot at once (`g` proposals in flight), or one ballot at a time.
    concurrent:  bool,
    /// The electorate is the last `g` nodes to start, not the first.
    late:        bool,
    /// Mean number of nodes holding a member as a forwarding target, when the ballots start.
    in_degree:   f64,
    ballots:     usize,
    /// Vote frames emitted (both forms, every voter, the proposer's own listener included).
    votes:       f64,
    /// Of which the proposer's own listener emitted.
    own_votes:   f64,
    /// Refusals of the proposal (a node that heard it after the decision reached it), in the settled snapshot.
    refusals:    f64,
    /// Of which the proposer's own listener's.
    own_refused: f64,
    /// The ballots (by index) whose proposer's own listener refused.
    own_refused_at: Vec<usize>,
    /// Link sends of phase-2 vote frames, every node.
    sends:       f64,
    /// Of which carried the proposer's own votes.
    own_sends:   f64,
    /// Admissions of another node's vote at a node's handler table, every node.
    deliveries:  f64,
    /// Of which at the proposer.
    at_proposer: f64,
    /// Phase-2 vote decodes (one Ed25519 verification each under `[tls]`) by the proposal the vote answers.
    decodes_own: f64,
    /// Phase-2 vote decodes by any other proposal in flight on any node: the cross-talk.
    decodes_other: f64,
    /// `individual_flood_fallbacks` over the run, every node, all kinds.
    fallbacks:   f64,
    /// Sends per vote frame, by ballot: the range across ballots.
    per_vote:    (f64, f64),
}

impl Cost {
    fn sends_per_vote(&self) -> f64 { self.sends / self.votes }
    fn sends_per_remote_vote(&self) -> f64 { (self.sends - self.own_sends) / (self.votes - self.own_votes) }
}

/// Runs `ballots` group proposals in a mesh of `n` with an electorate of `g`, the proposer rotating over the
/// electorate — one at a time, or (`concurrent`) in rounds where every member proposes its own slot at once — and
/// counts every phase-2 vote frame they cost.
///
/// `hold`: a ballot whose proposer's own listener is held (`consensus::hold_proposals`) until the proposal has
/// ended, so it hears its own proposal only after its node decided.
///
/// `Err(Lost)`: in a full mesh, the case never settled and a frame was lost on a counted door while it ran, so its
/// counts are not the model's to judge (see [`Lost`]).
async fn measure(n: usize, g: usize, to_proposer: bool, concurrent: bool, late: bool, ballots: usize, hold: Option<usize>) -> Result<Cost, Lost> {
    let mesh = Mesh::start(n, g, to_proposer, late).await;
    // How many nodes hold each member as a forwarding target: in a freshly formed mesh the first nodes to start are
    // over-represented (each node's active set fills from the peers it learned first, and drifts by one swap a tick).
    let in_degree = mesh.members.iter().map(|&m| {
        let id = mesh.agents[m].node_id();
        mesh.agents.iter().filter(|a| a.peer_list_tx.borrow().contains(id)).count()
    }).sum::<usize>() as f64 / g as f64;
    let k = mycelium_core::config::resolved_fanout(0, 0, n - 1);
    let fallbacks_before: u64 = mesh.agents.iter().map(|a| a.system_stats().individual_flood_fallbacks).sum();
    // Frames lost on the way, every node: a peer writer's accepted and dropped, or a shard's copy no writer took
    // (`dropped_frames`), one of unknown fate (`frames_fate_unknown`), a relay refused by a full or a stopped gossip
    // shard (`SignalDropDoor::ForwardFull`, `ForwardClosed`) — and a relay not made because the signal arrived with its
    // hop budget spent (`relays_hops_spent`; not a loss, but the model's full-mesh shard count assumes every member
    // relays, #953 — a full mesh runs with a budget of `n`, so there it is none, asserted below). The model's counts
    // assume none. A settle that never comes names them, so a frame lost under
    // starvation — a writer SWIM evicted (#868), a shard the load filled — is told apart from a count the model gets wrong.
    let lost = || -> (u64, u64, u64, u64, u64) {
        use mycelium_core::signal::SignalDropDoor;
        mesh.agents.iter().fold((0, 0, 0, 0, 0), |(d, f, r, c, h), a| {
            let (s, sh) = (a.system_stats(), &a.task_ctx.signal_handlers);
            (d + s.dropped_frames, f + s.frames_fate_unknown, r + sh.drops_at(SignalDropDoor::ForwardFull),
             c + sh.drops_at(SignalDropDoor::ForwardClosed), h + sh.relays_hops_spent())
        })
    };
    let lost_before = lost();
    // Named beside the doors when a case is not measured, not counted toward them (#1012's review, M4): a writer's
    // frames dropped as it was evicted (a subset of `dropped_frames`), and writes that made no progress within
    // `peer_write_stall_timeout_ms` (events, whose frames are counted on the doors).
    let causes = || -> (u64, u64) {
        mesh.agents.iter().fold((0, 0), |(e, st), a| {
            let s = a.system_stats();
            (e + s.frames_dropped_on_evict, st + s.outbound_stalls)
        })
    };
    let causes_before = causes();
    let tag = format!("{}{}{}", if to_proposer { "ind" } else { "grp" }, if concurrent { "c" } else { "s" }, if late { "l" } else { "e" });
    // Each ballot's slot, proposer and decided ballot.
    let mut slots: Vec<(String, String, u64)> = Vec::new();
    let round = if concurrent { g } else { 1 };
    let mut b = 0;
    while b < ballots {
        let this_round: Vec<(usize, String)> = (b..(b + round).min(ballots))
            .map(|i| (mesh.members[i % g], format!("votecost/{tag}/{n}/{g}/{i}")))
            .collect();
        // The held ballot's proposer listens for nothing until its proposal ends (committed on the remote votes and
        // its own claim): then its listener hears the proposal with the decision already recorded on its node.
        let held: Vec<crate::consensus::ProposalHoldGuard> = this_round.iter().enumerate()
            .filter(|(j, _)| hold == Some(b + j))
            .map(|(_, (proposer, slot))| crate::consensus::hold_proposals(mesh.agents[*proposer].node_id(), slot))
            .collect();
        let handles: Vec<_> = this_round.iter().map(|(proposer, slot)| {
            let (a, slot) = (Arc::clone(&mesh.agents[*proposer]), slot.clone());
            tokio::spawn(async move {
                a.consensus().group_propose(GROUP, &slot, Bytes::from(slot.clone()), ConsensusConfig::default()).await
            })
        }).collect();
        let mut results = Vec::new();
        for h in handles { results.push(h.await.expect("the proposal task")); }
        // The hold engaged (its listener reached the proposal) before it is released.
        for guard in held {
            let engaged = until(Duration::from_secs(10), || guard.reached() >= 1).await;
            assert!(engaged, "N={n} g={g} {tag}: the held listener never reached its proposal");
        }
        for ((proposer, slot), res) in this_round.into_iter().zip(results) {
            let ConsensusResult::Committed { ballot, .. } = res else {
                let mut c: Vec<_> = mesh.counts().into_iter().filter(|(k, _)| k.contains("other|")).collect();
                c.sort();
                panic!("N={n} g={g} {tag} {slot}: {res:?}; other consensus traffic: {c:#?}");
            };
            slots.push((slot, mesh.agents[proposer].node_id().to_string(), ballot));
        }
        b += round;
    }
    // Structural end, per slot:
    // - every node that answered the proposal has answered whole: both vote forms, or a refusal (`answer`);
    // - the proposer's own listener has answered — it hears every proposal of its node, and answers after the
    //   decision too, with a refusal (#951: the settle read the tally before it, and missed its two votes). Its answer
    //   is counted where it is emitted, on the proposer's node, so no frame lost in transit can withhold it. Another
    //   member's late answer is not waited for (the quorum's are in, at the proposer): a frame lost on the wire
    //   under starvation would leave the conditions below unmet for good (#951's after-loop, at a load average of 200);
    // - every vote frame a node other than the proposer emitted was admitted at the proposer;
    // - under `Group`, every frame was admitted at every other member: admissions = emitted × (g − 1);
    // - every frame that entered a shard has left it (`done|` = `frame|`: its sends are all counted);
    // - in a full mesh, every frame entered the shard of every node that handles it: all `n` under `Group`; the
    //   origin and the proposer under `Individual`.
    // A partial mesh has no such closed form (a `Group` frame need not reach every member), so there the `Group`
    // admissions and the shard totals are not required, and the tally is then read once it stops moving.
    let full_mesh = n == g;
    let settled = |per_node: &Snapshot, require_group: bool| {
        slots.iter().all(|(slot, p, decided)| {
            if !answered_whole(per_node, slot, p, *decided) { return false; }
            let SlotCounts { emitted, emitted_remote, at_p, admitted, entered, done } = slot_counts(per_node, slot, p);
            let group_ok = !require_group || to_proposer || admitted == emitted * (g as u64 - 1);
            let shards_ok = !full_mesh
                || entered == if to_proposer { emitted + emitted_remote } else { emitted * n as u64 };
            emitted_remote > 0 && at_p >= emitted_remote && group_ok && entered == done && shards_ok
        })
    };
    // Every condition is read on a snapshot that is the tally's state at one instant (`consistent_snapshot`), and the
    // figures below are computed from that same snapshot, never from a later read. A member that answers after the
    // commit — votes, if the decision has not reached its node yet, or refuses, if it has — is then either wholly in it,
    // with every consequence the conditions demand, or wholly outside it; the proposer's own answer is always in it.
    let mut settled_on = settle(&mesh, |snap| settled(snap, true)).await;
    if full_mesh {
        // The model's precondition, held by construction (`Mesh::start`'s hop budget of `n`): no relay ran out of it.
        assert_eq!(lost().4, lost_before.4, "N={n} g={g} {tag}: a relay spent its hop budget in a full mesh with a \
            budget of n");
        // A case that never settled while frames were lost on a counted door: a lost vote frame is never admitted, so
        // the settle cannot hold. That is the product's promise under starvation — the frame is counted, not delivered
        // (a write to a peer that fails drops the writer's queue through its reconnect backoff; a writer that stops
        // drops what it held), and the ballot commits on the quorum's votes — not a count the model gets wrong: the
        // case is reported, not measured. But only when the loss explains the failure (#1012's review, S1): read on a
        // final consistent snapshot, every unmet condition must be a shortfall — a loss makes counts short, never in
        // excess — and the frames short must be no more than the frames lost. An excess (a relay copy or a send the
        // model does not have), an incomplete answer, or a frame stuck in a shard fails as before, whatever was lost.
        // A case that settled is measured whatever was lost: under load other traffic loses frames in about one case
        // in 25 (measured 2026-12-15: 21 of 480, every one settled and every one the model's).
        let now = lost();
        let doors = (now.0 - lost_before.0, now.1 - lost_before.1, now.2 - lost_before.2, now.3 - lost_before.3);
        let lost_frames = doors.0 + doors.1 + doors.2 + doors.3;
        if settled_on.is_none() && lost_frames > 0 {
            let last = final_snapshot(&mesh).await;
            let explained = last.as_ref().ok_or_else(|| "no consistent snapshot".to_string())
                .and_then(|snap| shortfall(snap, &slots, to_proposer, n, g));
            if let Ok(short) = explained
                && short <= lost_frames
            {
                let scope = if to_proposer { "individual" } else { "group" };
                let c = causes();
                let lost = Lost {
                    g, scope, short,
                    dropped: doors.0, fate_unknown: doors.1, shard_full: doors.2, shard_stopped: doors.3,
                    dropped_on_evict: c.0 - causes_before.0, outbound_stalls: c.1 - causes_before.1,
                };
                report_not_measured(&format!("N={n} g={g} {tag}"), &lost);
                mesh.stop().await;
                return Err(lost);
            }
            panic!("N={n} g={g} {tag}: the votes never settled, and the {lost_frames} frame(s) lost on counted doors \
                ({doors:?}) do not explain it: {explained:?} (frames short, or why not a shortfall): {:?}", mesh.counts());
        }
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: the votes never settled (frames dropped, of unknown fate, relays \
            refused by a full shard, by a stopped shard, not made with the hop budget spent: {:?} before the ballots, {:?} \
            now): {:?}", lost_before, lost(), mesh.counts());
    } else if settled_on.is_none() {
        // A partial mesh: a `Group` frame that missed a member is not waited for further.
        settled_on = settle(&mesh, |snap| settled(snap, false)).await;
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: not every vote reached its proposer: {:?}", mesh.counts());
    }
    if !full_mesh {
        // A relay's frame can still be on the wire between two shards, where no counter sees it: read the tally once
        // it stops moving, and settle again on a consistent snapshot of it.
        let mut last = mesh.counts();
        let mut stable = 0;
        while stable < 5 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let now = mesh.counts();
            if now == last { stable += 1; } else { stable = 0; last = now; }
        }
        settled_on = settle(&mesh, |snap| settled(snap, false)).await;
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: the tally never settled: {:?}", mesh.counts());
    }
    let fallbacks_after: u64 = mesh.agents.iter().map(|a| a.system_stats().individual_flood_fallbacks).sum();

    let per_node = settled_on.expect("a settled snapshot");
    let mut t = [0u64; 8]; // votes, own_votes, sends, own_sends, deliveries, at_proposer, decodes_own, decodes_other
    let mut per_ballot = Vec::new();
    let mut scope_seen = std::collections::BTreeSet::new();
    let (mut refusals, mut own_refused_at) = (0u64, Vec::new());
    for (i, (slot, p, decided)) in slots.iter().enumerate() {
        for (node, a) in answers(&per_node, slot, *decided) {
            if answer(a) == Some("refused") {
                refusals += 1;
                if &node == p { own_refused_at.push(i); }
            }
        }
        let (mut v, mut s) = (0u64, 0u64);
        for (node, snap) in &per_node {
            for (key, cnt) in snap {
                let parts: Vec<&str> = key.split('|').collect();
                match parts.as_slice() {
                    // A frame entering its origin's own shard is its emission.
                    ["frame", "send", sl, _, _, origin] if sl == slot && origin == node => {
                        v += cnt;
                        if origin == p { t[1] += cnt; }
                    }
                    ["send", sl, _, scope, origin] if sl == slot => {
                        s += cnt;
                        scope_seen.insert(scope.to_string());
                        if origin == p { t[3] += cnt; }
                    }
                    ["deliver", sl, _, receiver, _] if sl == slot => {
                        t[4] += cnt;
                        if receiver == p { t[5] += cnt; }
                    }
                    ["decode", sl, _, decoder] if sl == slot => {
                        if decoder == p { t[6] += cnt; } else { t[7] += cnt; }
                    }
                    _ => {}
                }
            }
        }
        t[0] += v;
        t[2] += s;
        per_ballot.push(s as f64 / v as f64);
    }
    if std::env::var("MYCELIUM_VOTE_COST_DUMP").is_ok() {
        for (node, snap) in &per_node {
            let mut v = snap.clone();
            v.sort();
            eprintln!("NODE {node}: {v:?}");
        }
    }
    let scope = if to_proposer { "individual" } else { "group" };
    assert!(scope_seen.iter().all(|s| s == scope), "N={n} g={g}: vote frames went at {scope_seen:?}, not {scope}");
    mesh.stop().await;
    let b = ballots as f64;
    let f = |x: u64| x as f64 / b;
    Ok(Cost {
        n, g, k, scope, concurrent, late, in_degree, ballots,
        votes: f(t[0]), own_votes: f(t[1]), refusals: f(refusals), own_refused: f(own_refused_at.len() as u64), own_refused_at,
        sends: f(t[2]), own_sends: f(t[3]),
        deliveries: f(t[4]), at_proposer: f(t[5]), decodes_own: f(t[6]), decodes_other: f(t[7]),
        fallbacks: f(fallbacks_after - fallbacks_before),
        per_vote: (
            per_ballot.iter().cloned().fold(f64::INFINITY, f64::min),
            per_ballot.iter().cloned().fold(0.0, f64::max),
        ),
    })
}

/// A full-mesh case not measured: it never settled, frames were lost on a counted door while it ran, and the loss
/// explains every unmet condition ([`shortfall`]). Every count is over the case, every node.
#[derive(Debug, Clone)]
#[allow(dead_code)] // read through `Debug`
struct Lost {
    g:     usize,
    scope: &'static str,
    /// Frames the final snapshot is short of the model (≤ the frames lost on the four doors below).
    short: u64,
    /// The doors: `dropped_frames`, `frames_fate_unknown`, relays refused by a full shard, by a stopped shard.
    dropped:       u64,
    fate_unknown:  u64,
    shard_full:    u64,
    shard_stopped: u64,
    /// Named beside them as likely causes (M4): frames dropped as a writer was evicted (within `dropped`), and writes
    /// that made no progress within `peer_write_stall_timeout_ms`.
    dropped_on_evict: u64,
    outbound_stalls:  u64,
}

/// Per-slot tallies the settle and [`shortfall`] read.
struct SlotCounts {
    /// Vote frames entering their origin's own shard (emissions), and of those, by a node other than the proposer.
    emitted:        u64,
    emitted_remote: u64,
    /// Admissions of another node's vote: at the proposer, and at any node.
    at_p:           u64,
    admitted:       u64,
    /// Frames entering any node's shard, and frames whose handling there ended.
    entered:        u64,
    done:           u64,
}

fn slot_counts(per_node: &Snapshot, slot: &str, p: &str) -> SlotCounts {
    let mut c = SlotCounts { emitted: 0, emitted_remote: 0, at_p: 0, admitted: 0, entered: 0, done: 0 };
    for (node, snap) in per_node {
        for (key, cnt) in snap {
            match key.split('|').collect::<Vec<_>>().as_slice() {
                ["frame", "send", sl, _, _, origin] if *sl == slot => {
                    c.entered += cnt;
                    if origin == node {
                        c.emitted += cnt;
                        if *origin != p { c.emitted_remote += cnt; }
                    }
                }
                ["done", "send", sl, ..] if *sl == slot => c.done += cnt,
                ["deliver", sl, _, receiver, _] if *sl == slot => {
                    c.admitted += cnt;
                    if *receiver == p { c.at_p += cnt; }
                }
                _ => {}
            }
        }
    }
    c
}

/// Every node that answered `slot`'s proposal answered whole, the proposer's own listener among them. Answers are
/// counted where they are emitted, so no frame lost in transit can leave one incomplete.
fn answered_whole(per_node: &Snapshot, slot: &str, p: &str, decided: u64) -> bool {
    let answered = answers(per_node, slot, decided);
    answered.values().all(|a| answer(*a).is_some()) && answered.contains_key(p)
}

/// A full mesh's unmet settle, read as a loss: `Ok(frames short)` when every unmet condition of every slot is a
/// shortfall (#1012's review, S1), `Err(why not)` when anything is an excess, a misroute, or cannot come from a lost
/// frame. Judged **per vote frame and per node**, not on totals (#1012's review, round 2): a vote frame is
/// `(origin, form)`, emitted once (a whole answer), and the model names exactly where it goes —
/// - under `Individual`, into its origin's shard and, if the origin is not the proposer `p`, into `p`'s shard and
///   admitted at `p`, nowhere else;
/// - under `Group`, into every node's shard and admitted at every member but its origin, once each.
///
/// A shard entry or an admission anywhere else, or more than once anywhere, is an `Err`: so a regression that routes a
/// vote to the wrong member cannot net against a loss in the totals, nor one member's double admission against
/// another's miss. A lost frame is a link copy that never reached its receiver: that receiver is short the frame's
/// entry and admission. The case is short by the number of (frame, receiver) pairs missing — at least one lost copy
/// each — which the caller requires be no more than the frames lost on the counted doors.
fn shortfall(per_node: &Snapshot, slots: &[(String, String, u64)], to_proposer: bool, n: usize, g: usize) -> Result<u64, String> {
    use std::collections::BTreeMap;
    let nodes: Vec<&str> = per_node.iter().map(|(node, _)| node.as_str()).collect();
    if nodes.len() != n || n != g { return Err(format!("not a full mesh of {g}: {} nodes", nodes.len())); }
    let mut short = 0u64;
    for (slot, p, decided) in slots {
        if !answered_whole(per_node, slot, p, *decided) { return Err(format!("{slot}: an answer is incomplete")); }
        let SlotCounts { emitted_remote, entered, done, .. } = slot_counts(per_node, slot, p);
        if emitted_remote == 0 { return Err(format!("{slot}: no remote vote emitted")); }
        if entered != done { return Err(format!("{slot}: {entered} frames entered a shard, {done} left it")); }
        // Per frame `(origin, form)`: where it entered a shard, and where it was admitted, by node.
        let mut emitted: BTreeMap<(&str, &str), u64> = BTreeMap::new();
        let mut entries: BTreeMap<(&str, &str, &str), u64> = BTreeMap::new();
        let mut admits: BTreeMap<(&str, &str, &str), u64> = BTreeMap::new();
        for (node, snap) in per_node {
            for (key, cnt) in snap {
                match key.split('|').collect::<Vec<_>>().as_slice() {
                    ["frame", "send", sl, form, _, origin] if *sl == slot => {
                        if origin == node { *emitted.entry((*origin, *form)).or_default() += cnt; }
                        *entries.entry((*origin, *form, node.as_str())).or_default() += cnt;
                    }
                    ["deliver", sl, form, receiver, sender] if *sl == slot => {
                        *admits.entry((*sender, *form, *receiver)).or_default() += cnt;
                    }
                    _ => {}
                }
            }
        }
        let receivers = |origin: &str| -> Vec<&str> {
            if to_proposer {
                if origin == p.as_str() { vec![] } else { vec![p.as_str()] }
            } else {
                nodes.iter().copied().filter(|n| *n != origin).collect()
            }
        };
        for (&(origin, form, node), &c) in &entries {
            let Some(&e) = emitted.get(&(origin, form)) else {
                return Err(format!("{slot}: {origin}'s {form} vote entered {node}'s shard, never emitted"));
            };
            if node != origin && !receivers(origin).contains(&node) {
                return Err(format!("{slot}: {origin}'s {form} vote entered {node}'s shard, which the model does not route it to"));
            }
            if c > e { return Err(format!("{slot}: {origin}'s {form} vote entered {node}'s shard {c} times, emitted {e}")); }
        }
        for (&(origin, form, node), &c) in &admits {
            let Some(&e) = emitted.get(&(origin, form)) else {
                return Err(format!("{slot}: {origin}'s {form} vote admitted at {node}, never emitted"));
            };
            if !receivers(origin).contains(&node) {
                return Err(format!("{slot}: {origin}'s {form} vote admitted at {node}, which the model does not route it to"));
            }
            if c > e { return Err(format!("{slot}: {origin}'s {form} vote admitted at {node} {c} times, emitted {e}")); }
        }
        for (&(origin, form), &e) in &emitted {
            for r in receivers(origin) {
                let entered = entries.get(&(origin, form, r)).copied().unwrap_or(0);
                let admitted = admits.get(&(origin, form, r)).copied().unwrap_or(0);
                short += (e - entered).max(e - admitted);
            }
        }
    }
    if short == 0 { return Err("no condition is short: the settle failed on something no loss explains".into()); }
    Ok(short)
}

/// A synthetic full-mesh snapshot of `g = n = 3` (`p` proposes slot `s`, decided at ballot 3), from `(node, label)`
/// rows, each counted once; each node's `done|` count matches its shard entries, so only the routing is under test.
fn synthetic(rows: &[(&str, String)]) -> Snapshot {
    ["p", "a", "b"].iter().map(|node| {
        let mut v: Vec<(String, u64)> = Vec::new();
        for (_, label) in rows.iter().filter(|(n, _)| n == node) {
            match v.iter_mut().find(|(l, _)| l == label) { Some((_, c)) => *c += 1, None => v.push((label.clone(), 1)) }
        }
        let entered: u64 = v.iter().filter(|(l, _)| l.starts_with("frame|send|")).map(|(_, c)| c).sum();
        if entered > 0 { v.push(("done|send|s|x".into(), entered)); }
        (node.to_string(), v)
    }).collect()
}

/// The model's rows for every vote frame of slot `s`, less those `drop` names (`(origin, form, receiver)`).
fn model_rows(to_proposer: bool, drop: &[(&str, &str, &str)]) -> Vec<(&'static str, String)> {
    let scope = if to_proposer { "individual" } else { "group" };
    let mut rows = Vec::new();
    for origin in ["p", "a", "b"] {
        for form in ["bound", "legacy"] {
            rows.push((origin, format!("frame|send|s|{form}|{scope}|{origin}")));
            let receivers: Vec<&'static str> = if to_proposer {
                if origin == "p" { vec![] } else { vec!["p"] }
            } else {
                ["p", "a", "b"].into_iter().filter(|r| *r != origin).collect()
            };
            for r in receivers {
                if drop.contains(&(origin, form, r)) { continue; }
                rows.push((r, format!("frame|send|s|{form}|{scope}|{origin}")));
                rows.push((r, format!("deliver|s|{form}|{r}|{origin}")));
            }
        }
    }
    rows
}

fn slots() -> Vec<(String, String, u64)> { vec![("s".into(), "p".into(), 3)] }

/// `shortfall` reads a pure loss as one: one frame missing at its receiver under `Individual`, two under `Group`
/// (one member missing both of a voter's frames). The controls for the three below.
#[test]
fn shortfall_counts_a_pure_loss() {
    assert_eq!(shortfall(&synthetic(&model_rows(true, &[("a", "legacy", "p")])), &slots(), true, 3, 3), Ok(1));
    assert_eq!(shortfall(&synthetic(&model_rows(false, &[("a", "bound", "b"), ("a", "legacy", "b")])), &slots(), false, 3, 3), Ok(2));
}

/// **A misroute is not a loss** (#1012's review, round 2). Under `Individual`, `a`'s legacy vote routed to `b`
/// instead of `p`: the shard-entry and admission totals are the model's, only `p` is short. Seen failing first on the
/// totals-only `shortfall`: `Ok(1)`, so a counted loss nearby waived a broken route.
#[test]
fn shortfall_refuses_a_vote_routed_to_the_wrong_member() {
    let mut rows = model_rows(true, &[("a", "legacy", "p")]);
    rows.push(("b", "frame|send|s|legacy|individual|a".into()));
    rows.push(("b", "deliver|s|legacy|b|a".into()));
    let got = shortfall(&synthetic(&rows), &slots(), true, 3, 3);
    assert!(got.is_err(), "a misrouted vote read as a loss: {got:?}");
}

/// An excess hidden behind a shortfall: `a`'s bound vote enters `p`'s shard twice, `b`'s legacy vote not at all. The
/// totals balance. Seen failing first on the totals-only `shortfall`: `Ok(1)`.
#[test]
fn shortfall_refuses_an_excess_hidden_behind_a_shortfall() {
    let mut rows = model_rows(true, &[("b", "legacy", "p")]);
    rows.push(("p", "frame|send|s|bound|individual|a".into()));
    let got = shortfall(&synthetic(&rows), &slots(), true, 3, 3);
    assert!(got.is_err(), "an excess netted against a shortfall: {got:?}");
}

/// Under `Group`, one member's double admission cannot net against another's miss: `b` admits `a`'s bound vote twice,
/// `p` never. Seen failing first on the totals-only `shortfall`: `Ok(1)`.
#[test]
fn shortfall_refuses_a_group_double_admission_beside_a_miss() {
    let mut rows = model_rows(false, &[]);
    rows.retain(|(n, l)| !(*n == "p" && l == "deliver|s|bound|p|a"));
    rows.push(("b", "deliver|s|bound|b|a".into()));
    let got = shortfall(&synthetic(&rows), &slots(), false, 3, 3);
    assert!(got.is_err(), "a double admission netted against a miss: {got:?}");
}

/// The tally's state at one instant once the settle has given up, read until two reads agree (a bounded wait: the
/// counters only grow, and with nothing left in flight they stop).
async fn final_snapshot(mesh: &Mesh) -> Option<Snapshot> {
    let mut found = None;
    until(Duration::from_secs(5), || { found = consistent_snapshot(mesh); found.is_some() }).await;
    found
}

/// A case not measured, made visible where a passing test's output is not (#1012's review, S3; libtest captures it):
/// written to the process's own stdout, uncaptured, as a GitHub `::warning::` line, and — when the step has a summary
/// (`GITHUB_STEP_SUMMARY`) — appended there, in the form `scripts/ci-retest.sh` gives a flake.
fn report_not_measured(case: &str, lost: &Lost) {
    use std::io::Write;
    let msg = format!("{case}: not measured, {lost:?}. Frames lost on a counted door explain why the votes never \
        settled; the case's counts are not the model's to judge (docs/design/consensus-votes-individual.md §6.1).");
    // A leading newline: under `--test-threads=1` (and `ci-retest.sh`'s `--exact` retry) libtest has printed
    // "test … ... " on this line already, and a workflow command must start its own.
    let _ = writeln!(std::io::stdout(), "\n::warning title=VOTE-COST CASE NOT MEASURED::{msg}");
    if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY")
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(path)
    {
        let _ = writeln!(f, "⚠️ **NOT MEASURED**: `consensus_vote_cost_tests` {case} — {lost:?}");
    }
}

/// `vote_sends_in_a_full_mesh_are_the_models`' bound: the most of its six cases that may go unmeasured for a lost
/// frame ([`Lost`]). A case that loses a vote frame needs a starved node: under load a write to a live peer fails now
/// and then, and the writer drops what it had queued through its reconnect backoff. Seen once (four frames dropped, a
/// builder's run beside the full lib suite, 2026-12-15) and not in 303 runs here beside the suite and 20–30 CPU
/// burners (load average up to 295), so a per-case rate p well under 1 %: P(≥ 2 of 6) ≈ 15p² < 0.15 %. A product
/// change that loses a vote frame on every case fails here. Each test states its own bound (S2).
const FULL_MESH_LOST_CASES_MAX: usize = 1;

/// The measured cases of `results`, failing when more than `max_lost` were not measured.
#[track_caller]
fn measured(results: Vec<Result<Cost, Lost>>, max_lost: usize) -> Vec<Cost> {
    let lost: Vec<&Lost> = results.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(lost.len() <= max_lost, "{} of {} cases lost a frame, more than {max_lost}: {lost:?}",
        lost.len(), results.len());
    results.into_iter().filter_map(Result::ok).collect()
}

/// Per-ballot means are ratios of whole counts: equal within rounding.
#[track_caller]
fn assert_close(left: f64, right: f64, what: impl std::fmt::Display) {
    assert!((left - right).abs() < 1e-9, "{what}\n  left: {left}\n right: {right}");
}

fn print_table(rows: &[Cost]) {
    eprintln!("| N | k | g | electorate (in-degree) | scope | ballots | in flight | vote frames | sends | sends/frame (by ballot) | \
               sends/remote frame | deliveries (at proposer) | decodes own + other | flood fallbacks | refusals (own) |");
    eprintln!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for c in rows {
        eprintln!("| {} | {} | {} | {} ({:.1}) | {} | {} | {} | {:.1} | {:.1} | {:.2} ({:.2}–{:.2}) | {:.2} | {:.1} ({:.1}) | {:.1} + {:.1} | {:.1} | {:.2} ({:.2}) |",
            c.n, c.k, c.g, if c.late { "last" } else { "first" }, c.in_degree, c.scope, c.ballots, if c.concurrent { c.g } else { 1 }, c.votes, c.sends,
            c.sends_per_vote(), c.per_vote.0, c.per_vote.1, c.sends_per_remote_vote(),
            c.deliveries, c.at_proposer, c.decodes_own, c.decodes_other, c.fallbacks, c.refusals, c.own_refused);
    }
}

/// **Full mesh, `N = g`: the counts are the model's.** Under `Group`, each vote frame costs `(g − 1)²` link sends
/// (the voter to the `g − 1` others, each of them on to the `g − 2` it is not the origin of), and every other member
/// admits it. Under `Individual(proposer)` a remote voter's frame costs one send, the proposer's own costs none, and
/// only the proposer admits. Every member answers each proposal once — the proposer's own listener too, over the wire
/// — so a ballot's vote frames number up to `2g`, not the note's `2(g − 1)`: a member that hears the proposal only
/// after the decision reached its node refuses it instead (`assert_the_model`; #951). That is the exception: across
/// the run's 30 ballots the proposer's own listener votes on all but at most 5 of them (`assert_own_votes_carried`), so
/// the figure is `2g`, not `2(g − 1)`. The decodes the proposer makes are not pinned: it stops reading at quorum.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vote_sends_in_a_full_mesh_are_the_models() {
    let mut results = Vec::new();
    for g in [3usize, 5, 7] {
        for to_proposer in [false, true] {
            results.push(measure(g, g, to_proposer, false, false, g, None).await);
        }
    }
    let rows = measured(results, FULL_MESH_LOST_CASES_MAX);
    for c in &rows { assert_the_model(c); }
    print_table(&rows);
    assert_own_votes_carried(&rows);
}

/// The most ballots of a run's 30 on which the proposer's own listener may refuse instead of voting.
///
/// Measured under heavy load (#954's review: 156 runs, four parallel loops with CPU burners, load average 61–144): no
/// own refusal in 129 runs, one in 25, two in 2. That is 29 refusals in 4 680 ballots, a rate p ≈ 0.0062 per ballot.
/// With 30 independent ballots, P(≥ 6 refusals) = Σ_{k≥6} C(30,k) p^k (1−p)^(30−k) ≈ 3e-8, so this bound does not
/// flake. A listener late on a quarter of its ballots (p = 0.25) passes only with P(≤ 5) ≈ 0.20. One held on every
/// ballot refuses on all 30.
const OWN_REFUSALS_MAX: usize = 5;

/// **The proposer's own listener votes on most ballots.** `assert_the_model` lets it refuse on any one ballot (#951's
/// interleaving, a listener that ran late); this bounds how often, over the whole run, so that a listener that never
/// votes — the note's `2(g − 1)` the measurement exists to refute — fails here (seen failing first with every ballot
/// held: 30 of 30 refused).
#[track_caller]
fn assert_own_votes_carried(rows: &[Cost]) {
    let ballots: usize = rows.iter().map(|c| c.ballots).sum();
    let refused: usize = rows.iter().map(|c| c.own_refused_at.len()).sum();
    eprintln!("own refusals: {refused} of {ballots} ballots");
    assert!(refused <= OWN_REFUSALS_MAX,
        "the proposer's own listener refused on {refused} of {ballots} ballots, more than {OWN_REFUSALS_MAX}: {:?}",
        rows.iter().map(|c| (c.g, c.scope, c.own_refused_at.clone())).collect::<Vec<_>>());
}

/// **The proposer's own listener hears its proposal after its node decided.** The proposer counts itself and needs
/// only `⌊g/2⌋` remote votes; its own listener answers the proposal from its queue, like any member's. Hold that
/// listener (ballot 1 of 3, `g` = 3, both scopes) until the proposal has committed on one remote vote, as a busy
/// runtime does now and then (`vote_sends_in_a_full_mesh_are_the_models`' flake, #951): the listener then reads the
/// decided floor its node recorded at the same ballot, and refuses (`claim`'s `ballot > floor`) — a `Nack` to itself,
/// no vote. The model holds with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_proposers_own_listener_that_hears_its_proposal_after_the_decision_refuses_it() {
    let mut results = Vec::new();
    for to_proposer in [false, true] {
        results.push(measure(3, 3, to_proposer, false, false, 3, Some(1)).await);
    }
    // Two cases, and never seen to lose a frame: any loss fails it (#1012's review, S2).
    for c in measured(results, 0) {
        assert!(c.own_refused_at.contains(&1), "{}: the held listener refused ballot 1: {c:?}", c.scope);
        assert_the_model(&c);
    }
}

/// The full mesh's model, for one case.
#[track_caller]
fn assert_the_model(c: &Cost) {
    let (g, to_proposer) = (c.g, c.scope == "individual");
    let gf = g as f64;
    // The proposer's own listener answers its proposal once (the settle waits for it): both vote forms, or a refusal
    // when its node decided first. It hears the proposal from its queue, and the proposer counts itself, so `⌊g/2⌋`
    // remote votes can decide before it — then `claim` refuses at the decided floor (#951; until then this pinned
    // `own_votes == 2`).
    assert_close(c.own_votes, 2.0 * (1.0 - c.own_refused),
        format!("g={g} {}: the proposer's own listener votes both forms unless it refused: {c:?}", c.scope));
    let remote = c.votes - c.own_votes;
    assert!(remote >= 2.0 * (gf / 2.0).floor(), "g={g} {}: a quorum's remote votes at least: {c:?}", c.scope);
    if to_proposer {
        assert_close(c.sends, remote, format!("g={g} individual: one send per remote vote frame: {c:?}"));
        assert_eq!(c.own_sends, 0.0, "g={g} individual: the proposer's own vote stays on its node: {c:?}");
        assert_close(c.deliveries, remote, format!("g={g} individual: only the proposer admits: {c:?}"));
        assert_close(c.at_proposer, remote, format!("g={g} individual: only the proposer admits: {c:?}"));
        assert_eq!(c.fallbacks, 0.0, "g={g} individual: a full mesh has a direct route: {c:?}");
    } else {
        assert_close(c.sends, c.votes * (gf - 1.0).powi(2), format!("g={g} group: (g − 1)² sends per vote frame: {c:?}"));
        assert_close(c.deliveries, c.votes * (gf - 1.0), format!("g={g} group: every other member admits every frame: {c:?}"));
    }
    if to_proposer {
        // Under `Group` a late vote for the last ballot can reach the next ballot's proposer while its
        // proposal is in flight, and is decoded there (measured: up to 1.4 a ballot at g = 7); under
        // `Individual` it reaches only its own proposer, whose proposal has ended.
        assert_eq!(c.decodes_other, 0.0, "g={g} individual: no other proposal decodes a vote: {c:?}");
    }
}

/// **The measurement** (`#[ignore]`: run by hand; its figures are in the design note's § Measured). A full mesh of
/// `N = g` and a partial mesh of `MYCELIUM_VOTE_COST_N` nodes (default 30), `g` = 3, 5, 7, both scopes, one ballot
/// in flight and `g` in flight. `MYCELIUM_VOTE_COST_BALLOTS` (default 14) ballots per partial-mesh case.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn measure_vote_cost_in_a_partial_mesh() {
    let n: usize = std::env::var("MYCELIUM_VOTE_COST_N").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
    let ballots: usize = std::env::var("MYCELIUM_VOTE_COST_BALLOTS").ok().and_then(|v| v.parse().ok()).unwrap_or(14);
    let mut rows = Vec::new();
    let full = std::env::var("MYCELIUM_VOTE_COST_SKIP_FULL").is_err();
    let (mut full_cases, mut partial_cases) = (0usize, 0usize);
    for concurrent in [false, true].into_iter().filter(|_| full) {
        for g in [3usize, 5, 7] {
            for to_proposer in [false, true] {
                full_cases += 1;
                match measure(g, g, to_proposer, concurrent, false, 2 * g, None).await {
                    Ok(c) => rows.push(c),
                    Err(lost) => eprintln!("not measured: {lost:?}"),
                }
            }
        }
    }
    let gs: Vec<usize> = std::env::var("MYCELIUM_VOTE_COST_G").ok()
        .map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_else(|| vec![3, 5, 7]);
    for late in [false, true] {
        for concurrent in [false, true] {
            for &g in &gs {
                for to_proposer in [false, true] {
                    let c = measure(n, g, to_proposer, concurrent, late, ballots, None).await
                        .expect("a partial mesh is never reported lost");
                    eprintln!("{c:?}");
                    rows.push(c);
                    partial_cases += 1;
                }
            }
        }
    }
    print_table(&rows);
    // What the table rests on (#1012's review, N7): a full-mesh case that lost a frame is left out of it, named above.
    let full_measured = rows.len() - partial_cases;
    eprintln!("cases measured: full mesh {full_measured} of {full_cases} ({} not measured: a frame lost), partial mesh \
        {partial_cases} of {partial_cases}", full_cases - full_measured);
}
