//! **What a phase-2 vote costs today, measured** (#874 PR 1; `docs/design/consensus-votes-individual.md` § Measured).
//! Changes no behaviour: two test-only hooks count, per node, the frames its gossip shard hands to peer writers
//! (`agent::tasks::send_tally`) and the consensus messages its engine decodes, each one a signature verification
//! under `[tls]` (`ConsensusEngine::decode_verify`). A tap on `consensus.vote` at every node counts admissions. The
//! measurement's scope arm keeps the votes at the proposal's scope through a test-only hook
//! (`consensus::TEST_VOTES_AT_PROPOSAL_SCOPE`); until 3.0.0 that was a configuration switch. **The note's figures before
//! 3.0.0 count two frames a vote**, the bound vote and an unbound second form; a node now sends the bound vote alone, so
//! a run of this file reads about half of them.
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

/// A consensus payload's message, read without verifying it: plain, or under `[tls]` the message inside its
/// signed envelope (`SignedConsensusMsg`), which the classifiers read as the engine does before it verifies.
fn decode_any(payload: &Bytes) -> Option<ConsensusMsg> {
    if let Some(m) = decode_consensus_msg(payload) { return Some(m); }
    #[cfg(feature = "tls")]
    {
        let signed: crate::consensus::SignedConsensusMsg = mycelium_core::serde_fixint::from_slice(payload).ok()?;
        decode_consensus_msg(&signed.msg_bytes)
    }
    #[cfg(not(feature = "tls"))]
    None
}

/// A phase-2 vote's form and slot, or `None` for any other consensus message.
fn phase2(payload: &Bytes) -> Option<(&'static str, String)> {
    match decode_any(payload)? {
        ConsensusMsg::VoteForValue { slot, .. } => Some(("bound", slot.to_string())),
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
        && let Some(ConsensusMsg::Nack { slot, seen_ballot }) = decode_any(&payload) {
            return Some(format!("refuse|{slot}|{seen_ballot}|{}|{sender}", scope_label(&scope)));
        }
    match phase2(&payload) {
        Some((form, slot)) => Some(format!("send|{slot}|{form}|{}|{sender}", scope_label(&scope))),
        // Any other consensus message, by kind and variant, for the dump.
        None => {
            let variant = decode_any(&payload).map(|m| {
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

/// Which votes a case measures: at the proposal's scope (`Group`, or `Cluster` for a cluster proposal), or
/// `Individual` to the proposer with the electorate routes PR 3a built, or `Individual` with routes disabled
/// (`consensus::TEST_ROUTE_CAP` = 0: §6.2's baseline, the design note's "no-route arm").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arm { Group, Routes, NoRoutes }

impl Arm {
    fn to_proposer(self) -> bool { self != Arm::Group }
    fn label(self) -> &'static str {
        match self { Arm::Group => "scope", Arm::Routes => "routes", Arm::NoRoutes => "no-route" }
    }
}

/// One case of the measurement: a mesh, an electorate placement, an arm, and the ballots run on it.
#[derive(Clone, Debug)]
struct Cell {
    n:          usize,
    g:          usize,
    arm:        Arm,
    /// Every member proposing its own slot at once (`g` proposals in flight), or one ballot at a time.
    concurrent: bool,
    /// The electorate is the last `g` nodes to start, not the first.
    late:       bool,
    ballots:    usize,
    /// The ballot whose proposer's own listener is held (`a_proposers_own_listener_…`).
    hold:       Option<usize>,
    /// `cluster_propose` over every node, rotating over the first nodes, instead of a group proposal.
    cluster:    bool,
    /// Groups each node is in: 1, or 3 (§8.6's Many-groups cell: `n / g` groups of `g` in each of three partitions;
    /// every group proposes at once in each round, its proposer rotating over its members).
    groups:     usize,
    tls:        bool,
    /// `writer_idle_timeout_secs` on every node.
    idle_secs:  Option<u64>,
    /// The least time from one round's start to the next's (the long run's 200 ballots over 120 s).
    pace:       Option<Duration>,
    /// A wait after each round ends (the sparse cell's 2 s, so every route idles out between ballots).
    gap:        Option<Duration>,
    /// A forced cap on every node's route set (`TEST_ROUTE_CAP`); the no-route arm forces 0 whatever this says.
    route_cap:  Option<usize>,
    /// The first member cannot be dialled (`TEST_CONNECT_PAUSE_MS`) once the writers already up to it are connected.
    undialable: bool,
    /// The second member is shut down and started again mid-run.
    restart:    bool,
    /// Each group declares a verified electorate before the ballots (`declare_electorate`): routes open for an
    /// electorate's proposals, not for a plain roster group's ordinary slots (the maintainer's decision of 2026-12-16).
    /// Off: a roster group, the control where no route opens. A plain group's votes (here, and in a full mesh, which
    /// declares no electorate) are forced `Individual` in an `Individual` arm (`consensus::TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS`),
    /// since a shipped node keeps a plain group's scope (§229).
    electorate: bool,
    /// The routes arm and the no-route arm alternate ballot by ballot on one mesh (the lead's decision for the
    /// Undialable cell): before each no-route ballot every node's cap is 0 and its route set emptied; before each
    /// routes ballot the cap is restored. Mesh drift then falls on both arms alike.
    interleave: bool,
}

impl Cell {
    fn base(n: usize, g: usize, arm: Arm, concurrent: bool, late: bool, ballots: usize) -> Cell {
        Cell {
            n, g, arm, concurrent, late, ballots, hold: None, cluster: false, groups: 1, tls: false, idle_secs: None,
            pace: None, gap: None, route_cap: None, undialable: false, restart: false, electorate: true,
            interleave: false,
        }
    }
    /// The full mesh `N = g` whose counts the model gives exactly.
    fn full_mesh(&self) -> bool { self.n == self.g && !self.cluster && self.groups == 1 }
}

struct Mesh {
    agents:     Vec<Arc<GossipAgent>>,
    cfgs:       Vec<GossipConfig>,
    /// Each group's name and members (indices); for a cluster proposal, one unnamed "group" of every node.
    groups:     Vec<(String, Vec<usize>)>,
    tallies:    Vec<Arc<Tally>>,
    _listeners: Vec<ConsensusListenerHandle>,
    taps:       Vec<tokio::task::JoinHandle<()>>,
    k:          usize,
    tls:        bool,
    electorate: bool,
    /// The nodes' `[persistence]` root (and, under `[tls]`, their certificates' directory), removed at `stop`.
    dirs:       Vec<std::path::PathBuf>,
}

/// A tap on `a` that counts the votes it admits from another node; it never counts toward the kind's fill.
fn spawn_tap(a: &GossipAgent, t: &Arc<Tally>) -> tokio::task::JoinHandle<()> {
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
}

impl Mesh {
    /// `n` nodes on defaults (SWIM on, auto fan-out), each bootstrapped to one earlier node; the electorate (or, for
    /// the Many-groups cell, the groups) join. Ready when every node knows every other, holds its full forwarding set,
    /// sees every roster whole, and, under `[tls]`, holds every other node's key.
    async fn start(cell: &Cell) -> Mesh {
        let (n, g) = (cell.n, cell.g);
        let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
        let ids: Vec<NodeId> = ports.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
        let mut agents = Vec::with_capacity(n);
        let mut tallies = Vec::with_capacity(n);
        let mut cfgs = Vec::with_capacity(n);
        let mut tree = fastrand::Rng::with_seed(874);
        let cert_dir = std::env::temp_dir().join(format!("myc-votecost-{}", ports[0]));
        if cell.tls { let _ = std::fs::remove_dir_all(&cert_dir); }
        let data_dir = std::env::temp_dir().join(format!("myc-votecost-data-{}", ports[0]));
        let _ = std::fs::remove_dir_all(&data_dir);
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
            if cell.full_mesh() { cfg.default_ttl = cfg.default_ttl.max(n as u8); }
            if let Some(s) = cell.idle_secs { cfg.writer_idle_timeout_secs = s; }
            // An electorate member needs `[persistence]` (`acceptor_guard`, detection 1): every node has it, at the
            // default `sync_mode`, so a restarted node comes back with its store.
            if cell.electorate && !cell.cluster && !cell.full_mesh() {
                cfg.persistence = Some(crate::config::PersistenceConfig {
                    // One root per node: under `[tls]` the identity journals sit at the root, one owner each.
                    base_path: data_dir.join(i.to_string()), sync_mode: crate::config::SyncMode::default(), snapshot_wal_threshold: 1_000,
                    snapshot_interval_secs: 3_600, on_unreadable: crate::config::OnUnreadable::Refuse,
                });
            }
            #[cfg(feature = "tls")]
            if cell.tls {
                cfg.tls = Some({
                    let mut t = crate::config::TlsConfig::default();
                    t.auto_cert_dir = cert_dir.clone();
                    t
                });
            }
            let t = Arc::new(Tally { classify_frame, classify_decode, counts: papaya::HashMap::new() });
            TALLIES.pin().insert(ids[i].to_string(), Arc::clone(&t));
            match (cell.arm, cell.route_cap) {
                (Arm::NoRoutes | Arm::Group, _) => { crate::consensus::TEST_ROUTE_CAP.pin().insert(ids[i].to_string(), 0); }
                (_, Some(cap)) => { crate::consensus::TEST_ROUTE_CAP.pin().insert(ids[i].to_string(), cap); }
                _ => {}
            }
            if !cell.arm.to_proposer() {
                crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().insert(ids[i].to_string());
            }
            // A plain group's votes stay at its scope (#874 PR 4, `phase2_vote_scope`). Where this
            // harness runs `Group` ballots on a plain group in an `Individual` arm — the full mesh (PR 1's model, which
            // declares no electorate) and the roster control — it measures the `Individual` address itself, so it
            // forces it there (test-only hook). A cluster cell needs none: `Cluster` votes go `Individual` anyway.
            if !(cell.electorate && !cell.full_mesh()) && !cell.cluster && cell.arm.to_proposer() {
                crate::consensus::TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS.pin().insert(ids[i].to_string());
            }
            tallies.push(t);
            cfgs.push(cfg.clone());
            agents.push(Arc::new(GossipAgent::new(ids[i].clone(), cfg)));
        }
        for a in &agents { a.start().await.unwrap(); }
        // Listeners on every node before any proposal (testing.md § Multi-node consensus tests).
        let listeners = agents.iter().map(|a| a.consensus().start_consensus_listener(ConsensusConfig::default())).collect();
        let taps = agents.iter().zip(&tallies).map(|(a, t)| spawn_tap(a, t)).collect();
        let groups: Vec<(String, Vec<usize>)> = if cell.cluster {
            vec![(String::new(), (0..n).collect())]
        } else if cell.groups == 1 {
            vec![(GROUP.to_string(), if cell.late { (n - g..n).collect() } else { (0..g).collect() })]
        } else {
            // Three partitions of the nodes into groups of `g`, each a seeded shuffle: every node is in three groups,
            // so it hears up to 3(g − 1) proposers, more than `k`.
            assert_eq!(n % g, 0, "the Many-groups cell partitions {n} nodes into groups of {g}");
            let mut out = Vec::new();
            for part in 0..cell.groups {
                let mut order: Vec<usize> = (0..n).collect();
                fastrand::Rng::with_seed(8740 + part as u64).shuffle(&mut order);
                for (j, chunk) in order.chunks(g).enumerate() {
                    out.push((format!("{GROUP}-{part}-{j}"), chunk.to_vec()));
                }
            }
            out
        };
        for (name, members) in groups.iter().filter(|(name, _)| !name.is_empty()) {
            for &m in members { agents[m].mesh().join_group(name.as_str()); }
        }
        let k = mycelium_core::config::resolved_fanout(0, 0, n - 1);
        let electorate = cell.electorate && !cell.cluster && !cell.full_mesh();
        let mut mesh = Mesh { agents, cfgs, groups, tallies, _listeners: listeners, taps, k, tls: cell.tls, electorate: false,
            dirs: vec![data_dir, cert_dir] };
        mesh.ready().await;
        if electorate {
            // Each group's genesis, from its first member, all at once; then every member holds the verified record.
            let declared: Vec<_> = mesh.groups.iter().map(|(name, m)| {
                let (a, name) = (Arc::clone(&mesh.agents[m[0]]), name.clone());
                tokio::spawn(async move { a.declare_electorate(&name, false).await.map(|_| ()) })
            }).collect();
            for (d, (name, _)) in declared.into_iter().zip(&mesh.groups) {
                d.await.expect("the genesis task").unwrap_or_else(|e| panic!("{name}'s electorate was not declared: {e:?}"));
            }
            mesh.electorate = true;
            mesh.ready().await;
        }
        mesh
    }

    /// The structural readiness poll (`start`'s, and after a restart).
    async fn ready(&self) {
        let (n, k) = (self.agents.len(), self.k);
        let ids: Vec<NodeId> = self.agents.iter().map(|a| a.node_id().clone()).collect();
        let ok = until(Duration::from_secs(90), || self.agents.iter().all(|a| {
            a.peers().len() == n - 1
                && a.peer_list_tx.borrow().len() == k
                && self.groups.iter().filter(|(name, _)| !name.is_empty())
                    .all(|(name, m)| a.mesh().group_members(name).len() == m.len())
                && (!self.tls || ids.iter().filter(|id| *id != a.node_id())
                    .all(|id| a.task_ctx.peer_keys.pin().get(id).is_some_and(|key| !key.is_empty())))
        }) && (!self.electorate || self.groups.iter().all(|(name, m)| m.iter().all(|&i| self.agents[i].electorate(name).is_some())))
        ).await;
        assert!(ok, "the mesh of {n} never settled: peers {:?}, forwarding sets {:?} (want {k}), rosters {:?}",
            self.agents.iter().map(|a| a.peers().len()).collect::<Vec<_>>(),
            self.agents.iter().map(|a| a.peer_list_tx.borrow().len()).collect::<Vec<_>>(),
            self.agents.iter().map(|a| self.groups.iter().filter(|(name, _)| !name.is_empty())
                .map(|(name, _)| a.mesh().group_members(name).len()).sum::<usize>()).collect::<Vec<_>>());
    }

    /// Every member, once.
    fn members(&self) -> Vec<usize> {
        let mut m: Vec<usize> = self.groups.iter().flat_map(|(_, m)| m.iter().copied()).collect();
        m.sort_unstable();
        m.dedup();
        m
    }

    /// Shuts node `i` down and starts it again on the same address and configuration (§8.6's Restart cell): a new
    /// listener and tap, its tally kept, its groups re-joined; then waits for the whole mesh to be ready again.
    async fn restart(&mut self, i: usize) {
        self.taps[i].abort();
        self.agents[i].shutdown().await;
        let a = Arc::new(GossipAgent::new(self.agents[i].node_id().clone(), self.cfgs[i].clone()));
        a.start().await.expect("the restarted node binds its address again");
        self._listeners.push(a.consensus().start_consensus_listener(ConsensusConfig::default()));
        self.taps[i] = spawn_tap(&a, &self.tallies[i]);
        for (name, members) in self.groups.iter().filter(|(name, _)| !name.is_empty()) {
            if members.contains(&i) { a.mesh().join_group(name.as_str()); }
        }
        self.agents[i] = a;
        self.ready().await;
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
            crate::consensus::TEST_ROUTE_CAP.pin().remove(&a.node_id().to_string());
            crate::consensus::TEST_VOTES_TO_PROPOSER_ON_PLAIN_GROUPS.pin().remove(&a.node_id().to_string());
            crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().remove(&a.node_id().to_string());
        }
        for a in self.agents { a.shutdown().await; }
        for d in &self.dirs { let _ = std::fs::remove_dir_all(d); }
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
/// origin's shard): its `(vote, refusal at the decided ballot, refusal at any other)` frames. Only nodes that
/// emitted one appear.
fn answers(per_node: &Snapshot, slot: &str, decided: u64) -> BTreeMap<String, (u64, u64, u64)> {
    let mut out: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    for (node, snap) in per_node {
        for (key, cnt) in snap {
            match key.split('|').collect::<Vec<_>>().as_slice() {
                ["frame", "send", sl, _, _, origin] if *sl == slot && origin == node => {
                    out.entry(node.clone()).or_default().0 += cnt;
                }
                ["frame", "refuse", sl, seen, _, origin] if *sl == slot && origin == node => {
                    let e = out.entry(node.clone()).or_default();
                    if seen.parse::<u64>().ok() == Some(decided) { e.1 += cnt; } else { e.2 += cnt; }
                }
                _ => {}
            }
        }
    }
    out
}

/// A whole answer: one vote (`voted`), or one refusal at the decided ballot (`refused`) — #951's case: the
/// listener heard the proposal after its node had recorded the decided floor at that ballot, and `claim` refused it.
/// `None` for anything else, a shape the model has no place for — a second vote, or a
/// refusal at another ballot, which says something else refused — which the settle never settles on.
fn answer((vote, refusal, other): (u64, u64, u64)) -> Option<&'static str> {
    match (vote, refusal, other) {
        (1, 0, 0) => Some("voted"),
        (0, 1, 0) => Some("refused"),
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
    arm:         Arm,
    /// Every member proposing its own slot at once (`g` proposals in flight), or one ballot at a time.
    concurrent:  bool,
    /// The electorate is the last `g` nodes to start, not the first.
    late:        bool,
    /// Mean number of nodes holding a member as a forwarding target, when the ballots start.
    in_degree:   f64,
    ballots:     usize,
    /// Vote frames emitted (every voter, the proposer's own listener included).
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
    /// Warm-up `Ping`s a route's warm handed to a writer, every node: one send each (§8.6).
    pings:       f64,
    /// `electorate_route_floods` over the run, every node.
    route_floods: f64,
    /// Route warms by outcome over the run, every node (totals, not per ballot): opened, re-stamped, held, refused,
    /// direct (the proposer already a target or pinned).
    warms:       [u64; 5],
    /// `cached_connections`, summed over the nodes, before the ballots and after.
    conns:       (usize, usize),
    /// Each ballot's own figures.
    per_slot:    Vec<SlotCost>,
    /// The route sets' samples (the routes arm; `None` otherwise).
    sample:      Option<Sample>,
    /// The undialable proposer's voters: `(voter, dials to it, frames to it)`, and the run's seconds from the pause.
    dials:       Vec<(usize, u64, u64)>,
    run_secs:    f64,
    /// Warm-up `Ping`s to each proposer (index), every node.
    pings_to:    BTreeMap<usize, u64>,
    /// Copies of vote frames handed to a writer whose peer is only routed (#1016's rule), over the half: by the
    /// frame's originator, and by a relay (which the rule forbids); and the most any one vote frame was given.
    copies:      (u64, u64, u64),
}

impl Cost {
    fn sends_per_vote(&self) -> f64 { self.sends / self.votes }
    fn sends_per_remote_vote(&self) -> f64 { (self.sends - self.own_sends) / (self.votes - self.own_votes) }
    /// §8.6's figure: vote sends plus warm-up `Ping`s, per ballot.
    fn cost(&self) -> f64 { self.sends + self.pings }
    fn remote_votes(&self) -> f64 { self.votes - self.own_votes }
}

/// One ballot's figures.
#[derive(Debug, Clone)]
struct SlotCost {
    /// The proposer's index.
    proposer: usize,
    /// Vote frames handed to writers, every node.
    sends:    u64,
    /// Vote frames emitted by members other than the proposer.
    remote:   u64,
    /// For a ballot run after the Restart cell's node was back: seconds since it was.
    since_back: Option<f64>,
    /// Whether routes were on for this ballot (false only for an interleaved cell's no-route ballots).
    routes_on: bool,
}

/// What the samples of every node's route set saw (§8.6's Cap and Many-groups bounds).
#[derive(Debug, Clone, Default)]
struct Sample {
    cap:       usize,
    samples:   usize,
    /// The most routes any node held at a sample.
    max_routes: usize,
    /// The most connected or dialling writers, at one node, to peers it has ever routed that are neither forwarding
    /// targets nor pinned.
    max_live:  usize,
    /// Node samples where the set held more than `cap`, or those writers outnumbered the set.
    over:      usize,
    /// A routed peer's writer that was live at one sample and ended at the next, the route still held: an
    /// eviction (the shuffle's `evict_links`, SWIM) or an idle close.
    writer_ends: usize,
}

/// Samples every node's route set every 25 ms until `stop` (the routes arm). The two reads of the set's size bracket
/// the writer reads, and the larger is the one judged.
fn spawn_sampler(agents: Vec<Arc<GossipAgent>>, cap: usize, stop: Arc<std::sync::atomic::AtomicBool>) -> tokio::task::JoinHandle<Sample> {
    use std::collections::HashSet;
    use std::sync::atomic::Ordering;
    tokio::spawn(async move {
        let n = agents.len();
        let mut ever: Vec<HashSet<NodeId>> = vec![HashSet::new(); n];
        let mut live_before: Vec<HashSet<NodeId>> = vec![HashSet::new(); n];
        let mut s = Sample { cap, ..Sample::default() };
        while !stop.load(Ordering::Acquire) {
            for (i, a) in agents.iter().enumerate() {
                let routes = &a.task_ctx.electorate_routes;
                let before = routes.len();
                let held = routes.peers();
                for p in &held { ever[i].insert(p.clone()); }
                let targets = a.peer_list_tx.borrow().clone();
                let (pinned, writers) = (a.pinned_peers.pin(), a.peer_writers.pin());
                let (mut live, mut now_live) = (0usize, HashSet::new());
                for p in &ever[i] {
                    let w = writers.get(p).filter(|e| e.is_live());
                    if w.is_some_and(|e| !e.backing_off.load(Ordering::Acquire))
                        && !targets.contains(p) && !pinned.contains_key(p)
                    {
                        live += 1;
                    }
                    if w.is_some() {
                        now_live.insert(p.clone());
                    } else if live_before[i].contains(p) && held.contains(p) {
                        s.writer_ends += 1;
                    }
                }
                live_before[i] = now_live;
                let len = before.max(routes.len());
                s.max_routes = s.max_routes.max(len);
                s.max_live = s.max_live.max(live);
                if len > cap || live > len { s.over += 1; }
            }
            s.samples += 1;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        s
    })
}

/// The counted doors a frame can be lost on, every node: `dropped_frames`, `frames_fate_unknown`, a relay refused by a
/// full or a stopped gossip shard (`SignalDropDoor::ForwardFull`, `ForwardClosed`) — and a relay not made because the
/// signal arrived with its hop budget spent (`relays_hops_spent`; not a loss, but the model's full-mesh shard count
/// assumes every member relays, #953 — a full mesh runs with a budget of `n`, so there it is none, asserted).
fn lost_counts(mesh: &Mesh) -> (u64, u64, u64, u64, u64) {
    use mycelium_core::signal::SignalDropDoor;
    mesh.agents.iter().fold((0, 0, 0, 0, 0), |(d, f, r, c, h), a| {
        let (s, sh) = (a.system_stats(), &a.task_ctx.signal_handlers);
        (d + s.dropped_frames, f + s.frames_fate_unknown, r + sh.drops_at(SignalDropDoor::ForwardFull),
         c + sh.drops_at(SignalDropDoor::ForwardClosed), h + sh.relays_hops_spent())
    })
}

/// Named beside the doors when a case is not measured, not counted toward them (#1012's review, M4): a writer's
/// frames dropped as it was evicted (a subset of `dropped_frames`), and writes that made no progress within
/// `peer_write_stall_timeout_ms` (events, whose frames are counted on the doors).
fn cause_counts(mesh: &Mesh) -> (u64, u64) {
    mesh.agents.iter().fold((0, 0), |(e, st), a| {
        let s = a.system_stats();
        (e + s.frames_dropped_on_evict, st + s.outbound_stalls)
    })
}

/// One slot's structural end (see `measure_cell`).
#[allow(clippy::too_many_arguments)]
fn slot_settled(per_node: &Snapshot, slot: &str, p: &str, decided: u64, require_group: bool, to_proposer: bool,
    full_mesh: bool, n: usize, g: usize) -> bool {
    if !answered_whole(per_node, slot, p, decided) { return false; }
    let SlotCounts { emitted, emitted_remote, at_p, admitted, entered, done } = slot_counts(per_node, slot, p);
    let group_ok = !require_group || to_proposer || admitted == emitted * (g as u64 - 1);
    let shards_ok = !full_mesh
        || entered == if to_proposer { emitted + emitted_remote } else { emitted * n as u64 };
    emitted_remote > 0 && at_p >= emitted_remote && group_ok && entered == done && shards_ok
}

/// A partial-mesh arm whose votes never all reached their proposers, while every ballot committed on its quorum: not
/// measured, its doors named (the lead's decision of 2026-12-16, as #1012 does for the full mesh), but only when the
/// shortfall — the remote vote frames never admitted at their proposer — is no more than the frames lost on counted
/// doors (#1017's review). A frame can also miss a node through the hop budget (`relays_hops_spent`, #1008:
/// signal-mesh.md "Not built"), but background traffic spends hop budget too, so those relays are named and explain
/// nothing. Any other shortfall fails. Which arms may be not measured is the callers' rule (`run_arms`).
#[allow(clippy::too_many_arguments)]
async fn partial_lost(mesh: &Mesh, slots: &[(String, String, u64)], lost_before: (u64, u64, u64, u64, u64),
    causes_before: (u64, u64), g: usize, to_proposer: bool, case: &str) -> Lost {
    let now = lost_counts(mesh);
    let doors = (now.0 - lost_before.0, now.1 - lost_before.1, now.2 - lost_before.2, now.3 - lost_before.3);
    let hops = now.4 - lost_before.4;
    let last = final_snapshot(mesh).await;
    let short: u64 = last.as_ref().map_or(0, |snap| slots.iter().map(|(slot, p, _)| {
        let c = slot_counts(snap, slot, p);
        c.emitted_remote.saturating_sub(c.at_p)
    }).sum());
    // The explanation is the counted doors only (#1017's review): relays not made with the hop budget spent are
    // named, but background traffic spends hop budget too, so they are not attributable to a vote and explain nothing.
    let drops = doors.0 + doors.1 + doors.2 + doors.3;
    assert!(short > 0, "{case}: the votes never settled, yet every remote vote frame was admitted at its proposer (an \
        incomplete answer, or a frame still in a shard); no loss explains that: {:?}", mesh.counts());
    assert!(short <= drops, "{case}: {short} vote(s) never reached their proposer, and the {drops} frame(s) lost on \
        counted doors ({doors:?}) do not explain it ({hops} relays not made with the hop budget spent are not an \
        explanation): {:?}", mesh.counts());
    let c = cause_counts(mesh);
    let lost = Lost {
        g, scope: if to_proposer { "individual" } else { "group" }, short,
        dropped: doors.0, fate_unknown: doors.1, shard_full: doors.2, shard_stopped: doors.3,
        dropped_on_evict: c.0 - causes_before.0, outbound_stalls: c.1 - causes_before.1, hops_spent: hops,
    };
    report_not_measured(case, &lost);
    lost
}

/// The Undialable cell's precondition (§8.6: "while relays reach it"): at least this many non-voters hold a connected
/// writer to the proposer when the cell starts — half the fan-out at N = 30 (`k` = 10). Non-voters can always dial it,
/// so a relay that loses its writer redials.
const UNDIALABLE_RELAYS_MIN: usize = 5;

/// Removes the Undialable cell's pause and dial counters, however the case ends.
struct Undialable { keys: Vec<String> }

impl Drop for Undialable {
    fn drop(&mut self) {
        for k in &self.keys {
            mycelium_core::writer::TEST_DIALS.pin().remove(k);
            mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().remove(k);
        }
    }
}

/// Runs `ballots` group proposals in a mesh of `n` with an electorate of `g`, the proposer rotating over the
/// electorate — one at a time, or (`concurrent`) in rounds where every member proposes its own slot at once — and
/// counts every phase-2 vote frame they cost. `to_proposer`: the routes arm.
///
/// `hold`: a ballot whose proposer's own listener is held (`consensus::hold_proposals`) until the proposal has
/// ended, so it hears its own proposal only after its node decided.
///
/// `Err(Lost)`: in a full mesh, the case never settled and a frame was lost on a counted door while it ran, so its
/// counts are not the model's to judge (see [`Lost`]).
async fn measure(n: usize, g: usize, to_proposer: bool, concurrent: bool, late: bool, ballots: usize, hold: Option<usize>) -> Result<Cost, Lost> {
    let mut cell = Cell::base(n, g, if to_proposer { Arm::Routes } else { Arm::Group }, concurrent, late, ballots);
    cell.hold = hold;
    measure_cell(&cell).await
}

/// [`measure`] for any [`Cell`], one arm on its own mesh.
async fn measure_cell(cell: &Cell) -> Result<Cost, Lost> {
    measure_phases(cell, &[cell.arm]).await.pop().expect("one phase")
}

/// **Arms paired on one mesh** (the lead's decision of 2026-12-16): `arms` run one after another on the same nodes,
/// so their in-degrees are the same mesh's, not two fresh meshes' (§6.2's unpaired limit). Only arms that address
/// their votes alike pair — the hooks that choose the address are set at start — so the routes arm pairs with the
/// no-route arm (`TEST_ROUTE_CAP` flipped between the halves: no-route first, so no route opens before its half),
/// and the scope arm runs on a mesh of its own. Each arm's figures are its own ballots', and its counters' deltas over
/// its half. Its settings (TLS, idle timeout, pacing, a forced cap) and faults (an undialable proposer for the whole
/// run, a restart in each half) apply to every half.
async fn measure_phases(cell: &Cell, arms: &[Arm]) -> Vec<Result<Cost, Lost>> {
    use std::sync::atomic::{AtomicU64, Ordering};
    assert!(arms.iter().all(|a| a.to_proposer() == arms[0].to_proposer()), "arms on one mesh address their votes alike: {arms:?}");
    let (n, g) = (cell.n, cell.g);
    let mut first = cell.clone();
    first.arm = arms[0];
    let mut mesh = Mesh::start(&first).await;
    // The Undialable cell: its voters cannot dial the proposer, **while relays reach it** (§8.6). That precondition is
    // chosen and asserted, not hoped for (the lead's decision of 2026-12-16): a proposer whose inbound forwarding is
    // mostly its own voters loses votes at any scope once they cannot dial it (seen: 18 of 60 at `Group` scope). The
    // proposer is the member that the most non-voters hold as a forwarding target, moved to the head of the rotation;
    // once their writers to it are up, at least `UNDIALABLE_RELAYS_MIN` of them must be connected, or the cell fails
    // as a setup failure — not "not measured".
    let mut undialable: Option<(usize, Undialable)> = None;
    if cell.undialable {
        let members = mesh.groups[0].1.clone();
        let relays_to = |m: &Mesh, p: usize| -> Vec<usize> {
            let id = m.agents[p].node_id();
            (0..n).filter(|i| !members.contains(i) && m.agents[*i].peer_list_tx.borrow().contains(id)).collect()
        };
        let p = *members.iter().max_by_key(|&&m| relays_to(&mesh, m).len()).expect("a member");
        let at = members.iter().position(|&m| m == p).expect("p is a member");
        mesh.groups[0].1.rotate_left(at);
        let pid = mesh.agents[p].node_id().clone();
        let keepers_up = |m: &Mesh| (0..n).filter(|&i| i != p && m.agents[i].peer_list_tx.borrow().contains(&pid))
            .all(|i| m.agents[i].peer_writers.pin().get(&pid).is_some_and(|e| e.is_live() && e.connected.load(Ordering::Acquire)));
        let mut up = false;
        for _ in 0..60 {
            for a in &mesh.agents { let _ = a.mesh().emit("votecost.warm", SignalScope::Cluster, Bytes::from_static(b"w")); }
            up = until(Duration::from_millis(500), || keepers_up(&mesh)).await;
            if up { break; }
        }
        assert!(up, "N={n} g={g}: the writers to node {p} from its forwarding in-degree never all connected");
        // Its voters' dials to it pause past the connect bound (`handshake_timeout_ms`): each fails, and the writer
        // backs off. Every other node dials it as usual, so relays keep reaching it through the shuffle and idle
        // closes (with every node's dial paused, the relays' writers to it closed one by one and no vote reached it
        // after about 30 s).
        let keys: Vec<String> = mesh.groups[0].1.iter().filter(|&&v| v != p).map(|&v| {
            let key = mycelium_core::writer::test_dial_key(&mesh.agents[v].kv_state.dropped_frames, &pid.to_string());
            mycelium_core::writer::TEST_DIALS.pin().insert(key.clone(), Arc::new(AtomicU64::new(0)));
            mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().insert(key.clone(), 600_000);
            key
        }).collect();
        // The pause acts only inside a new connect, so a voter whose writer to it was already connected (it holds the
        // proposer as a forwarding target) would stay dialable (#1017's review: one of four was, its dials 0). Each
        // voter's writer to it is evicted, and the cell starts only once no voter has a connected one: every writer
        // a voter spawns to it from here dials into the pause.
        let voters: Vec<usize> = mesh.groups[0].1.iter().copied().filter(|&v| v != p).collect();
        for &v in &voters { mycelium_core::writer::evict_peer_writer(&mesh.agents[v].peer_writers, &pid); }
        let none_connected = until(Duration::from_secs(10), || voters.iter().all(|&v| {
            !mesh.agents[v].peer_writers.pin().get(&pid).is_some_and(|e| e.is_live() && e.connected.load(Ordering::Acquire))
        })).await;
        assert!(none_connected, "N={n} g={g}: a voter still holds a connected writer to node {p} after its eviction");
        // The precondition: relays reach it.
        let relays: Vec<usize> = relays_to(&mesh, p).into_iter().filter(|&i| mesh.agents[i].peer_writers.pin().get(&pid)
            .is_some_and(|e| e.is_live() && e.connected.load(Ordering::Acquire))).collect();
        assert!(relays.len() >= UNDIALABLE_RELAYS_MIN, "N={n} g={g}: SETUP FAILURE, not a measurement: node {p} has {} \
            connected writers from non-voters ({relays:?}), fewer than {UNDIALABLE_RELAYS_MIN}: relays would not reach it", relays.len());
        eprintln!("Undialable: proposer node {p}, {} non-voters with a connected writer to it: {relays:?}", relays.len());
        undialable = Some((p, Undialable { keys }));
    }
    let mut out = Vec::new();
    for &arm in arms {
        for a in &mesh.agents {
            let id = a.node_id().to_string();
            match (arm, cell.route_cap) {
                (Arm::NoRoutes, _) => { crate::consensus::TEST_ROUTE_CAP.pin().insert(id, 0); }
                (_, Some(cap)) => { crate::consensus::TEST_ROUTE_CAP.pin().insert(id, cap); }
                _ => { crate::consensus::TEST_ROUTE_CAP.pin().remove(&id); }
            }
        }
        let r = run_phase(&mut mesh, cell, arm, &undialable).await;
        let stop = r.is_err() && cell.full_mesh();
        out.push(r);
        if stop { break; }
    }
    drop(undialable);
    mesh.stop().await;
    out
}

/// One arm's ballots on `mesh`, and its figures (see [`measure_phases`]).
async fn run_phase(mesh: &mut Mesh, cell: &Cell, arm: Arm, undialable: &Option<(usize, Undialable)>) -> Result<Cost, Lost> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (n, g) = (cell.n, cell.g);
    let to_proposer = arm.to_proposer();
    let members = mesh.members();
    // How many nodes hold each member as a forwarding target: in a freshly formed mesh the first nodes to start are
    // over-represented (each node's active set fills from the peers it learned first, and drifts by one swap a tick).
    let in_degree = members.iter().map(|&m| {
        let id = mesh.agents[m].node_id();
        mesh.agents.iter().filter(|a| a.peer_list_tx.borrow().contains(id)).count()
    }).sum::<usize>() as f64 / members.len() as f64;
    let k = mesh.k;
    let fallbacks_before: u64 = mesh.agents.iter().map(|a| a.system_stats().individual_flood_fallbacks).sum();
    let floods_before: u64 = mesh.agents.iter().map(|a| a.system_stats().electorate_route_floods).sum();
    let conns_before: usize = mesh.agents.iter().map(|a| a.system_stats().cached_connections).sum();
    // The routes' own counts (pings, warms) before this half: its figures are the deltas.
    let counts_before = mesh.counts();
    let dials_before: Vec<u64> = undialable.as_ref().map_or(Vec::new(), |(_, u)| u.keys.iter()
        .map(|k| mycelium_core::writer::TEST_DIALS.pin().get(k).map_or(0, |c| c.load(Ordering::Relaxed))).collect());
    // The model's counts assume no frame is lost. A settle that never comes names the doors, so a frame lost under
    // starvation — a writer SWIM evicted (#868), a shard the load filled — is told apart from a count the model gets wrong.
    let lost_before = lost_counts(mesh);
    let causes_before = cause_counts(mesh);
    let arm_tag = match arm { Arm::Group => "grp", Arm::Routes => "rte", Arm::NoRoutes => "nor" };
    let tag = format!("{arm_tag}{}{}", if cell.concurrent { "c" } else { "s" }, if cell.late { "l" } else { "e" });
    let sampler = (arm == Arm::Routes && !cell.restart).then(|| {
        let stop = Arc::new(AtomicBool::new(false));
        (spawn_sampler(mesh.agents.clone(), cell.route_cap.unwrap_or(k), Arc::clone(&stop)), stop)
    });

    // Each ballot's slot, proposer and decided ballot; and its proposer's index and time since a restart.
    let mut slots: Vec<(String, String, u64)> = Vec::new();
    let mut meta: Vec<(usize, Option<f64>, bool)> = Vec::new();
    let full_mesh = cell.full_mesh();
    let settled = |per_node: &Snapshot, slots: &[(String, String, u64)], require_group: bool| {
        slots.iter().all(|(slot, p, decided)| slot_settled(per_node, slot, p, *decided, require_group, to_proposer, full_mesh, n, g))
    };
    // The Restart cell: its second member goes down before a quarter of the ballots has run, stays down for `g`
    // ballots (its turns taken by the next member), and comes back.
    let restart = cell.restart.then(|| (mesh.groups[0].1[1], cell.ballots / 4, cell.ballots / 4 + g));
    let mut back: Option<tokio::time::Instant> = None;
    let started = tokio::time::Instant::now();
    let (mut b, mut round_no) = (0usize, 0usize);
    while b < cell.ballots {
        if let Some(pace) = cell.pace { tokio::time::sleep_until(started + pace * round_no as u32).await; }
        // An interleaved cell: no-route ballots on even rounds, routes ballots on odd.
        let routes_on = !cell.interleave || round_no % 2 == 1;
        if cell.interleave {
            for a in &mesh.agents {
                let id = a.node_id().to_string();
                if routes_on {
                    match cell.route_cap {
                        Some(cap) => { crate::consensus::TEST_ROUTE_CAP.pin().insert(id, cap); }
                        None => { crate::consensus::TEST_ROUTE_CAP.pin().remove(&id); }
                    }
                } else {
                    crate::consensus::TEST_ROUTE_CAP.pin().insert(id, 0);
                    a.task_ctx.electorate_routes.clear();
                }
            }
        }
        let mut down = false;
        if let Some((rp, kill_at, back_at)) = restart {
            if b == kill_at {
                // Every answer it owed is in before it goes.
                if settle(mesh, |snap| settled(snap, &slots, false)).await.is_none() {
                    // As at the end (`partial_lost`): a vote lost before the restart leaves the half not measured.
                    return Err(partial_lost(mesh, &slots, lost_before, causes_before, g, to_proposer,
                        &format!("N={n} g={g} {tag} (before the restart)")).await);
                }
                mesh.taps[rp].abort();
                mesh.agents[rp].shutdown().await;
            }
            if b == back_at {
                mesh.restart(rp).await;
                back = Some(tokio::time::Instant::now());
            }
            down = (kill_at..back_at).contains(&b);
        }
        let this_round: Vec<(usize, String, String)> = if cell.groups > 1 {
            mesh.groups.iter().enumerate()
                .map(|(j, (name, m))| (m[round_no % m.len()], name.clone(), format!("votecost/{tag}/{n}/{g}/{j}/{round_no}")))
                .collect()
        } else {
            let round = if cell.concurrent { g } else { 1 };
            let (name, m) = &mesh.groups[0];
            (b..(b + round).min(cell.ballots)).map(|i| {
                let mut p = m[i % m.len()];
                if down && restart.is_some_and(|(rp, ..)| rp == p) { p = m[(i + 1) % m.len()]; }
                (p, name.clone(), format!("votecost/{tag}/{n}/{g}/{i}"))
            }).collect()
        };
        // The held ballot's proposer listens for nothing until its proposal ends (committed on the remote votes and
        // its own claim): then its listener hears the proposal with the decision already recorded on its node.
        let held: Vec<crate::consensus::ProposalHoldGuard> = this_round.iter().enumerate()
            .filter(|(j, _)| cell.hold == Some(b + j))
            .map(|(_, (proposer, _, slot))| crate::consensus::hold_proposals(mesh.agents[*proposer].node_id(), slot))
            .collect();
        let handles: Vec<_> = this_round.iter().map(|(proposer, group, slot)| {
            let (a, group, slot) = (Arc::clone(&mesh.agents[*proposer]), group.clone(), slot.clone());
            tokio::spawn(async move {
                let value = Bytes::from(slot.clone());
                if group.is_empty() {
                    a.consensus().cluster_propose(&slot, value, ConsensusConfig::default()).await
                } else {
                    a.consensus().group_propose(&group, &slot, value, ConsensusConfig::default()).await
                }
            })
        }).collect();
        let mut results = Vec::new();
        for h in handles { results.push(h.await.expect("the proposal task")); }
        // The hold engaged (its listener reached the proposal) before it is released.
        for guard in held {
            let engaged = until(Duration::from_secs(10), || guard.reached() >= 1).await;
            assert!(engaged, "N={n} g={g} {tag}: the held listener never reached its proposal");
        }
        for ((proposer, _, slot), res) in this_round.iter().zip(results) {
            let ConsensusResult::Committed { ballot, .. } = res else {
                let mut c: Vec<_> = mesh.counts().into_iter().filter(|(k, _)| k.contains("other|")).collect();
                c.sort();
                panic!("N={n} g={g} {tag} {slot}: {res:?}; other consensus traffic: {c:#?}");
            };
            slots.push((slot.clone(), mesh.agents[*proposer].node_id().to_string(), ballot));
            meta.push((*proposer, back.map(|t| t.elapsed().as_secs_f64()), routes_on));
        }
        b += this_round.len();
        round_no += 1;
        if let Some(gap) = cell.gap { tokio::time::sleep(gap).await; }
    }
    let run_secs = started.elapsed().as_secs_f64();
    // Structural end, per slot (`slot_settled`):
    // - every node that answered the proposal has answered whole: a vote, or a refusal (`answer`);
    // - the proposer's own listener has answered — it hears every proposal of its node, and answers after the
    //   decision too, with a refusal (#951: the settle read the tally before it, and missed its vote). Its answer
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
    // Every condition is read on a snapshot that is the tally's state at one instant (`consistent_snapshot`), and the
    // figures below are computed from that same snapshot, never from a later read. A member that answers after the
    // commit — votes, if the decision has not reached its node yet, or refuses, if it has — is then either wholly in it,
    // with every consequence the conditions demand, or wholly outside it; the proposer's own answer is always in it.
    let mut settled_on = settle(mesh, |snap| settled(snap, &slots, true)).await;
    if full_mesh {
        // The model's precondition, held by construction (`Mesh::start`'s hop budget of `n`): no relay ran out of it.
        assert_eq!(lost_counts(mesh).4, lost_before.4, "N={n} g={g} {tag}: a relay spent its hop budget in a full mesh \
            with a budget of n");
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
        let now = lost_counts(mesh);
        let doors = (now.0 - lost_before.0, now.1 - lost_before.1, now.2 - lost_before.2, now.3 - lost_before.3);
        let lost_frames = doors.0 + doors.1 + doors.2 + doors.3;
        if settled_on.is_none() && lost_frames > 0 {
            let last = final_snapshot(mesh).await;
            let explained = last.as_ref().ok_or_else(|| "no consistent snapshot".to_string())
                .and_then(|snap| shortfall(snap, &slots, to_proposer, n, g));
            if let Ok(short) = explained
                && short <= lost_frames
            {
                let scope = if to_proposer { "individual" } else { "group" };
                let c = cause_counts(mesh);
                let lost = Lost {
                    g, scope, short,
                    dropped: doors.0, fate_unknown: doors.1, shard_full: doors.2, shard_stopped: doors.3,
                    dropped_on_evict: c.0 - causes_before.0, outbound_stalls: c.1 - causes_before.1, hops_spent: 0,
                };
                report_not_measured(&format!("N={n} g={g} {tag}"), &lost);
                return Err(lost);
            }
            panic!("N={n} g={g} {tag}: the votes never settled, and the {lost_frames} frame(s) lost on counted doors \
                ({doors:?}) do not explain it: {explained:?} (frames short, or why not a shortfall): {:?}", mesh.counts());
        }
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: the votes never settled (frames dropped, of unknown fate, relays \
            refused by a full shard, by a stopped shard, not made with the hop budget spent: {:?} before the ballots, {:?} \
            now): {:?}", lost_before, lost_counts(mesh), mesh.counts());
    } else if settled_on.is_none() {
        // A partial mesh: a `Group` frame that missed a member is not waited for further.
        settled_on = settle(mesh, |snap| settled(snap, &slots, false)).await;
        if settled_on.is_none() {
            // A vote that never reached its proposer, while every ballot committed on its quorum. As #1012 does for the
            // full mesh, the case is not measured, its doors named, when the frames lost on counted doors explain the
            // shortfall (`partial_lost`); otherwise it fails.
            let lost = partial_lost(mesh, &slots, lost_before, causes_before, g, to_proposer, &format!("N={n} g={g} {tag}")).await;
            if let Some((h, stop)) = sampler { stop.store(true, Ordering::Release); let _ = h.await; }
            return Err(lost);
        }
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
        settled_on = settle(mesh, |snap| settled(snap, &slots, false)).await;
        assert!(settled_on.is_some(), "N={n} g={g} {tag}: the tally never settled: {:?}", mesh.counts());
    }
    let sample = match sampler {
        Some((h, stop)) => { stop.store(true, Ordering::Release); Some(h.await.expect("the sampler")) }
        None => None,
    };
    let fallbacks_after: u64 = mesh.agents.iter().map(|a| a.system_stats().individual_flood_fallbacks).sum();
    let floods_after: u64 = mesh.agents.iter().map(|a| a.system_stats().electorate_route_floods).sum();
    let conns_after: usize = mesh.agents.iter().map(|a| a.system_stats().cached_connections).sum();

    let per_node = settled_on.expect("a settled snapshot");
    let index: BTreeMap<String, usize> = mesh.agents.iter().enumerate().map(|(i, a)| (a.node_id().to_string(), i)).collect();
    let mut t = [0u64; 8]; // votes, own_votes, sends, own_sends, deliveries, at_proposer, decodes_own, decodes_other
    let mut per_ballot = Vec::new();
    let mut per_slot = Vec::new();
    let mut scope_seen = std::collections::BTreeSet::new();
    let (mut refusals, mut own_refused_at) = (0u64, Vec::new());
    for (i, (slot, p, decided)) in slots.iter().enumerate() {
        for (node, a) in answers(&per_node, slot, *decided) {
            if answer(a) == Some("refused") {
                refusals += 1;
                if &node == p { own_refused_at.push(i); }
            }
        }
        let (mut v, mut own, mut s) = (0u64, 0u64, 0u64);
        for (node, snap) in &per_node {
            for (key, cnt) in snap {
                let parts: Vec<&str> = key.split('|').collect();
                match parts.as_slice() {
                    // A frame entering its origin's own shard is its emission.
                    ["frame", "send", sl, _, _, origin] if sl == slot && origin == node => {
                        v += cnt;
                        if origin == p { t[1] += cnt; own += cnt; }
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
        let (proposer, since, routes_on) = meta[i];
        let since_back = since.filter(|_| restart.is_some_and(|(rp, ..)| rp == proposer));
        per_slot.push(SlotCost { proposer, sends: s, remote: v - own, since_back, routes_on });
    }
    // The routes' own counts: warm-up `Ping`s (by proposer) and warms by outcome.
    let (mut pings, mut pings_to, mut warms) = (0u64, BTreeMap::<usize, u64>::new(), [0u64; 5]);
    let (mut copies, mut per_frame) = ((0u64, 0u64, 0u64), BTreeMap::<String, u64>::new());
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    for (_, snap) in &per_node {
        for (key, cnt) in snap { *totals.entry(key.clone()).or_default() += cnt; }
    }
    {
        for (key, total) in &totals {
            let cnt = &(total - counts_before.get(key).copied().unwrap_or(0));
            match key.split('|').collect::<Vec<_>>().as_slice() {
                ["ping", "route", p] => {
                    pings += cnt;
                    if let Some(&i) = index.get(*p) { *pings_to.entry(i).or_default() += cnt; }
                }
                ["copy", by, "send", _slot, form, _, origin] => {
                    if *by == "originated" { copies.0 += cnt; } else { copies.1 += cnt; }
                    let e = per_frame.entry(format!("{_slot}|{form}|{origin}")).or_insert(0u64);
                    *e += cnt;
                }
                ["warm", outcome, _] => {
                    let at = match *outcome { "Opened" => 0, "Restamped" => 1, "Held" => 2, "Refused" => 3, _ => 4 };
                    warms[at] += cnt;
                }
                _ => {}
            }
        }
    }
    copies.2 = per_frame.values().copied().max().unwrap_or(0);
    // The undialable proposer's voters: their dials to it, and the frames they addressed to it on routes ballots (each
    // ballot's vote frames, and one promise for each ballot answered).
    let mut dials = Vec::new();
    if let Some((p, guard)) = undialable {
        let pid = mesh.agents[*p].node_id().to_string();
        for ((&v, key), before) in mesh.groups[0].1.iter().filter(|&&v| v != *p).zip(&guard.keys).zip(&dials_before) {
            let d = mycelium_core::writer::TEST_DIALS.pin().get(key).map_or(0, |c| c.load(Ordering::Relaxed)) - before;
            let vid = mesh.agents[v].node_id().to_string();
            // Only the routes ballots' frames (#1017's review): those are the frames whose copy the route's writer
            // could be handed, so the only ones that can make it redial.
            let frames: u64 = slots.iter().enumerate().filter(|(i, (_, sp, _))| *sp == pid && meta[*i].2)
                .map(|(_, (slot, _, decided))| {
                answers(&per_node, slot, *decided).get(&vid).map_or(0, |(v, r, o)| v + (v + r + o).min(1))
            }).sum();
            dials.push((v, d, frames));
        }
    }
    if std::env::var("MYCELIUM_VOTE_COST_DUMP").is_ok() {
        for (node, snap) in &per_node {
            let mut v = snap.clone();
            v.sort();
            eprintln!("NODE {node}: {v:?}");
        }
    }
    let scope = if to_proposer { "individual" } else if cell.cluster { "cluster" } else { "group" };
    assert!(scope_seen.iter().all(|s| s == scope), "N={n} g={g}: vote frames went at {scope_seen:?}, not {scope}");
    let b = slots.len() as f64;
    let f = |x: u64| x as f64 / b;
    Ok(Cost {
        n, g, k, scope, arm, concurrent: cell.concurrent, late: cell.late, in_degree, ballots: slots.len(),
        votes: f(t[0]), own_votes: f(t[1]), refusals: f(refusals), own_refused: f(own_refused_at.len() as u64), own_refused_at,
        sends: f(t[2]), own_sends: f(t[3]),
        deliveries: f(t[4]), at_proposer: f(t[5]), decodes_own: f(t[6]), decodes_other: f(t[7]),
        fallbacks: f(fallbacks_after - fallbacks_before),
        per_vote: (
            per_ballot.iter().cloned().fold(f64::INFINITY, f64::min),
            per_ballot.iter().cloned().fold(0.0, f64::max),
        ),
        pings: f(pings), route_floods: f(floods_after - floods_before), warms, conns: (conns_before, conns_after),
        per_slot, sample, dials, run_secs, pings_to, copies,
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
    /// Relays not made because the frame arrived with its hop budget spent (a partial mesh's case; none in a full
    /// mesh, asserted there).
    hops_spent:       u64,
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
        for form in ["bound"] {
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
/// (two members each missing the other's frame). The controls for the three below.
#[test]
fn shortfall_counts_a_pure_loss() {
    assert_eq!(shortfall(&synthetic(&model_rows(true, &[("a", "bound", "p")])), &slots(), true, 3, 3), Ok(1));
    assert_eq!(shortfall(&synthetic(&model_rows(false, &[("a", "bound", "b"), ("b", "bound", "a")])), &slots(), false, 3, 3), Ok(2));
}

/// **A misroute is not a loss** (#1012's review, round 2). Under `Individual`, `a`'s vote routed to `b`
/// instead of `p`: the shard-entry and admission totals are the model's, only `p` is short. Seen failing first on the
/// totals-only `shortfall`: `Ok(1)`, so a counted loss nearby waived a broken route.
#[test]
fn shortfall_refuses_a_vote_routed_to_the_wrong_member() {
    let mut rows = model_rows(true, &[("a", "bound", "p")]);
    rows.push(("b", "frame|send|s|bound|individual|a".into()));
    rows.push(("b", "deliver|s|bound|b|a".into()));
    let got = shortfall(&synthetic(&rows), &slots(), true, 3, 3);
    assert!(got.is_err(), "a misrouted vote read as a loss: {got:?}");
}

/// An excess hidden behind a shortfall: `a`'s vote enters `p`'s shard twice, `b`'s not at all. The
/// totals balance. Seen failing first on the totals-only `shortfall`: `Ok(1)`.
#[test]
fn shortfall_refuses_an_excess_hidden_behind_a_shortfall() {
    let mut rows = model_rows(true, &[("b", "bound", "p")]);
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
    eprintln!("| N | k | g | electorate (in-degree) | scope | arm | ballots | in flight | vote frames | sends | pings | sends/frame (by ballot) | \
               sends/remote frame | deliveries (at proposer) | decodes own + other | flood fallbacks | route floods | refusals (own) | connections before → after |");
    eprintln!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for c in rows {
        eprintln!("| {} | {} | {} | {} ({:.1}) | {} | {} | {} | {} | {:.1} | {:.1} | {:.2} | {:.2} ({:.2}–{:.2}) | {:.2} | {:.1} ({:.1}) | {:.1} + {:.1} | {:.1} | {:.2} | {:.2} ({:.2}) | {} → {} |",
            c.n, c.k, c.g, if c.late { "last" } else { "first" }, c.in_degree, c.scope, c.arm.label(), c.ballots, if c.concurrent { c.g } else { 1 }, c.votes, c.sends,
            c.pings, c.sends_per_vote(), c.per_vote.0, c.per_vote.1, c.sends_per_remote_vote(),
            c.deliveries, c.at_proposer, c.decodes_own, c.decodes_other, c.fallbacks, c.route_floods, c.refusals, c.own_refused, c.conns.0, c.conns.1);
    }
}

/// **Full mesh, `N = g`: the counts are the model's.** Under `Group`, each vote frame costs `(g − 1)²` link sends
/// (the voter to the `g − 1` others, each of them on to the `g − 2` it is not the origin of), and every other member
/// admits it. Under `Individual(proposer)` a remote voter's frame costs one send, the proposer's own costs none, and
/// only the proposer admits. Every member answers each proposal once — the proposer's own listener too, over the wire
/// — so a ballot's vote frames number up to `g`, not `g − 1`: a member that hears the proposal only
/// after the decision reached its node refuses it instead (`assert_the_model`; #951). That is the exception: across
/// the run's 30 ballots the proposer's own listener votes on all but at most 5 of them (`assert_own_votes_carried`), so
/// the figure is `g`, not `g − 1`. (Until 3.0.0 each vote was two frames, and the note's figures are double these.) The decodes the proposer makes are not pinned: it stops reading at quorum.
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
/// votes — `g − 1` frames a ballot, half the note's `2(g − 1)`, which the measurement exists to refute — fails here (seen failing first with every ballot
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
    // The proposer's own listener answers its proposal once (the settle waits for it): its vote, or a refusal
    // when its node decided first. It hears the proposal from its queue, and the proposer counts itself, so `⌊g/2⌋`
    // remote votes can decide before it — then `claim` refuses at the decided floor (#951).
    assert_close(c.own_votes, 1.0 - c.own_refused,
        format!("g={g} {}: the proposer's own listener votes once unless it refused: {c:?}", c.scope));
    let remote = c.votes - c.own_votes;
    assert!(remote >= (gf / 2.0).floor(), "g={g} {}: a quorum's remote votes at least: {c:?}", c.scope);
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
                    partial_cases += 1;
                    // PR 1's assertion, under #1017's rule: the `Individual` arm is always measured; the scope arm
                    // may not be, only with its loss explained by counted drops (`partial_lost`).
                    match measure(n, g, to_proposer, concurrent, late, ballots, None).await {
                        Ok(c) => { eprintln!("{c:?}"); rows.push(c); }
                        Err(lost) if !to_proposer => eprintln!("not measured: {lost:?}"),
                        Err(lost) => panic!("N={n} g={g}: the Individual arm lost a vote: {lost:?}"),
                    }
                }
            }
        }
    }
    print_table(&rows);
    // What the table rests on (#1012's review, N7): a full-mesh case that lost a frame is left out of it, named above.
    let partial_measured = rows.iter().filter(|c| c.n != c.g).count();
    let full_measured = rows.len() - partial_measured;
    eprintln!("cases measured: full mesh {full_measured} of {full_cases}, partial mesh {partial_measured} of {partial_cases} \
        (the rest not measured: a frame lost)");
}


/// One criterion of one §8.6 cell, judged: `Some(pass)`, or `None` when an arm it needs was not measured.
struct Verdict { cell: String, criterion: &'static str, measured: String, pass: Option<bool> }

fn verdict(out: &mut Vec<Verdict>, cell: impl Into<String>, criterion: &'static str, measured: String, pass: Option<bool>) {
    let v = Verdict { cell: cell.into(), criterion, measured, pass };
    eprintln!("VERDICT | {} | {} | {} | {} |", v.cell, v.criterion, v.measured, verdict_word(v.pass));
    out.push(v);
}

fn verdict_word(pass: Option<bool>) -> &'static str {
    match pass { Some(true) => "pass", Some(false) => "**FAIL**", None => "not measured" }
}

/// An `Individual` arm's admissions: only the proposer admits, each remote vote frame once, and a ballot has at most
/// `g − 1` of them (fewer only by #951's refusals).
fn admissions(c: &Cost) -> (String, bool) {
    let ok = (c.deliveries - c.at_proposer).abs() < 1e-9
        && (c.at_proposer - c.remote_votes()).abs() < 1e-9
        && c.remote_votes() <= c.g as f64 - 1.0 + 1e-9;
    (format!("{:.2} a ballot, all at the proposer (g − 1 = {})", c.deliveries, c.g - 1), ok)
}

fn describe(c: &Cost) -> String {
    format!("{} {:.1} (votes {:.1} + pings {:.2})", c.arm.label(), c.cost(), c.sends, c.pings)
}

/// One cell's arms: the scope arm on a mesh of its own, and the no-route and routes arms paired on another
/// ([`measure_phases`]). An arm not measured (a vote lost on a counted door or to the hop budget) is `None`, and
/// counted in `cases`: `(cell, measured, run)`.
struct Arms { grp: Option<Cost>, rte: Option<Cost>, nor: Option<Cost> }

async fn run_arms(cell: &Cell, name: &str, with_scope: bool, with_nor: bool, rows: &mut Vec<Cost>,
    cases: &mut Vec<(String, usize, usize)>, out: &mut Vec<Verdict>) -> Arms {
    let mut results: Vec<(Arm, Result<Cost, Lost>)> = Vec::new();
    if with_scope {
        let mut c = cell.clone();
        c.arm = Arm::Group;
        results.push((Arm::Group, measure_cell(&c).await));
    }
    let paired: Vec<Arm> = if with_nor { vec![Arm::NoRoutes, Arm::Routes] } else { vec![Arm::Routes] };
    for (a, r) in paired.iter().copied().zip(measure_phases(cell, &paired).await) { results.push((a, r)); }
    let mut arms = Arms { grp: None, rte: None, nor: None };
    let run = results.len();
    let mut measured = 0;
    for (a, r) in results {
        match r {
            Ok(c) => {
                eprintln!("{c:?}");
                measured += 1;
                rows.push(c.clone());
                match a { Arm::Group => arms.grp = Some(c), Arm::Routes => arms.rte = Some(c), Arm::NoRoutes => arms.nor = Some(c) }
            }
            Err(lost) => eprintln!("{name} {}: not measured, {lost:?}", a.label()),
        }
    }
    cases.push((name.to_string(), measured, run));
    // Which arms may be not measured (#1017's review): only a comparison arm (scope or no-route), and only when its loss
    // is explained (`partial_lost`). The routes arm is the cell's subject, and a cell keeps at least half its arms.
    if arms.rte.is_none() {
        verdict(out, name, "the routes arm is measured", "not measured: a routed vote was lost".into(), Some(false));
    }
    if 2 * measured < run {
        verdict(out, name, "at least half the arms measured", format!("{measured} of {run}"), Some(false));
    }
    arms
}

/// `left ≤ right` when both were measured.
fn at_most(l: Option<f64>, r: Option<f64>) -> Option<bool> { Some(l? <= r?) }

/// **The evidence for electorate routes** (#874 PR 3b; `docs/design/consensus-votes-individual.md` §8.6, its figures in
/// §8.10). `#[ignore]`: run by hand. Each §8.6 cell runs its arms — votes at the proposal's scope on a mesh of its own,
/// and on a second mesh the no-route arm then the routes arm (paired, [`measure_phases`]) — and judges the cell's own
/// criterion; every ballot must commit in every arm (`measure_cell` fails otherwise). Groups declare verified
/// electorates (routes open only for those, and for a plain group's `leader/{g}` slots). Sends are the phase-2 vote
/// frames the shards hand to writers plus every warm-up `Ping`, over the arm's whole half, first ballots included. An
/// arm that lost a vote on a counted door or to the hop budget is *not measured*, its doors named; a cell with fewer
/// than half its arms measured is named at the end. The test fails on a criterion that failed.
///
/// `MYCELIUM_VOTE_COST_CELLS`: the cells to run, of `base30`, `base64`, `tls`, `sparse`, `long`, `cap`, `many`,
/// `restart`, `undialable`, `bigg` (g > k), `cluster`, `roster` (the control: a plain group, no route opens)
/// (default: all but `base64`). The `tls` cell needs `--features tls`.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore]
async fn vote_sends_with_electorate_routes_are_at_or_below_group_scope() {
    let wanted: Vec<String> = std::env::var("MYCELIUM_VOTE_COST_CELLS").ok()
        .map(|v| v.split(',').map(|s| s.trim().to_string()).collect())
        .unwrap_or_else(|| "base30,tls,sparse,long,cap,many,restart,undialable,bigg,cluster,roster".split(',').map(String::from).collect());
    let on = |name: &str| wanted.iter().any(|w| w == name);
    let ballots: usize = std::env::var("MYCELIUM_VOTE_COST_BALLOTS").ok().and_then(|v| v.parse().ok()).unwrap_or(14);
    let mut out: Vec<Verdict> = Vec::new();
    let mut rows: Vec<Cost> = Vec::new();
    let mut cases: Vec<(String, usize, usize)> = Vec::new();
    let backoff = GossipConfig::default().reconnect_backoff_secs as f64;

    // **Base**: sends ≤ the `Group` arm's in the same cell; admissions stay g − 1.
    // `MYCELIUM_VOTE_COST_G`, `_PLACE` (`first`, `last`) and `_FLIGHT` (`1`, `g`) narrow the base cells, to re-run one.
    let list = |var: &str, all: &str| -> Vec<String> {
        std::env::var(var).unwrap_or_else(|_| all.into()).split(',').map(|s| s.trim().to_string()).collect()
    };
    let gs: Vec<usize> = list("MYCELIUM_VOTE_COST_G", "3,5,7").iter().filter_map(|g| g.parse().ok()).collect();
    let (places, flights) = (list("MYCELIUM_VOTE_COST_PLACE", "first,last"), list("MYCELIUM_VOTE_COST_FLIGHT", "1,g"));
    for n in [30usize, 64].into_iter().filter(|n| on(&format!("base{n}"))) {
        for late in [false, true].into_iter().filter(|l| places.iter().any(|p| p == if *l { "last" } else { "first" })) {
            for concurrent in [false, true].into_iter().filter(|c| flights.iter().any(|f| f == if *c { "g" } else { "1" })) {
                for g in gs.iter().copied() {
                    let cell = Cell::base(n, g, Arm::Group, concurrent, late, ballots);
                    let name = format!("Base N={n} g={g} {} {}", if late { "last" } else { "first" },
                        if concurrent { "g in flight" } else { "1 in flight" });
                    let a = run_arms(&cell, &name, true, true, &mut rows, &mut cases, &mut out).await;
                    verdict(&mut out, &name, "sends ≤ Group's",
                        format!("{} ≤ {}? (no-route {})", a.rte.as_ref().map_or("—".into(), describe),
                            a.grp.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost()))),
                        at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost)));
                    let adm = a.rte.as_ref().map(admissions);
                    verdict(&mut out, &name, "admissions g − 1", adm.as_ref().map_or("—".into(), |m| m.0.clone()), adm.map(|m| m.1));
                }
            }
        }
    }

    // **TLS**: sends ≤ `Group`'s with `[tls]` on both arms; the handshake must finish within phase 1, or the votes flood.
    if on("tls") {
        #[cfg(feature = "tls")]
        for g in [3usize, 7] {
            let mut cell = Cell::base(30, g, Arm::Group, false, true, ballots);
            cell.tls = true;
            let name = format!("TLS N=30 g={g} last");
            let a = run_arms(&cell, &name, true, true, &mut rows, &mut cases, &mut out).await;
            verdict(&mut out, &name, "sends ≤ Group's",
                format!("{} ≤ {}? (no-route {}; route floods {} a ballot)", a.rte.as_ref().map_or("—".into(), describe),
                    a.grp.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost())),
                    a.rte.as_ref().map_or("—".into(), |c| format!("{:.2}", c.route_floods))),
                at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost)));
            let adm = a.rte.as_ref().map(admissions);
            verdict(&mut out, &name, "admissions g − 1", adm.as_ref().map_or("—".into(), |m| m.0.clone()), adm.map(|m| m.1));
        }
        #[cfg(not(feature = "tls"))]
        verdict(&mut out, "TLS", "run with --features tls", "not run: built without tls".into(), Some(false));
    }

    // **Sparse**: `writer_idle_timeout_secs = 1`, 2 s between ballots: every route has idled out before each ballot.
    if on("sparse") {
        let mut cell = Cell::base(30, 5, Arm::Group, false, true, ballots);
        cell.idle_secs = Some(1);
        cell.gap = Some(Duration::from_secs(2));
        let name = "Sparse N=30 g=5 last";
        let a = run_arms(&cell, name, true, true, &mut rows, &mut cases, &mut out).await;
        verdict(&mut out, name, "sends ≤ Group's",
            format!("{} ≤ {}? (no-route {}; warms opened, re-stamped {})", a.rte.as_ref().map_or("—".into(), describe),
                a.grp.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost())),
                a.rte.as_ref().map_or("—".into(), |c| format!("{}, {}; route floods {:.2} a ballot", c.warms[0], c.warms[1], c.route_floods))),
            at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost)));
    }

    // **Long run, shuffle active**: 200 ballots over at least 120 s.
    if on("long") {
        let mut cell = Cell::base(30, 5, Arm::Group, false, true, 200);
        // 610 ms start to start: the 200th ballot starts 121 s in (at 600 ms it started at 119.4 s, short of §8.6's 120).
        cell.pace = Some(Duration::from_millis(610));
        let name = "Long run N=30 g=5 last, 200 ballots";
        let a = run_arms(&cell, name, true, true, &mut rows, &mut cases, &mut out).await;
        let detail = a.rte.as_ref().map_or("—".into(), |c| {
            let s = c.sample.clone().unwrap_or_default();
            format!("run {:.0} s; route floods {:.3} a ballot, {:.0} in all; routed writers that ended while routed {} in {} samples",
                c.run_secs, c.route_floods, c.route_floods * c.ballots as f64, s.writer_ends, s.samples)
        });
        verdict(&mut out, name, "sends ≤ Group's, over ≥ 120 s",
            format!("{} ≤ {}? (no-route {}; {detail})", a.rte.as_ref().map_or("—".into(), describe),
                a.grp.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost()))),
            at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost))
                .map(|ok| ok && a.rte.as_ref().is_some_and(|c| c.run_secs >= 120.0)));
    }

    // **Cap**: g = 7, all seven rotating, cap forced to 2: sends ≤ the no-route arm's; the sampled bounds.
    if on("cap") {
        let mut cell = Cell::base(30, 7, Arm::Group, false, true, ballots);
        cell.route_cap = Some(2);
        let name = "Cap N=30 g=7 last, cap 2";
        let a = run_arms(&cell, name, true, true, &mut rows, &mut cases, &mut out).await;
        verdict(&mut out, name, "sends ≤ the no-route arm's",
            format!("{} ≤ {}? (Group {}; refusals, opened {})", a.rte.as_ref().map_or("—".into(), describe),
                a.nor.as_ref().map_or("—".into(), describe), a.grp.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost())),
                a.rte.as_ref().map_or("—".into(), |c| format!("{}, {}", c.warms[3], c.warms[0]))),
            at_most(a.rte.as_ref().map(Cost::cost), a.nor.as_ref().map(Cost::cost)));
        let s = a.rte.as_ref().and_then(|c| c.sample.clone());
        verdict(&mut out, name, "every sample: routes ≤ 2, live writers ≤ set",
            s.as_ref().map_or("—".into(), |s| format!("most routes {} (cap {}), most live writers {}, {} over in {} samples × 30 nodes",
                s.max_routes, s.cap, s.max_live, s.over, s.samples)),
            s.map(|s| s.samples > 0 && s.cap == 2 && s.max_routes <= 2 && s.over == 0));
    }

    // **Many groups**: each node in five groups of 5 (five partitions), rotating proposers: a voter hears up to 20
    // proposers, so more than `k` need a route and some are refused (the lead's decision: refusals > 0, asserted).
    if on("many") {
        let mut cell = Cell::base(30, 5, Arm::Group, true, false, 150);
        cell.groups = 5;
        let name = "Many groups N=30, 5 × g=5 a node";
        let a = run_arms(&cell, name, true, true, &mut rows, &mut cases, &mut out).await;
        verdict(&mut out, name, "sends ≤ Group's",
            format!("{} ≤ {}? (no-route {}; refusals, opened, re-stamped, direct {})", a.rte.as_ref().map_or("—".into(), describe),
                a.grp.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost())),
                a.rte.as_ref().map_or("—".into(), |c| format!("{}, {}, {}, {}", c.warms[3], c.warms[0], c.warms[1], c.warms[4]))),
            at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost)));
        verdict(&mut out, name, "refusals active (> 0)",
            a.rte.as_ref().map_or("—".into(), |c| format!("{} refusals", c.warms[3])), a.rte.as_ref().map(|c| c.warms[3] > 0));
        let s = a.rte.as_ref().and_then(|c| c.sample.clone());
        verdict(&mut out, name, "every sample: routes ≤ k, live writers ≤ set",
            s.as_ref().map_or("—".into(), |s| format!("most routes {} (k = {}), most live writers {}, {} over in {} samples × 30 nodes",
                s.max_routes, s.cap, s.max_live, s.over, s.samples)),
            s.map(|s| s.samples > 0 && s.max_routes <= s.cap && s.over == 0));
        let adm = a.rte.as_ref().map(admissions);
        verdict(&mut out, name, "admissions g − 1", adm.as_ref().map_or("—".into(), |m| m.0.clone()), adm.map(|m| m.1));
    }

    // **Restart**: one proposer shut down and started again mid-run, in each half; ballots paced 250 ms so the run
    // after it is back spans several reconnect backoffs.
    if on("restart") {
        let total = 80;
        let mut cell = Cell::base(30, 5, Arm::Group, false, true, total);
        cell.restart = true;
        cell.pace = Some(Duration::from_millis(250));
        let name = "Restart N=30 g=5 last";
        let a = run_arms(&cell, name, true, true, &mut rows, &mut cases, &mut out).await;
        let back_at = total / 4 + 5;
        let after = |c: &Cost| c.per_slot[back_at..].iter().map(|s| s.sends).sum::<u64>();
        // Every warm-up `Ping` of the half is charged to the ballots after the restart (no per-ballot attribution).
        let rte_after = a.rte.as_ref().map(|c| after(c) + (c.pings * c.ballots as f64).round() as u64);
        verdict(&mut out, name, "sends after the restart ≤ the no-route arm's",
            format!("routes {} (every Ping of the half included) ≤ no-route {}? over the {} ballots after it (Group {})",
                rte_after.map_or("—".into(), |v| v.to_string()), a.nor.as_ref().map_or("—".into(), |c| after(c).to_string()),
                total - back_at, a.grp.as_ref().map_or("—".into(), |c| after(c).to_string())),
            at_most(rte_after.map(|v| v as f64), a.nor.as_ref().map(|c| after(c) as f64)));
        // Its ballots' sends per remote vote frame by time since it was back, and the first that went direct.
        let direct_from = a.rte.as_ref().and_then(|c| c.per_slot.iter().filter(|s| s.since_back.is_some())
            .find(|s| s.sends == s.remote).and_then(|s| s.since_back));
        let timeline = a.rte.as_ref().map_or("—".into(), |c| c.per_slot.iter()
            .filter_map(|s| s.since_back.map(|t| format!("{t:.1} s: {:.2}", s.sends as f64 / s.remote.max(1) as f64)))
            .collect::<Vec<_>>().join(", "));
        verdict(&mut out, name, "direct again after it is back (about one backoff)",
            format!("sends per remote frame by time since back [{timeline}]; first all-direct ballot at {}; backoff {backoff} s, jittered ×0.5–1.5",
                direct_from.map_or("never".into(), |t| format!("{t:.1} s"))),
            a.rte.as_ref().map(|_| direct_from.is_some()));
    }

    // **Undialable**: no voter can dial one proposer; relays reach it. Paced 250 ms so the run spans several backoffs.
    if on("undialable") {
        // The two `Individual` arms interleaved ballot by ballot on one mesh (the lead's decision of 2026-12-16), 120
        // ballots 250 ms apart: 30 s, about six nominal backoffs.
        let mut cell = Cell::base(30, 5, Arm::Group, false, true, 120);
        cell.undialable = true;
        cell.interleave = true;
        cell.pace = Some(Duration::from_millis(250));
        let name = "Undialable N=30 g=5 last";
        let a = run_arms(&cell, name, true, false, &mut rows, &mut cases, &mut out).await;
        // **The criterion, restated by the lead on 2026-12-16** to measure the promise itself: copies handed to a
        // routed writer that is not connected, counted per send — at most one per vote frame its originator sent,
        // and none by a relay (#1016's rule).
        verdict(&mut out, name, "copies: ≤ 1 per originated vote frame, 0 relayed",
            a.rte.as_ref().map_or("—".into(), |c| format!("{} originated copies, {} relayed, at most {} for one vote frame",
                c.copies.0, c.copies.1, c.copies.2)),
            a.rte.as_ref().map(|c| c.copies.1 == 0 && c.copies.2 <= 1));
        // **The criterion as first stated** (§8.6: its sends ≤ the no-route arm's plus one copy per vote), judged on
        // the interleaved ballots too (#1017's review), with each arm's spread of sends per remote frame.
        let p_figs = |c: &Cost, on: bool| {
            let p = c.per_slot[0].proposer;
            let mine: Vec<&SlotCost> = c.per_slot.iter().filter(|s| s.proposer == p && s.routes_on == on).collect();
            let (s, r) = mine.iter().fold((0u64, 0u64), |(a, b), x| (a + x.sends, b + x.remote));
            let per: Vec<f64> = mine.iter().map(|x| x.sends as f64 / x.remote.max(1) as f64).collect();
            (s, r, per.iter().cloned().fold(f64::INFINITY, f64::min), per.iter().cloned().fold(0.0, f64::max), mine.len())
        };
        let first_stated = a.rte.as_ref().map(|c| {
            let (rs, rr, rlo, rhi, rn) = p_figs(c, true);
            let (ns, _, nlo, nhi, nn) = p_figs(c, false);
            let pings = c.pings_to.get(&c.per_slot[0].proposer).copied().unwrap_or(0);
            (format!("routes ballots ({rn}): {rs} + {pings} pings, {rlo:.0}–{rhi:.0} a remote frame; no-route ballots ({nn}): \
                {ns} + {rr} = {}, {nlo:.0}–{nhi:.0} a remote frame (scope arm {})", ns + rr,
                a.grp.as_ref().map_or("—".into(), |g| p_figs(g, true).0.to_string())), rs + pings <= ns + rr)
        });
        verdict(&mut out, name, "as first stated: its sends ≤ no-route + one copy per vote (interleaved)",
            first_stated.as_ref().map_or("—".into(), |f| f.0.clone()), first_stated.map(|f| f.1));
        verdict(&mut out, name, "the route floods, counted",
            a.rte.as_ref().map_or("—".into(), |c| format!("electorate_route_floods {:.0} in all", c.route_floods * c.ballots as f64)),
            a.rte.as_ref().map(|c| c.route_floods > 0.0));
        let dial = a.rte.as_ref().map(|c| {
            let cap = (c.run_secs / backoff).ceil() as u64;
            (c.dials.iter().map(|&(v, d, f)| (v, d, f.min(cap) + 1)).collect::<Vec<_>>(), c.run_secs)
        });
        verdict(&mut out, name, "dials per voter ≤ min(frames, ⌈T/backoff⌉) + 1, over ≥ 3 backoffs",
            dial.as_ref().map_or("—".into(), |(w, t)| format!("(voter, dials, bound): {w:?}; T = {t:.1} s, backoff {backoff} s")),
            dial.map(|(w, t)| !w.is_empty() && w.iter().all(|&(_, d, b)| d <= b) && t >= 3.0 * backoff));
    }

    // **Larger than `k`**: g = 15 > k = 10, no route by design: `Group` against unrouted `Individual`, reported.
    if on("bigg") {
        for late in [false, true] {
            let cell = Cell::base(30, 15, Arm::Group, false, late, ballots);
            let name = format!("Larger than k N=30 g=15 {}", if late { "last" } else { "first" });
            let a = run_arms(&cell, &name, true, true, &mut rows, &mut cases, &mut out).await;
            verdict(&mut out, &name, "report: Group against unrouted Individual",
                format!("{} against {} (no-route {})", a.grp.as_ref().map_or("—".into(), describe),
                    a.rte.as_ref().map_or("—".into(), describe), a.nor.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost()))),
                Some(true));
            verdict(&mut out, &name, "no route opens", a.rte.as_ref().map_or("—".into(), |c| format!("warms {:?}", c.warms)),
                a.rte.as_ref().map(|c| c.warms[0] + c.warms[1] == 0 && c.pings == 0.0));
        }
    }

    // **Cluster**: `cluster_propose`, no route by design: `Individual` sends ≤ `Cluster`'s.
    if on("cluster") {
        let mut cell = Cell::base(30, 30, Arm::Group, false, false, ballots);
        cell.cluster = true;
        let name = "Cluster N=30";
        let a = run_arms(&cell, name, true, false, &mut rows, &mut cases, &mut out).await;
        verdict(&mut out, name, "Individual sends ≤ Cluster's",
            format!("{} ≤ cluster-scope {}?", a.rte.as_ref().map_or("—".into(), describe),
                a.grp.as_ref().map_or("—".into(), |c| format!("{:.1}", c.cost()))),
            at_most(a.rte.as_ref().map(Cost::cost), a.grp.as_ref().map(Cost::cost)));
        verdict(&mut out, name, "no route opens", a.rte.as_ref().map_or("—".into(), |c| format!("warms {:?}", c.warms)),
            a.rte.as_ref().map(|c| c.warms[0] + c.warms[1] == 0 && c.pings == 0.0));
    }

    // **Roster control**: a plain group, ordinary slots: no route opens (the maintainer's decision of 2026-12-16).
    if on("roster") {
        let mut cell = Cell::base(30, 5, Arm::Group, false, true, ballots);
        cell.electorate = false;
        let name = "Roster control N=30 g=5 last";
        let a = run_arms(&cell, name, false, false, &mut rows, &mut cases, &mut out).await;
        verdict(&mut out, name, "no route opens", a.rte.as_ref().map_or("—".into(), |c| format!("warms {:?}", c.warms)),
            a.rte.as_ref().map(|c| c.warms[0] + c.warms[1] == 0 && c.pings == 0.0));
    }

    print_table(&rows);
    eprintln!("| cell | criterion | measured | verdict |");
    eprintln!("|---|---|---|---|");
    for v in &out { eprintln!("| {} | {} | {} | {} |", v.cell, v.criterion, v.measured, verdict_word(v.pass)); }
    // A `None` verdict is a criterion whose comparison arm was not measured, its loss explained; any other is a failure
    // recorded above (the routes arm, or fewer than half the arms).
    let failed: Vec<String> = out.iter().filter(|v| v.pass == Some(false)).map(|v| format!("{}: {}", v.cell, v.criterion)).collect();
    assert!(failed.is_empty(), "§8.6 criteria failed: {failed:#?}");
}
