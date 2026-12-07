//! **What a phase-2 vote costs today, measured** (#874 PR 1; `docs/design/consensus-votes-individual.md` § Measured).
//! Changes no behaviour: two test-only hooks count, per node, the frames its gossip shard hands to peer writers
//! (`agent::tasks::send_tally`) and the consensus messages its engine decodes, each one a signature verification
//! under `[tls]` (`ConsensusEngine::decode_verify`). A tap on `consensus.vote` at every node counts admissions. The
//! measurement's other arm addresses the votes `Individual` to the proposer through a third test-only hook
//! (`consensus::TEST_VOTES_TO_PROPOSER`), not the switch PR 2 adds.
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
use crate::consensus::{consensus_kind, decode_consensus_msg, ConsensusConfig, ConsensusListenerHandle, ConsensusMsg, ConsensusResult, TEST_VOTES_TO_PROPOSER};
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
            let t = Arc::new(Tally { classify_frame, classify_decode, counts: papaya::HashMap::new() });
            TALLIES.pin().insert(ids[i].to_string(), Arc::clone(&t));
            if to_proposer { TEST_VOTES_TO_PROPOSER.pin().insert(ids[i].to_string()); }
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
            TEST_VOTES_TO_PROPOSER.pin().remove(&a.node_id().to_string());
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
async fn measure(n: usize, g: usize, to_proposer: bool, concurrent: bool, late: bool, ballots: usize) -> Cost {
    let mesh = Mesh::start(n, g, to_proposer, late).await;
    // How many nodes hold each member as a forwarding target: in a freshly formed mesh the first nodes to start are
    // over-represented (each node's active set fills from the peers it learned first, and drifts by one swap a tick).
    let in_degree = mesh.members.iter().map(|&m| {
        let id = mesh.agents[m].node_id();
        mesh.agents.iter().filter(|a| a.peer_list_tx.borrow().contains(id)).count()
    }).sum::<usize>() as f64 / g as f64;
    let k = mycelium_core::config::resolved_fanout(0, 0, n - 1);
    let fallbacks_before: u64 = mesh.agents.iter().map(|a| a.system_stats().individual_flood_fallbacks).sum();
    let tag = format!("{}{}{}", if to_proposer { "ind" } else { "grp" }, if concurrent { "c" } else { "s" }, if late { "l" } else { "e" });
    let mut slots: Vec<(String, String)> = Vec::new();
    let round = if concurrent { g } else { 1 };
    let mut b = 0;
    while b < ballots {
        let this_round: Vec<(usize, String)> = (b..(b + round).min(ballots))
            .map(|i| (mesh.members[i % g], format!("votecost/{tag}/{n}/{g}/{i}")))
            .collect();
        let handles: Vec<_> = this_round.iter().map(|(proposer, slot)| {
            let (a, slot) = (Arc::clone(&mesh.agents[*proposer]), slot.clone());
            tokio::spawn(async move {
                a.consensus().group_propose(GROUP, &slot, Bytes::from(slot.clone()), ConsensusConfig::default()).await
            })
        }).collect();
        let mut results = Vec::new();
        for h in handles { results.push(h.await.expect("the proposal task")); }
        for ((proposer, slot), res) in this_round.into_iter().zip(results) {
            if !matches!(res, ConsensusResult::Committed { .. }) {
            let mut c: Vec<_> = mesh.counts().into_iter().filter(|(k, _)| k.contains("other|")).collect();
            c.sort();
            panic!("N={n} g={g} {tag} {slot}: {res:?}; other consensus traffic: {c:#?}");
        }
            slots.push((slot, mesh.agents[proposer].node_id().to_string()));
        }
        b += round;
    }
    // Structural end, per slot:
    // - every vote frame a node other than the proposer emitted was admitted at the proposer (a member that does not
    //   vote — it heard the commit first, say — emits nothing, and is not waited for);
    // - under `Group`, every frame was admitted at every other member: admissions = emitted × (g − 1);
    // - every frame that entered a shard has left it (`done|` = `frame|`: its sends are all counted);
    // - in a full mesh, every frame entered the shard of every node that handles it: all `n` under `Group`; the
    //   origin and the proposer under `Individual`.
    // A partial mesh has no such closed form (a `Group` frame need not reach every member), so there the `Group`
    // admissions and the shard totals are not required, and the tally is then read once it stops moving.
    let full_mesh = n == g;
    let settled = |per_node: &Snapshot, require_group: bool| {
        slots.iter().all(|(slot, p)| {
            let (mut emitted, mut emitted_remote, mut at_p, mut admitted, mut entered, mut done) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
            for (node, snap) in per_node {
                for (key, cnt) in snap {
                    match key.split('|').collect::<Vec<_>>().as_slice() {
                        ["frame", "send", sl, _, _, origin] if sl == slot => {
                            entered += cnt;
                            if origin == node {
                                emitted += cnt;
                                if origin != p { emitted_remote += cnt; }
                            }
                        }
                        ["done", "send", sl, ..] if sl == slot => done += cnt,
                        ["deliver", sl, _, receiver, _] if sl == slot => {
                            admitted += cnt;
                            if receiver == p { at_p += cnt; }
                        }
                        _ => {}
                    }
                }
            }
            let group_ok = !require_group || to_proposer || admitted == emitted * (g as u64 - 1);
            let shards_ok = !full_mesh
                || entered == if to_proposer { emitted + emitted_remote } else { emitted * n as u64 };
            emitted_remote > 0 && at_p >= emitted_remote && group_ok && entered == done && shards_ok
        })
    };
    // Every condition is read on a snapshot that is the tally's state at one instant (`consistent_snapshot`), and the
    // figures below are computed from that same snapshot, never from a later read. A vote a member emits late — the
    // listener still votes after a commit of the same value — is then either wholly in it, with every consequence the
    // conditions demand, or wholly outside it.
    let mut settled_on = settle(&mesh, |snap| settled(snap, true)).await;
    if full_mesh {
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: the votes never settled: {:?}", mesh.counts());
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
    for (slot, p) in &slots {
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
    Cost {
        n, g, k, scope, concurrent, late, in_degree, ballots,
        votes: f(t[0]), own_votes: f(t[1]), sends: f(t[2]), own_sends: f(t[3]),
        deliveries: f(t[4]), at_proposer: f(t[5]), decodes_own: f(t[6]), decodes_other: f(t[7]),
        fallbacks: f(fallbacks_after - fallbacks_before),
        per_vote: (
            per_ballot.iter().cloned().fold(f64::INFINITY, f64::min),
            per_ballot.iter().cloned().fold(0.0, f64::max),
        ),
    }
}

/// Per-ballot means are ratios of whole counts: equal within rounding.
#[track_caller]
fn assert_close(left: f64, right: f64, what: impl std::fmt::Display) {
    assert!((left - right).abs() < 1e-9, "{what}\n  left: {left}\n right: {right}");
}

fn print_table(rows: &[Cost]) {
    eprintln!("| N | k | g | electorate (in-degree) | scope | ballots | in flight | vote frames | sends | sends/frame (by ballot) | \
               sends/remote frame | deliveries (at proposer) | decodes own + other | flood fallbacks |");
    eprintln!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for c in rows {
        eprintln!("| {} | {} | {} | {} ({:.1}) | {} | {} | {} | {:.1} | {:.1} | {:.2} ({:.2}–{:.2}) | {:.2} | {:.1} ({:.1}) | {:.1} + {:.1} | {:.1} |",
            c.n, c.k, c.g, if c.late { "last" } else { "first" }, c.in_degree, c.scope, c.ballots, if c.concurrent { c.g } else { 1 }, c.votes, c.sends,
            c.sends_per_vote(), c.per_vote.0, c.per_vote.1, c.sends_per_remote_vote(),
            c.deliveries, c.at_proposer, c.decodes_own, c.decodes_other, c.fallbacks);
    }
}

/// **Full mesh, `N = g`: the counts are the model's.** Under `Group`, each vote frame costs `(g − 1)²` link sends
/// (the voter to the `g − 1` others, each of them on to the `g − 2` it is not the origin of), and every other member
/// admits it. Under `Individual(proposer)` a remote voter's frame costs one send, the proposer's own costs none, and
/// only the proposer admits. A ballot here has `g` voters — the proposer's own listener votes too, over the wire —
/// so its vote frames number `2g`, not the note's `2(g − 1)`. The decodes the proposer makes are not pinned: it
/// stops reading at quorum.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vote_sends_in_a_full_mesh_are_the_models() {
    let mut rows = Vec::new();
    for g in [3usize, 5, 7] {
        for to_proposer in [false, true] {
            let c = measure(g, g, to_proposer, false, false, g).await;
            let gf = g as f64;
            assert_eq!(c.own_votes, 2.0, "g={g} {}: the proposer's own listener votes both forms: {c:?}", c.scope);
            assert!(c.votes >= 2.0 * ((gf / 2.0).floor() + 1.0), "g={g} {}: a quorum's votes at least: {c:?}", c.scope);
            let remote = c.votes - c.own_votes;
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
            rows.push(c);
        }
    }
    print_table(&rows);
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
    for concurrent in [false, true].into_iter().filter(|_| full) {
        for g in [3usize, 5, 7] {
            for to_proposer in [false, true] {
                rows.push(measure(g, g, to_proposer, concurrent, false, 2 * g).await);
            }
        }
    }
    let gs: Vec<usize> = std::env::var("MYCELIUM_VOTE_COST_G").ok()
        .map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_else(|| vec![3, 5, 7]);
    for late in [false, true] {
        for concurrent in [false, true] {
            for &g in &gs {
                for to_proposer in [false, true] {
                    let c = measure(n, g, to_proposer, concurrent, late, ballots).await;
                    eprintln!("{c:?}");
                    rows.push(c);
                }
            }
        }
    }
    print_table(&rows);
}
