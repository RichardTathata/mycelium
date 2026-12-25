//! **Where a phase-2 vote goes** (#874; `ConsensusEngine::phase2_vote_scope`; `docs/design/consensus-votes-individual.md`
//! §9). A node's listener sends its one vote `Individual(proposer)` for a `Cluster` or `Groups` proposal and for a
//! verified electorate a route can carry, and at the group's scope otherwise. Until 3.0.0 a configuration switch turned
//! this off (`deprecations.md` §262); there is none now, and there is one vote form.
//!
//! What each test holds:
//! - [`a_voter_sends_one_vote_frame_a_ballot`]: the bound vote alone, no second form;
//! - [`a_third_member_of_an_electorate_admits_no_phase_two_vote`]: only the proposer admits an electorate's votes (its
//!   control, a vote every member admits, is the plain group's test);
//! - [`a_pair_commits_both_ways_when_one_voter_has_no_view_of_the_electorate`]: two voters that address their votes
//!   differently, each proposing to the other;
//! - the rule (design note §9, deprecations §229): [`a_plain_group_votes_at_the_groups_scope`],
//!   [`a_default_voter_in_a_verified_electorate_votes_individual_and_warms_a_route`],
//!   [`a_cluster_ballot_votes_individual`], [`a_group_scope_vote_beside_an_individual_one_is_counted_and_both_commit`]
//!   and [`an_electorate_larger_than_k_votes_at_the_groups_scope_without_a_direct_route`]. The tests above them that
//!   send votes `Individual` on a `Group` proposal declare it a verified electorate ([`Nodes::declare`]);
//! - [`a_cross_group_proposal_commits_with_votes_to_the_proposer`]: the `cross_group_propose` path, from a member of
//!   one group and from a node in neither (which hears no vote at the groups' scope);
//! - [`a_vote_reaches_an_unpeered_proposer_through_a_relay_that_does_not_admit_it`] and
//!   [`ballots_commit_over_random_partial_meshes_with_votes_to_the_proposer`]: a partial mesh, where a vote with no
//!   direct route floods and relays carry it without admitting it — beside
//!   `lib_tests::test_individual_consumers_over_random_partial_meshes`, the same meshes with signals and RPC too.
//!
//! A member the quorum did not need may answer only after the decision reached its node, with a refusal and no vote
//! (#951): the proposer's wait for its voters ([`Nodes::proposer_heard`]) takes either answer, and
//! [`a_member_that_hears_the_proposal_after_the_decision_refuses_it_and_is_not_waited_for`] forces that order. It failed
//! first on the wait for the vote.
//!
//! Listeners run on every node before any proposal, readiness is a structural poll, and no test sleeps a fixed time
//! (`docs/wiki/dev/testing/testing.md`). In a partial mesh the poll is a marker every node re-emits each second until
//! every other node has admitted it ([`Nodes::markers`]): the first version polled only "every node has a peer", and
//! one run in about three lost three nodes' votes to writers still dialling (the ballot committed without them). A
//! negative ("this node admitted no vote") is read once a later signal from the same voters has reached the observer,
//! so a vote that was coming would have had its chance.

use crate::consensus::{consensus_kind, decode_consensus_msg, ConsensusConfig, ConsensusListenerHandle, ConsensusMsg, ConsensusResult};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, GroupQuorum, NodeId, SignalScope};
use bytes::Bytes;
use std::{collections::BTreeMap, sync::Arc, time::Duration};

const GROUP: &str = "votes2p";
const MARKER: &str = "test.votes2p.marker";

/// Polls `f` until it holds or `within` passes; the caller asserts on what it returns.
async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() { return true; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f()
}

fn scope_label(scope: &SignalScope) -> &'static str {
    match scope {
        SignalScope::Cluster => "cluster",
        SignalScope::Group(_) => "group",
        SignalScope::Groups(_) => "groups",
        SignalScope::Individual(_) => "individual",
    }
}

/// The phase-2 votes each node admitted from another node, counted by `(receiver, sender, form, scope, slot)`; and the
/// refusals of a proposal (`Nack`), by `(receiver, sender, slot, seen_ballot)`.
#[derive(Default)]
struct Tap {
    /// Every consensus message under the vote kind each node admitted from another, `(receiver, sender, variant)`: the
    /// variant's name, or `undecoded`. Promises travel under the same kind.
    variants: papaya::HashMap<(usize, usize, String), u64>,
    counts:  papaya::HashMap<(usize, usize, &'static str, &'static str, String), u64>,
    refusals: papaya::HashMap<(usize, usize, String, u64), u64>,
}

impl Tap {
    fn snapshot(&self) -> BTreeMap<(usize, usize, &'static str, &'static str, String), u64> {
        self.counts.pin().iter().map(|(k, v)| (k.clone(), *v)).collect()
    }

    /// The vote (`bound`) `receiver` admitted from `sender` for `slot`, with the scope it came at.
    fn seen(&self, receiver: usize, sender: usize, slot: &str) -> Vec<(&'static str, &'static str)> {
        self.snapshot().into_keys()
            .filter(|(r, s, _, _, sl)| *r == receiver && *s == sender && sl == slot)
            .map(|(_, _, form, scope, _)| (form, scope))
            .collect()
    }

    /// The ballots `sender`'s refusals of the proposal for `slot` named (`seen_ballot`), as `receiver` admitted them.
    fn refusals_at(&self, receiver: usize, sender: usize, slot: &str) -> Vec<u64> {
        self.refusals.pin().keys()
            .filter(|(r, s, sl, _)| *r == receiver && *s == sender && sl == slot)
            .map(|(.., b)| *b)
            .collect()
    }

    /// Every phase-2 vote admitted by a node other than `proposer`.
    fn at_others(&self, proposer: usize) -> Vec<(usize, usize, &'static str, &'static str, String)> {
        self.snapshot().into_keys().filter(|(r, ..)| *r != proposer).collect()
    }
}

/// `n` nodes. `cfg_of(i, cfg)` adjusts node `i`'s configuration (after its port is set). Listeners and a vote tap on
/// every node; the nodes in `group` join [`GROUP`]. No readiness wait: the caller polls for the shape it needs.
struct Nodes {
    agents:     Vec<Arc<GossipAgent>>,
    tap:        Arc<Tap>,
    _listeners: Vec<ConsensusListenerHandle>,
    tasks:      Vec<tokio::task::JoinHandle<()>>,
}

impl Nodes {
    async fn start(n: usize, group: &[usize], mut cfg_of: impl FnMut(usize, &mut GossipConfig, &[NodeId])) -> Nodes {
        let ports: Vec<u16> = (0..n).map(|_| alloc_port()).collect();
        let ids: Vec<NodeId> = ports.iter().map(|p| NodeId::new("127.0.0.1", *p).unwrap()).collect();
        let mut agents = Vec::with_capacity(n);
        for i in 0..n {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = ports[i];
            cfg.health_check_max_jitter_ms = 50;
            // `[persistence]` on every node, so any group here can be declared a verified electorate (a member without it
            // refuses the genesis); votes go `Individual` on a `Group` proposal only from a node that holds one (§229).
            let base = std::env::temp_dir().join(format!("mycelium-votes2p-{}", ports[i]));
            let _ = std::fs::remove_dir_all(&base);
            cfg.persistence = Some({
                let mut persistence = crate::config::PersistenceConfig::new(base);
                persistence.sync_mode = crate::config::SyncMode::Flush;
                persistence.snapshot_wal_threshold = 1_000;
                persistence.snapshot_interval_secs = 3_600;
                persistence
            });
            cfg_of(i, &mut cfg, &ids);
            agents.push(Arc::new(GossipAgent::new(ids[i].clone(), cfg)));
        }
        for (i, a) in agents.iter().enumerate() {
            if let Err(e) = a.start().await { panic!("node {i} (port {}) did not start: {e}", ports[i]); }
        }
        // Listeners on every node before any proposal (testing.md § Multi-node consensus tests).
        let listeners = agents.iter().map(|a| a.consensus().start_consensus_listener(ConsensusConfig::default())).collect();
        let tap = Arc::new(Tap::default());
        let index: Arc<std::collections::HashMap<NodeId, usize>> = Arc::new(ids.iter().cloned().enumerate().map(|(i, id)| (id, i)).collect());
        let tasks = agents.iter().enumerate().flat_map(|(me, a)| {
            // A tap never counts toward the kind's fill, and sees every admitted delivery.
            let mut rx = a.task_ctx.signal_handlers.register_tap(Arc::from(consensus_kind::VOTE), 65_536);
            let (tap_v, index_v) = (Arc::clone(&tap), Arc::clone(&index));
            let votes = tokio::spawn(async move {
                let (tap, index) = (tap_v, index_v);
                while let Some(sig) = rx.recv().await {
                    let Some(&from) = index.get(&sig.sender) else { continue };
                    if from == me { continue; }
                    let msg = decode_consensus_msg(&sig.payload);
                    let variant = msg.as_ref().map_or_else(|| "undecoded".to_string(), |m| {
                        format!("{m:?}").split(|c: char| !c.is_alphanumeric()).next().unwrap_or("").to_string()
                    });
                    tap.variants.pin().update_or_insert((me, from, variant), |c| c + 1, 1);
                    let (form, slot) = match msg {
                        Some(ConsensusMsg::VoteForValue { slot, .. }) => ("bound", slot),
                        _ => continue,
                    };
                    tap.counts.pin().update_or_insert((me, from, form, scope_label(&sig.scope), slot.to_string()), |c| c + 1, 1);
                }
            });
            // A member's refusal of a proposal: the `Nack` only a refused proposal carries (`emit_refusal`).
            let mut rx = a.task_ctx.signal_handlers.register_tap(Arc::from(consensus_kind::NACK), 65_536);
            let (tap, index) = (Arc::clone(&tap), Arc::clone(&index));
            let refusals = tokio::spawn(async move {
                while let Some(sig) = rx.recv().await {
                    let Some(&from) = index.get(&sig.sender) else { continue };
                    if from == me { continue; }
                    if let Some(ConsensusMsg::Nack { slot, seen_ballot }) = decode_consensus_msg(&sig.payload) {
                        tap.refusals.pin().update_or_insert((me, from, slot.to_string(), seen_ballot), |c| c + 1, 1);
                    }
                }
            });
            [votes, refusals]
        }).collect();
        for &m in group { agents[m].mesh().join_group(GROUP); }
        Nodes { agents, tap, _listeners: listeners, tasks }
    }

    /// A full mesh: every node knows every other, and every member's roster is the whole group.
    async fn full_mesh_ready(&self, group: &[usize]) {
        let n = self.agents.len();
        let ok = until(Duration::from_secs(20), || self.agents.iter().all(|a| {
            a.peers().len() == n - 1 && a.peer_list_tx.borrow().len() == n - 1
        }) && group.iter().all(|&m| self.agents[m].mesh().group_members(GROUP).len() == group.len())).await;
        assert!(ok, "the mesh never settled: peers {:?}, rosters {:?}",
            self.agents.iter().map(|a| a.peers().len()).collect::<Vec<_>>(),
            group.iter().map(|&m| self.agents[m].mesh().group_members(GROUP).len()).collect::<Vec<_>>());
    }

    /// [`GROUP`] made a verified electorate of `group`'s members: the first member declares the roster, and every member
    /// adopts it. A genesis needs every member's answer; retried while merely undecided.
    async fn declare(&self, group: &[usize]) {
        let mut declared = Err(crate::ElectorateError::NotDecided(String::new()));
        for _ in 0..3 {
            declared = self.agents[group[0]].declare_electorate(GROUP, false).await;
            if !matches!(declared, Err(crate::ElectorateError::NotDecided(_))) { break; }
        }
        assert!(declared.is_ok(), "the electorate was never declared: {declared:?}");
        let ok = until(Duration::from_secs(20), || group.iter().all(|&m| crate::agent::electorate::view(&self.agents[m].task_ctx, GROUP).is_some())).await;
        assert!(ok, "a member never adopted the electorate");
    }

    /// Whether `sender` answered the proposal for `slot`, decided at `decided`, with a refusal `receiver` admitted that
    /// is #951's case: at the decided ballot, which the refuser's floor names when it heard the proposal after the
    /// decision. A refusal at any other ballot says something else refused, and is no answer, even from a node that has
    /// since learned the decision (#954's review, rounds 1 and 2).
    fn refused_after_decision(&self, receiver: usize, sender: usize, slot: &str, decided: u64) -> bool {
        self.tap.refusals_at(receiver, sender, slot).contains(&decided)
    }

    /// Waits until every node in `voters` has answered `proposer`'s proposal for `slot` there: its vote admitted,
    /// or its refusal after the decision ([`Self::refused_after_decision`]). A member the quorum did not need can hear
    /// the proposal only after the decision has reached its node, and then refuses it at the decided floor (#951; until
    /// then this waited for its vote, and timed out). Returns the voters whose votes `proposer` admitted:
    /// never none, the commit counted one.
    async fn proposer_heard(&self, proposer: usize, voters: &[usize], slot: &str, res: &ConsensusResult) -> Vec<usize> {
        let ConsensusResult::Committed { ballot: decided, .. } = res else { panic!("{slot}: not committed: {res:?}") };
        let decided = *decided;
        let ok = until(Duration::from_secs(10), || voters.iter().all(|&v| {
            !self.tap.seen(proposer, v, slot).is_empty() || self.refused_after_decision(proposer, v, slot, decided)
        })).await;
        assert!(ok, "{slot}: node {proposer} did not hear an answer — its vote or a refusal at the decided \
            ballot {decided} — from each of {voters:?}: votes {:?}, refusals {:?}", self.tap.snapshot(),
            self.tap.refusals.pin().iter().map(|(k, v)| (k.clone(), *v)).collect::<Vec<_>>());
        let voted: Vec<usize> = voters.iter().copied().filter(|&v| !self.tap.seen(proposer, v, slot).is_empty()).collect();
        assert!(!voted.is_empty(), "{slot}: node {proposer} committed with no vote from {voters:?}");
        voted
    }

    /// Each node in `from` emits a marker at `scope`, again each second until every node in `to` (other than the
    /// emitter) has admitted every marker — so a frame those nodes emitted before it has had its chance to arrive. A
    /// signal is best effort: one sent while a writer is still dialling is lost, and the re-emission is what turns
    /// "racing the mesh's formation" into "never" (the sibling `test_individual_consumers_over_random_partial_meshes`
    /// re-emits for the same reason). Before a ballot it is also the readiness poll of a partial mesh: every node
    /// reaches every other.
    async fn markers(&self, from: &[usize], to: &[usize], scope: SignalScope) {
        let mut rxs: Vec<_> = to.iter().map(|&t| {
            let want: Vec<String> = from.iter().filter(|&&f| f != t).map(usize::to_string).collect();
            (t, self.agents[t].mesh().signal_rx(MARKER), want)
        }).collect();
        for _round in 0..20 {
            for &f in from {
                assert!(self.agents[f].mesh().emit(MARKER, scope.clone(), Bytes::from(f.to_string())));
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            for (_, rx, want) in &mut rxs {
                while !want.is_empty() {
                    let Ok(Some(sig)) = tokio::time::timeout_at(deadline, rx.recv()).await else { break };
                    want.retain(|w| w.as_bytes() != &sig.payload[..]);
                }
            }
            if rxs.iter().all(|(_, _, want)| want.is_empty()) { return; }
        }
        let missing: Vec<_> = rxs.iter().filter(|(_, _, w)| !w.is_empty()).map(|(t, _, w)| (*t, w.clone())).collect();
        panic!("markers never admitted after 20 rounds (node, from whom): {missing:?}");
    }

    async fn stop(self) {
        for t in &self.tasks { t.abort(); }
        for a in self.agents {
            a.shutdown().await;
            let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("mycelium-votes2p-{}", a.node_id().to_socket_addr().port())));
        }
    }
}

/// Every node bootstraps to node 0. Up to nine nodes on defaults that settles into a full mesh (`resolved_fanout` is
/// every known peer, and no node knows enough peers for SWIM's de-pin).
fn star(i: usize, cfg: &mut GossipConfig, ids: &[NodeId]) {
    cfg.bootstrap_peers = if i == 0 { vec![] } else { vec![ids[0].clone()] };
}

fn committed(res: &ConsensusResult) -> bool { matches!(res, ConsensusResult::Committed { .. }) }

/// **A voter sends one vote a ballot.** Two nodes, a cluster proposal whose quorum is both: under the vote kind the
/// proposer admits from the voter its promises and one `VoteForValue`, and nothing else — no second, unbound form, and
/// nothing it cannot decode. Seen failing first (2026-12-25) with the listener still sending the unbound form after the
/// bound one: `VoteWithLocality` among the variants.
#[tokio::test]
async fn a_voter_sends_one_vote_frame_a_ballot() {
    let nodes = Nodes::start(2, &[], star).await;
    nodes.full_mesh_ready(&[]).await;
    let slot = "votes2p/one-form";
    let res = nodes.agents[0].consensus().cluster_propose(slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    assert!(committed(&res), "{res:?}");
    assert_eq!(nodes.proposer_heard(0, &[1], slot, &res).await, vec![1]);
    // A later signal from the voter over the same link: a second vote frame would have come before it.
    nodes.markers(&[1], &[0], SignalScope::Cluster).await;
    let others: Vec<_> = nodes.tap.variants.pin().iter()
        .filter(|((r, s, v), _)| (*r, *s) == (0, 1) && !v.starts_with("PrepareAck"))
        .map(|((.., v), n)| (v.clone(), *n)).collect();
    assert_eq!(others, vec![("VoteForValue".to_string(), 1)], "what the proposer admitted from its voter beside promises");
    nodes.stop().await;
}

/// **Only the proposer admits an electorate's votes.** Three members in a full mesh, the group a verified electorate (a
/// plain group's votes stay at its scope, §229: [`a_plain_group_votes_at_the_groups_scope`], which is this test's
/// control: there every member admits the others' votes). Node 0 proposes to the group and admits each voter's vote
/// addressed `Individual` to it, and neither other member admits a phase-2 vote. Seen failing first (2026-12-07) with
/// the scope choice reverted: node 0 admitted node 1's votes at `group`, and nodes 1 and 2 had admitted each other's.
#[tokio::test]
async fn a_third_member_of_an_electorate_admits_no_phase_two_vote() {
    let group = [0, 1, 2];
    let nodes = Nodes::start(3, &group, star).await;
    nodes.full_mesh_ready(&group).await;
    nodes.declare(&group).await; // a verified electorate: votes `Individual` there (§229)
    let slot = "votes2p/third";
    let res = nodes.agents[0].consensus().group_propose(GROUP, slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    assert!(committed(&res), "{res:?}");
    for v in nodes.proposer_heard(0, &[1, 2], slot, &res).await {
        assert_eq!(nodes.tap.seen(0, v, slot), vec![("bound", "individual")], "node {v}'s vote at node 0: {:?}", nodes.tap.snapshot());
    }
    nodes.markers(&[1, 2], &[1, 2], SignalScope::Group(Arc::from(GROUP))).await;
    // The genesis ballot (`electorate/…`) is not counted: it is voted before any member holds the electorate,
    // so its votes go at the group's scope (`phase2_vote_scope`).
    let others: Vec<_> = nodes.tap.at_others(0).into_iter().filter(|k| k.4 == slot).collect();
    assert_eq!(others, vec![], "a member other than the proposer admitted a phase-2 vote");
    nodes.stop().await;
}

/// **A member that hears the proposal after the decision refuses it, and is not waited for** (#951). Three members,
/// node 2's listener is held (`consensus::hold_proposals`) until node 0's proposal has committed on
/// node 1's vote and the decision has reached node 2's store (`consensus/decided/…`). Released, node 2 reads the
/// decided floor and refuses (`claim`'s `ballot > floor`): a `Nack` to node 0, no vote. A busy runtime does this now and
/// then to any member the quorum did not need, and every test here that waits for the proposer to hear its voters
/// ([`Nodes::proposer_heard`]) waited for that member's vote until its bound ran out.
#[tokio::test]
async fn a_member_that_hears_the_proposal_after_the_decision_refuses_it_and_is_not_waited_for() {
    let group = [0, 1, 2];
    let nodes = Nodes::start(3, &group, star).await;
    nodes.full_mesh_ready(&group).await;
    nodes.declare(&group).await; // a verified electorate: votes `Individual` there (§229)
    let slot = "votes2p/after-decision";
    let held = crate::consensus::hold_proposals(nodes.agents[2].node_id(), slot);
    let res = nodes.agents[0].consensus().group_propose(GROUP, slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    assert!(committed(&res), "{res:?}");
    let decided = format!("{}{slot}", crate::consensus::consensus_ns::DECIDED);
    let reached = until(Duration::from_secs(10), || nodes.agents[2].kv().get(&decided).is_some()).await;
    assert!(reached, "the decision never reached node 2");
    let engaged = until(Duration::from_secs(10), || held.reached() >= 1).await;
    assert!(engaged, "node 2's listener never reached the held proposal");
    drop(held);
    assert_eq!(nodes.proposer_heard(0, &[1, 2], slot, &res).await, vec![1], "node 2 refused, and cast no vote");
    let ConsensusResult::Committed { ballot, .. } = res else { unreachable!() };
    assert_eq!(nodes.tap.refusals_at(0, 2, slot), vec![ballot], "node 2's refusal, at the decided ballot, reached node 0");
    assert!(nodes.tap.seen(0, 1, slot).iter().all(|(_, s)| *s == "individual"), "{:?}", nodes.tap.snapshot());
    nodes.stop().await;
}

/// **Two voters that address their votes differently decide each other's proposals.** A verified electorate of two, so
/// each proposal needs the other's vote. Node 1's vote-scope choice reads no electorate view
/// (`TEST_VOTES_AT_PROPOSAL_SCOPE`), as a member that has not adopted the electorate yet. Node 0's vote reaches node 1
/// `Individual`; node 1's reaches node 0 at the group's scope; both proposals commit — the proposer counts a vote
/// whatever its scope (design §2.6). Until 3.0.0 this pair was one node with the switch on and one with it off. Seen
/// failing first (2026-12-07) with the scope choice reverted: node 0's votes reached node 1 at `group`.
#[tokio::test]
async fn a_pair_commits_both_ways_when_one_voter_has_no_view_of_the_electorate() {
    let group = [0, 1];
    let nodes = Nodes::start(2, &group, star).await;
    nodes.full_mesh_ready(&group).await;
    nodes.declare(&group).await; // a verified electorate: votes `Individual` there (§229)
    let id1 = nodes.agents[1].node_id().to_string();
    crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().insert(id1.clone());
    for (proposer, voter, want) in [(0, 1, "group"), (1, 0, "individual")] {
        let slot = format!("votes2p/mixed/{proposer}");
        let res = nodes.agents[proposer].consensus().group_propose(GROUP, &slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
        assert!(committed(&res), "node {proposer} proposing, node {voter} voting: {res:?}");
        // Both members are the quorum: the voter voted before the commit.
        assert_eq!(nodes.proposer_heard(proposer, &[voter], &slot, &res).await, vec![voter]);
        assert_eq!(nodes.tap.seen(proposer, voter, &slot), vec![("bound", want)], "node {voter}'s vote at node {proposer}");
    }
    crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().remove(&id1);
    nodes.stop().await;
}

// ── #874 PR 4: where a vote goes (the maintainer's decision of 2026-12-16; design note §9, §229) ─────────────────────
//
// A vote goes `Individual` to the proposer only for a `Cluster` (or `Groups`)
// proposal, or a `Group` proposal of a verified electorate this voter holds (`ConsensusEngine::phase2_vote_scope`). A
// plain group's vote stays at the group's scope.

/// The proposal for `slot` from `proposer`, held at `held` (`consensus::hold_proposals`) until it commits, so the
/// quorum is the other voter's vote. Returns the scope `proposer` admitted that voter's vote at.
async fn held_ballot(nodes: &Nodes, proposer: usize, held: usize, voter: usize, slot: &str) -> Vec<(&'static str, &'static str)> {
    let hold = crate::consensus::hold_proposals(nodes.agents[held].node_id(), slot);
    let res = nodes.agents[proposer].consensus().group_propose(GROUP, slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    drop(hold);
    assert!(committed(&res), "{slot}: {res:?}");
    assert!(nodes.proposer_heard(proposer, &[voter], slot, &res).await.contains(&voter), "{slot}: node {voter} decided it");
    nodes.tap.seen(proposer, voter, slot)
}

/// **(a) A plain group votes at its own scope.** Three members of a plain `grp/` roster (no
/// electorate). Node 0 proposes; each voter's vote reaches it at `group`, and each other
/// member admits it, as before #874. Seen failing first (2026-12-16) on the PR's previous head, which sent
/// every vote `Individual`: node 0 admitted node 1's votes at `individual`.
#[tokio::test]
async fn a_plain_group_votes_at_the_groups_scope() {
    let group = [0, 1, 2];
    let nodes = Nodes::start(3, &group, star).await;
    nodes.full_mesh_ready(&group).await;
    let slot = "votes2p/plain";
    let res = nodes.agents[0].consensus().group_propose(GROUP, slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    assert!(committed(&res), "{res:?}");
    let voted = nodes.proposer_heard(0, &[1, 2], slot, &res).await;
    for &v in &voted {
        let seen = nodes.tap.seen(0, v, slot);
        assert!(seen.iter().all(|(_, s)| *s == "group"), "node {v}'s votes at node 0: {seen:?}, want group");
    }
    let ok = until(Duration::from_secs(10), || voted.iter().all(|&v| !nodes.tap.seen(3 - v, v, slot).is_empty())).await;
    assert!(ok, "each member admits the other's group-scoped votes: {:?}", nodes.tap.snapshot());
    for a in &nodes.agents { assert_eq!(a.system_stats().electorate_routes, 0, "a plain group opens no route"); }
    nodes.stop().await;
}

/// **(b) A verified electorate votes `Individual` and warms a route, on the default configuration.** The 14-node mesh
/// of the route tests ([`route_mesh`]), an electorate of node 0 and two nodes that do not
/// forward to it. Each voter's votes reach node 0 `Individual`, and each voter holds a route to it. Seen failing with
/// `phase2_vote_scope` planted to keep every proposal's scope (the votes at `group`).
#[tokio::test]
async fn a_default_voter_in_a_verified_electorate_votes_individual_and_warms_a_route() {
    let (nodes, _tallies, voters) = route_mesh(2).await;
    let id0 = nodes.agents[0].node_id().clone();
    for v in route_ballot(&nodes, &voters, WARM, ConsensusConfig::default()).await {
        let seen = nodes.tap.seen(0, v, WARM);
        assert!(seen.iter().all(|(_, s)| *s == "individual"), "node {v}'s votes at node 0: {seen:?}");
    }
    for &v in &voters {
        assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "node {v} holds a route to node 0");
    }
    nodes.stop_routes().await;
}

/// **An electorate larger than `k` votes at the group's scope where the voter has no direct route** (#1003's review,
/// round 2). The 14-node mesh (`k` = 8), an electorate of node 0 and eight nodes that do not forward to it: `g` = 9 >
/// `k`, so no route opens, and an unrouted `Individual` vote was not shown cheaper there (§8.10's g > k cells). Each
/// voter's votes reach node 0 at `group`, and no voter holds a route. Seen failing first (2026-12-16) on the round-1
/// rule, which sent every verified electorate's votes `Individual`: "node 1's votes at node 0: [("bound",
/// "individual"), ("legacy", "individual")], want group".
#[tokio::test]
async fn an_electorate_larger_than_k_votes_at_the_groups_scope_without_a_direct_route() {
    let (nodes, _tallies, voters) = route_mesh(8).await;
    let id0 = nodes.agents[0].node_id().clone();
    let k = mycelium_core::config::resolved_fanout(0, 0, ROUTE_N - 1);
    assert!(voters.len() + 1 > k, "g = {} must exceed k = {k}", voters.len() + 1);
    for v in route_ballot(&nodes, &voters, WARM, ConsensusConfig::default()).await {
        let seen = nodes.tap.seen(0, v, WARM);
        assert!(seen.iter().all(|(_, s)| *s == "group"), "node {v}'s votes at node 0: {seen:?}, want group");
    }
    for &v in &voters {
        assert!(!nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "node {v}: no route for a group larger than k");
    }
    nodes.stop_routes().await;
}

/// **(c) A `Cluster` ballot votes `Individual`.** Three nodes, no group; node 0's cluster
/// proposal commits, every voter's vote reaches it `Individual`, and no other node admits one. Seen failing with
/// `phase2_vote_scope` planted to keep every proposal's scope (the votes at `cluster`).
#[tokio::test]
async fn a_cluster_ballot_votes_individual() {
    let nodes = Nodes::start(3, &[], star).await;
    nodes.full_mesh_ready(&[]).await;
    let slot = "votes2p/cluster/0";
    let res = nodes.agents[0].consensus().cluster_propose(slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    assert!(committed(&res), "{res:?}");
    for v in nodes.proposer_heard(0, &[1, 2], slot, &res).await {
        let seen = nodes.tap.seen(0, v, slot);
        assert!(seen.iter().all(|(_, s)| *s == "individual"), "node {v}'s votes at node 0: {seen:?}");
    }
    nodes.markers(&[1, 2], &[1, 2], SignalScope::Cluster).await;
    assert_eq!(nodes.tap.at_others(0), vec![], "a node other than the proposer admitted a phase-2 vote");
    nodes.stop().await;
}

/// **(d) A group-scope vote beside an `Individual` one: the proposer counts both, and both ballots commit.** Three
/// members of a verified electorate. Node 2's vote-scope choice is forced to the group's
/// scope (`TEST_VOTES_AT_PROPOSAL_SCOPE` returns before any electorate view is read; driving a member that has
/// not adopted the electorate is not cheap, since a genesis needs every member's answer), node 1's is not. Each ballot
/// holds one voter so the other's vote decides it: node 1's vote reaches node 0 `Individual`, node 2's at `group`, and
/// both commit — the proposer counts a vote whatever its scope, so voters that choose differently still decide. This
/// does not test the rule itself; (a), (b) and the g > k test gate that. Seen failing first (2026-12-16) on the PR's
/// previous rule, every vote `Individual` (the hook planted in): node 2's votes reached node 0 at
/// `individual`.
#[tokio::test]
async fn a_group_scope_vote_beside_an_individual_one_is_counted_and_both_commit() {
    let group = [0, 1, 2];
    let nodes = Nodes::start(3, &group, star).await;
    nodes.full_mesh_ready(&group).await;
    nodes.declare(&group).await;
    let id2 = nodes.agents[2].node_id().to_string();
    crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().insert(id2.clone());
    let with_view = held_ballot(&nodes, 0, 2, 1, "votes2p/views/1").await;
    let without = held_ballot(&nodes, 0, 1, 2, "votes2p/views/2").await;
    crate::consensus::TEST_VOTES_AT_PROPOSAL_SCOPE.pin().remove(&id2);
    assert!(!with_view.is_empty() && with_view.iter().all(|(_, s)| *s == "individual"), "node 1 (the view): {with_view:?}");
    assert!(!without.is_empty() && without.iter().all(|(_, s)| *s == "group"), "node 2 (no view): {without:?}");
    nodes.stop().await;
}

/// **The cross-group path.** Groups `alpha` = {0, 1} and `beta` = {2, 3}, a quorum of
/// both members in each. A proposal from node 0 (in `alpha`) commits, and from node 4 (in neither) too. No node but
/// the proposer admits a phase-2 vote. Node 4's case is new with votes to the proposer: a vote at `Groups([alpha, beta])` is not
/// admitted at a node outside both groups, so before it node 4 heard no vote and timed out (design §2.5, admission).
/// Seen failing first with the scope choice reverted: node 4's proposal ended `Timeout { votes_last_ballot: 0, .. }`
/// while node 0 had admitted the other members' votes at `groups` (with node 0 proposing first, its own case failed on
/// the `groups` scope of node 1's votes).
#[tokio::test]
async fn a_cross_group_proposal_commits_with_votes_to_the_proposer() {
    let nodes = Nodes::start(5, &[], star).await;
    for (m, g) in [(0, "alpha"), (1, "alpha"), (2, "beta"), (3, "beta")] { nodes.agents[m].mesh().join_group(g); }
    let ok = until(Duration::from_secs(20), || nodes.agents.iter().all(|a| {
        a.peers().len() == 4 && a.peer_list_tx.borrow().len() == 4
            && a.mesh().group_members("alpha").len() == 2 && a.mesh().group_members("beta").len() == 2
    })).await;
    assert!(ok, "the mesh never settled");
    let groups = || vec![
        GroupQuorum { group: "alpha".into(), quorum: 0.5, veto: false },
        GroupQuorum { group: "beta".into(),  quorum: 0.5, veto: false },
    ];
    let mut cfg = ConsensusConfig::default();
    cfg.max_ballots = 1;
    for proposer in [4, 0] {
        let slot = format!("votes2p/cross/{proposer}");
        let res = nodes.agents[proposer].consensus().cross_group_propose(&slot, Bytes::from_static(b"v"), groups(), cfg.clone()).await;
        assert!(committed(&res), "node {proposer}'s cross-group proposal: {res:?}; votes admitted {:?}", nodes.tap.snapshot());
        let voters: Vec<usize> = (0..4).filter(|&v| v != proposer).collect();
        for v in nodes.proposer_heard(proposer, &voters, &slot, &res).await {
            let seen = nodes.tap.seen(proposer, v, &slot);
            assert!(seen.iter().all(|(_, s)| *s == "individual"), "node {v}'s votes at node {proposer}: {seen:?}");
        }
    }
    nodes.markers(&[0, 1, 2, 3], &[0, 1, 2, 3], SignalScope::Cluster).await;
    // Each slot names its proposer last.
    let stray: Vec<_> = nodes.tap.snapshot().into_keys()
        .filter(|(r, _, _, _, sl)| !sl.ends_with(&format!("/{r}")))
        .collect();
    assert_eq!(stray, vec![], "a node other than the proposer admitted a phase-2 vote");
    nodes.stop().await;
}

/// **A relay carries the vote without admitting it.** The line A → B → C of
/// `lib_tests::test_individual_signal_reaches_unpeered_target_via_relay`: A holds one connection, to B, so it has no
/// route to C. A cluster proposal from C commits; A's votes reach C `Individual` through B's relay, which floods them
/// from A (the fallback A counts) and forwards them at B without B admitting one. Seen failing first with the scope
/// choice reverted: C admitted A's votes at `cluster` (and B admitted them too).
#[tokio::test]
async fn a_vote_reaches_an_unpeered_proposer_through_a_relay_that_does_not_admit_it() {
    // Node 0 = A, 1 = B, 2 = C. SWIM off and A capped at one connection, so the line holds (see the sibling).
    let nodes = Nodes::start(3, &[], |i, c, ids| {
        c.swim_failure_detector = false;
        c.reconnect_backoff_secs = 1;
        match i {
            0 => { c.bootstrap_peers = vec![ids[1].clone()]; c.max_active_connections = 1; }
            1 => c.bootstrap_peers = vec![ids[2].clone()],
            _ => {}
        }
    }).await;
    let c_id = nodes.agents[2].node_id().clone();
    let ok = until(Duration::from_secs(20), || nodes.agents.iter().all(|a| !a.peers().is_empty())).await;
    assert!(ok, "the line never formed");
    nodes.markers(&[0, 1, 2], &[0, 1, 2], SignalScope::Cluster).await;
    assert!(!nodes.agents[0].peer_list_tx.borrow().contains(&c_id), "A must have no direct route to C");
    let fallbacks_before = nodes.agents[0].system_stats().individual_flood_fallbacks;
    let slot = "votes2p/relay";
    // B's listener is held until the proposal ends, so the quorum C needs is A's vote: A votes, through the relay,
    // before the commit. Without it A — the slower route — was the member the quorum did not need, and could hear the
    // proposal only after the decision and refuse it (#951), leaving nothing to check here.
    let held = crate::consensus::hold_proposals(nodes.agents[1].node_id(), slot);
    let res = nodes.agents[2].consensus().cluster_propose(slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
    // The hold engaged: B's listener reached the proposal and was kept from answering it.
    let engaged = until(Duration::from_secs(10), || held.reached() >= 1).await;
    drop(held);
    assert!(engaged, "B's listener never reached the held proposal");
    assert!(committed(&res), "{res:?}");
    let voted = nodes.proposer_heard(2, &[0, 1], slot, &res).await;
    assert!(voted.contains(&0), "A's votes decided the ballot: {voted:?}");
    assert!(nodes.tap.seen(2, 0, slot).iter().all(|(_, s)| *s == "individual"), "{:?}", nodes.tap.snapshot());
    assert!(!nodes.agents[0].peer_list_tx.borrow().contains(&c_id), "A gained a route to C during the ballot");
    assert!(nodes.agents[0].system_stats().individual_flood_fallbacks > fallbacks_before, "A has no route to C: its promise and votes flood, counted");
    // A's marker reaches B over the same link A's votes took.
    nodes.markers(&[0], &[1], SignalScope::Cluster).await;
    assert_eq!(nodes.tap.at_others(2), vec![], "the relay admitted a vote it only carried");
    nodes.stop().await;
}

/// **Random partial meshes**, the graphs of `lib_tests::test_individual_consumers_over_random_partial_meshes` (a random
/// spanning tree of 7 nodes plus one edge, SWIM off). A cluster proposal from a node
/// with a non-adjacent peer commits; the proposer admits every other node's vote, `Individual`; no
/// other node admits one. Seen failing first with the scope choice reverted (graph seed 11): the proposer admitted the
/// votes at `cluster`, as did every other node.
#[tokio::test]
async fn ballots_commit_over_random_partial_meshes_with_votes_to_the_proposer() {
    for graph_seed in [11u64, 23, 47] {
        let mut rng = fastrand::Rng::with_seed(graph_seed);
        let n = 7;
        let mut dials: Vec<Vec<usize>> = vec![vec![]; n];
        for (i, d) in dials.iter_mut().enumerate().skip(1) { d.push(rng.usize(0..i)); }
        let (a, b) = (rng.usize(0..n), rng.usize(0..n));
        if a != b && !dials[a].contains(&b) && !dials[b].contains(&a) { dials[a].push(b); }
        let adjacent = |x: usize, y: usize| dials[x].contains(&y) || dials[y].contains(&x);
        let src = (0..n).find(|&x| (0..n).any(|y| x != y && !adjacent(x, y))).expect("a non-adjacent pair");
        let nodes = Nodes::start(n, &[], |i, c, ids| {
            c.bootstrap_peers = dials[i].iter().map(|&j| ids[j].clone()).collect();
            c.reconnect_backoff_secs = 1;
            c.default_ttl = 10;
            c.swim_failure_detector = false;
        }).await;
        let ok = until(Duration::from_secs(20), || nodes.agents.iter().all(|a| !a.peers().is_empty())).await;
        assert!(ok, "graph_seed={graph_seed}: the dial graph never linked up");
        // Every node reaches every other before the ballot, so no vote is lost to a writer still dialling.
        let all: Vec<usize> = (0..n).collect();
        nodes.markers(&all, &all, SignalScope::Cluster).await;
        let slot = format!("votes2p/random/{graph_seed}");
        let res = nodes.agents[src].consensus().cluster_propose(&slot, Bytes::from_static(b"v"), ConsensusConfig::default()).await;
        assert!(committed(&res), "graph_seed={graph_seed}: {res:?}");
        let voters: Vec<usize> = (0..n).filter(|&v| v != src).collect();
        for v in &nodes.proposer_heard(src, &voters, &slot, &res).await {
            assert!(nodes.tap.seen(src, *v, &slot).iter().all(|(_, s)| *s == "individual"), "graph_seed={graph_seed}: {:?}", nodes.tap.snapshot());
        }
        nodes.markers(&voters, &voters, SignalScope::Cluster).await;
        assert_eq!(nodes.tap.at_others(src), vec![], "graph_seed={graph_seed}: a node other than the proposer admitted a vote");
        nodes.stop().await;
    }
}

// ── #874 PR 3a: electorate routes (`docs/design/consensus-votes-individual.md` §8; deprecations §227) ────────────────
//
// The mesh: 14 nodes on defaults (SWIM on, `k` = 8), every node bootstrapped to node 0. Once a node knows more than
// `k + k/3` peers it de-pins node 0 from its forwarding set (`tasks.rs`, the continuous de-pin) unless it is one of
// node 0's three keepers (#917), so node 0 — the proposer here — is a forwarding target of three nodes only: a
// low-in-degree proposer, the case §6.2 measured. Its voters are chosen among the nodes that do not forward to it, so
// without a route their `Individual` votes flood.

const ROUTE_N: usize = 14;
/// Two ordinary slots of [`GROUP`], which is a verified electorate here: every proposal to it warms a route (routes
/// open for verified electorates only, maintainer 2026-12-16).
const WARM: &str = "votes2p/route/warm";
const WARM_B: &str = "votes2p/route/warm-b";

/// `v|slot|origin` for a phase-2 vote frame addressed `Individual`, as a shard hands it to a writer (and, prefixed
/// `frame|` / `done|`, as it enters and leaves a shard: `agent::tasks::send_tally`).
fn route_classify(_me: &NodeId, buf: &[u8]) -> Option<String> {
    let mycelium_core::framing::WireMessage::Signal { sender, scope, kind, payload, .. } = mycelium_core::codec::decode_wire(buf).ok()? else {
        return None;
    };
    if &*kind != consensus_kind::VOTE || !matches!(scope, SignalScope::Individual(_)) { return None; }
    let slot = match decode_consensus_msg(&payload)? {
        ConsensusMsg::VoteForValue { slot, .. } => slot,
        _ => return None,
    };
    Some(format!("v|{slot}|{sender}"))
}

fn no_decode(_me: &NodeId, _sig: &crate::Signal) -> Option<String> { None }

/// The 14-node mesh, settled: every node knows every other and holds `k` forwarding targets, and every node but node
/// 0's keepers has de-pinned it. A tally on every node. Returns the nodes, their tallies, and the voters chosen: the
/// first `voters` nodes that do not forward to node 0, which join [`GROUP`] with node 0.
async fn route_mesh(voters: usize) -> (Nodes, Vec<Arc<crate::agent::tasks::send_tally::Tally>>, Vec<usize>) {
    use crate::agent::tasks::send_tally::{Tally, TALLIES};
    let nodes = Nodes::start(ROUTE_N, &[], |i, c, ids| {
        star(i, c, ids);
        c.reconnect_backoff_secs = 1;
        c.handshake_timeout_ms = 1_000;
    }).await;
    let tallies: Vec<_> = nodes.agents.iter().map(|a| {
        let t = Arc::new(Tally { classify_frame: route_classify, classify_decode: no_decode, counts: papaya::HashMap::new() });
        TALLIES.pin().insert(a.node_id().to_string(), Arc::clone(&t));
        t
    }).collect();
    let k = mycelium_core::config::resolved_fanout(0, 0, ROUTE_N - 1);
    let id0 = nodes.agents[0].node_id().clone();
    let free = |a: &GossipAgent| !a.peer_list_tx.borrow().contains(&id0);
    let ok = until(Duration::from_secs(60), || nodes.agents.iter().all(|a| {
        a.peers().len() == ROUTE_N - 1 && a.peer_list_tx.borrow().len() == k
    }) && nodes.agents[1..].iter().filter(|a| free(a)).count() >= ROUTE_N - 1 - 3).await;
    assert!(ok, "the mesh never settled: peers {:?}, forwarding sets {:?}, forwarding to node 0 {:?}",
        nodes.agents.iter().map(|a| a.peers().len()).collect::<Vec<_>>(),
        nodes.agents.iter().map(|a| a.peer_list_tx.borrow().len()).collect::<Vec<_>>(),
        nodes.agents.iter().map(|a| !free(a)).collect::<Vec<_>>());
    let chosen: Vec<usize> = (1..ROUTE_N).filter(|&i| free(&nodes.agents[i])).take(voters).collect();
    let mut group = vec![0];
    group.extend(&chosen);
    for &m in &group { nodes.agents[m].mesh().join_group(GROUP); }
    let ok = until(Duration::from_secs(20), || group.iter().all(|&m| nodes.agents[m].mesh().group_members(GROUP).len() == group.len())).await;
    assert!(ok, "the group's rosters never settled");
    // A verified electorate (routes open for verified electorates only, 2026-12-16): node 0 declares the roster, and
    // every member adopts it. A genesis needs every member's answer; retried while merely undecided.
    nodes.declare(&group).await;
    (nodes, tallies, chosen)
}

/// Node 0 proposes `slot` to [`GROUP`]; it commits and hears every voter. Returns the voters that voted.
async fn route_ballot(nodes: &Nodes, voters: &[usize], slot: &str, cfg: ConsensusConfig) -> Vec<usize> {
    let res = nodes.agents[0].consensus().group_propose(GROUP, slot, Bytes::from_static(b"v"), cfg).await;
    assert!(committed(&res), "{slot}: {res:?}");
    nodes.proposer_heard(0, voters, slot, &res).await
}

/// Sends of `slot`'s vote frames from `origin`, summed over every node, once every node has finished handling every
/// frame it took (each `frame|` label has its `done|`); and the frames `origin` emitted.
async fn vote_sends(nodes: &Nodes, tallies: &[Arc<crate::agent::tasks::send_tally::Tally>], slot: &str, origin: usize) -> (u64, u64) {
    let label = format!("v|{slot}|{}", nodes.agents[origin].node_id());
    let read = || -> Option<(u64, u64)> {
        let mut sends = 0;
        for t in tallies {
            let snap: std::collections::HashMap<String, u64> = t.snapshot().into_iter().collect();
            let get = |k: &str| snap.get(k).copied().unwrap_or(0);
            if get(&format!("frame|{label}")) != get(&format!("done|{label}")) { return None; }
            sends += get(&label);
        }
        let snap: std::collections::HashMap<String, u64> = tallies[origin].snapshot().into_iter().collect();
        Some((sends, snap.get(&format!("frame|{label}")).copied().unwrap_or(0)))
    };
    let mut got = None;
    until(Duration::from_secs(10), || { got = read(); got.is_some() }).await;
    got.expect("a shard never finished its vote frames")
}

impl Nodes {
    async fn stop_routes(self) {
        for a in &self.agents { crate::agent::tasks::send_tally::TALLIES.pin().remove(&a.node_id().to_string()); }
        self.stop().await;
    }
}

/// `node`'s data writer to `peer`: live, and connected or backing off.
fn writer_state(node: &GossipAgent, peer: &NodeId) -> Option<(bool, bool)> {
    use std::sync::atomic::Ordering;
    node.peer_writers.pin().get(peer).filter(|e| e.is_live())
        .map(|e| (e.connected.load(Ordering::Acquire), e.backing_off.load(Ordering::Acquire)))
}

/// **A vote over an electorate route is one send** (§8.6's first CI test). An electorate of 3 — node 0 and two nodes
/// that do not forward to it — in the 14-node mesh. The first ballot warms each voter's route to node 0
/// (`ElectorateRoutes::warm`, at the admitted `PREPARE`); once each route's writer is connected, on the next three
/// ballots every vote frame a voter emits is handed to exactly one writer in the whole mesh, node 0's — no relay sends
/// a copy. Seen failing first (2026-12-15) with the shard's route arm removed (`let routed = false && …`): node 1's vote frames for the second ballot (two then, a second form beside the bound vote) cost 148 sends.
#[tokio::test]
async fn a_vote_over_an_electorate_route_is_one_send_in_a_partial_mesh() {
    let (nodes, tallies, voters) = route_mesh(2).await;
    let id0 = nodes.agents[0].node_id().clone();
    route_ballot(&nodes, &voters, WARM, ConsensusConfig::default()).await;
    for &v in &voters {
        assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "node {v} holds a route to node 0");
        assert!(!nodes.agents[v].peer_list_tx.borrow().contains(&id0), "node {v} does not forward to node 0");
    }
    // A route is direct only once its writer is connected (#1013's review): the warm's `Ping` dials during the first
    // ballot, whose promise and votes flood.
    let ok = until(Duration::from_secs(10), || voters.iter().all(|&v| writer_state(&nodes.agents[v], &id0).is_some_and(|(c, _)| c))).await;
    assert!(ok, "the voters' route writers never connected");
    for b in 1..4 {
        let slot = format!("votes2p/route/{b}");
        for v in route_ballot(&nodes, &voters, &slot, ConsensusConfig::default()).await {
            let (sends, frames) = vote_sends(&nodes, &tallies, &slot, v).await;
            assert_eq!(frames, 1, "node {v} emitted one vote for {slot}");
            assert_eq!(sends, frames, "{slot}: node {v}'s vote frame is one send");
        }
    }
    for &v in &voters {
        assert_eq!(nodes.agents[v].system_stats().electorate_routes, 1, "node {v}: one route");
    }
    nodes.stop_routes().await;
}

/// Node 0 cannot be dialled until this drops (`TEST_CONNECT_PAUSE_MS`, past every node's 1 s `handshake_timeout_ms`):
/// a writer that dials it fails its connect and backs off. Connections already up are not touched.
struct Undialable(String);

impl Undialable {
    fn new(peer: &NodeId) -> Self {
        mycelium_core::writer::TEST_CONNECT_PAUSE_MS.pin().insert(peer.to_string(), 600_000);
        Self(peer.to_string())
    }
}

impl Drop for Undialable {
    fn drop(&mut self) { mycelium_core::writer::TEST_CONNECT_PAUSE_MS.pin().remove(&self.0); }
}

/// The 14-node mesh with an electorate of node 0 and one voter `v`, its route warmed by a first ballot; then node 0
/// made undialable and `v`'s route writer ended and respawned into a failing dial, until it is **backing off**. The
/// writers already connected to node 0 — its keepers', which the flood reaches it through — are left up. Returns the
/// mesh, its tallies, `v` and the pause.
async fn route_backing_off() -> (Nodes, Vec<Arc<crate::agent::tasks::send_tally::Tally>>, usize, Undialable) {
    let (nodes, tallies, voters) = route_mesh(1).await;
    let v = voters[0];
    let id0 = nodes.agents[0].node_id().clone();
    route_ballot(&nodes, &voters, WARM, ConsensusConfig::default()).await;
    assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "node {v} holds a route to node 0");
    // Every writer to node 0 that the flood would use is connected before node 0 stops answering dials.
    let all: Vec<usize> = (0..ROUTE_N).collect();
    nodes.markers(&all, &all, SignalScope::Cluster).await;
    let keepers: Vec<usize> = (1..ROUTE_N).filter(|&i| nodes.agents[i].peer_list_tx.borrow().contains(&id0)).collect();
    let ok = until(Duration::from_secs(10), || keepers.iter().all(|&i| writer_state(&nodes.agents[i], &id0).is_some_and(|(c, _)| c))).await;
    assert!(ok && !keepers.is_empty(), "node 0's keepers {keepers:?} never connected to it");
    let pause = Undialable::new(&id0);
    let a = &nodes.agents[v];
    mycelium_core::writer::evict_peer_writer(&a.peer_writers, &id0);
    // A new writer to node 0, as the route's next warm spawns it; its dial fails after 1 s.
    let ok = until(Duration::from_secs(15), || {
        if writer_state(a, &id0).is_none() {
            let tx = mycelium_core::writer::get_or_spawn_writer(
                &id0, &a.peer_writers, 16, Duration::from_secs(1),
                &mycelium_core::writer::WriterTiming::from_config(&a.config), &a.shutdown_tx,
                &a.kv_state.dropped_frames, None, a.task_ctx.gossip_txs.unsent(),
            ).expect("a writer");
            let _ = tx.try_send_counted("test/ping", mycelium_core::codec::wire_to_bytes(
                &mycelium_core::framing::WireMessage::Ping { sender: a.node_id().clone(), known_peers: Vec::new() }));
        }
        writer_state(a, &id0).is_some_and(|(_, b)| b)
    }).await;
    assert!(ok, "node {v}'s writer to node 0 never backed off");
    (nodes, tallies, v, pause)
}

/// **A vote floods when its route's writer is backing off** (§8.6's second CI test, planted as §226's backing-off
/// writer: the lead's decision of 2026-12-15). Node 0 and one voter, a quorum of both; the voter's route writer to node
/// 0 is backing off while node 0 cannot be dialled. The next ballot commits: the voter's votes flood through relays (its
/// `electorate_route_floods` rises), its route stays (a backing-off entry is kept, so its redial path stays), and its
/// writer is still backing off. Seen failing first (2026-12-15) with the route arm taking the direct route whatever the
/// writer's state (`routed || direct_route_usable!`): the voter's promise and votes were lost in the writer and the
/// ballot ended `Timeout { ballots_tried: 1, votes_last_ballot: 0, quorum_required: 2 }`.
#[tokio::test]
async fn a_vote_floods_when_its_routes_writer_is_backing_off() {
    let (nodes, _tallies, v, pause) = route_backing_off().await;
    let id0 = nodes.agents[0].node_id().clone();
    let floods = nodes.agents[v].system_stats().electorate_route_floods;
    let mut cfg = ConsensusConfig::default();
    cfg.quorum_size = 2;
    cfg.max_ballots = 1;
    // The warm runs at every proposal: the route entry may have been released while the writer
    // was gone, and this ballot re-opens it around the backing-off writer (no `Ping`).
    route_ballot(&nodes, &[v], WARM_B, cfg).await;
    let a = &nodes.agents[v];
    assert!(a.system_stats().electorate_route_floods >= floods + 2, "the promise and the vote flooded, counted: {} → {}",
        floods, a.system_stats().electorate_route_floods);
    assert!(a.task_ctx.electorate_routes.contains(&id0), "a backing-off route is kept");
    assert!(writer_state(a, &id0).is_some_and(|(_, b)| b), "the writer is still backing off");
    drop(pause);
    nodes.stop_routes().await;
}

/// **A route whose proposer answers again is direct again after one backoff** (the lead's decision of 2026-12-15: a
/// restarted proposer). From [`route_backing_off`], node 0 answers dials again (the pause dropped, as a restarted node
/// does). Ballots run until the voter's route writer is connected: each vote's copy, handed to the backing-off writer
/// beside the flood, makes it redial once its 1 s backoff has passed — nothing else feeds it, since a warm leaves a
/// backing-off route alone. The next ballot's votes are one send each. Seen failing first (2026-12-15) with the copy
/// not handed to a route's writer (`if pinned && !is_target`): the writer never redialled, and was still backing off
/// (`Some((false, true))`) after 20 s of ballots.
#[tokio::test]
async fn a_route_whose_proposer_comes_back_is_direct_again_after_one_backoff() {
    let (nodes, tallies, v, pause) = route_backing_off().await;
    let id0 = nodes.agents[0].node_id().clone();
    // The route exists around the backing-off writer (this ballot's warm), as in the previous test.
    route_ballot(&nodes, &[v], WARM_B, ConsensusConfig::default()).await;
    assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "a backing-off route is held");
    drop(pause);
    // Ballots back to back, until the writer is connected: each one hands the writer its copies. No wait between them:
    // the ballots are the traffic, and the poll is the writer's own state.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut b = 0;
    let mut connected = false;
    while tokio::time::Instant::now() < deadline {
        b += 1;
        route_ballot(&nodes, &[v], &format!("votes2p/route-back/{b}"), ConsensusConfig::default()).await;
        if writer_state(&nodes.agents[v], &id0).is_some_and(|(c, _)| c) { connected = true; break; }
    }
    assert!(connected, "node {v}'s route writer to node 0 never connected again: {:?}", writer_state(&nodes.agents[v], &id0));
    assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "the route stayed through the backoff");
    let slot = "votes2p/route-back/direct";
    for v in route_ballot(&nodes, &[v], slot, ConsensusConfig::default()).await {
        let (sends, frames) = vote_sends(&nodes, &tallies, slot, v).await;
        assert_eq!((sends, frames), (1, 1), "the route is direct again: one send for the vote");
    }
    nodes.stop_routes().await;
}

/// **A first warm to a proposer this voter cannot dial still floods the promise and the vote** (#1013's review, S1).
/// Node 0 is undialable and the voter's writer to it is gone, so the ballot's `PREPARE` warms a route: a writer spawned
/// and pinged, dialling. A frame to a peer that is only routed (neither a forwarding target nor pinned) goes direct only
/// while the route's writer is **connected**; dialling, it floods and the writer is handed its copy. So the promise and
/// the votes reach node 0 through relays and a ballot with a quorum of both commits at its first try. Seen failing first
/// (2026-12-16) on §226's rule for routes (direct while dialling), the reviewer's probe: the promise went into the
/// dialling writer alone and was lost with the dial, `Timeout { ballots_tried: 1, .. }`.
#[tokio::test]
async fn a_first_warm_to_an_undialable_proposer_still_floods_the_promise_and_the_vote() {
    let (nodes, _tallies, voters) = route_mesh(1).await;
    let v = voters[0];
    let id0 = nodes.agents[0].node_id().clone();
    let all: Vec<usize> = (0..ROUTE_N).collect();
    nodes.markers(&all, &all, SignalScope::Cluster).await;
    let keepers: Vec<usize> = (1..ROUTE_N).filter(|&i| nodes.agents[i].peer_list_tx.borrow().contains(&id0)).collect();
    let ok = until(Duration::from_secs(10), || keepers.iter().all(|&i| writer_state(&nodes.agents[i], &id0).is_some_and(|(c, _)| c))).await;
    assert!(ok && !keepers.is_empty(), "node 0's keepers {keepers:?} never connected to it");
    let _pause = Undialable::new(&id0);
    mycelium_core::writer::evict_peer_writer(&nodes.agents[v].peer_writers, &id0);
    assert!(!nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "no route before the first proposal");
    let mut cfg = ConsensusConfig::default();
    cfg.quorum_size = 2;
    cfg.max_ballots = 1;
    let res = nodes.agents[0].consensus().group_propose(GROUP, WARM, Bytes::from_static(b"v"), cfg).await;
    assert!(committed(&res), "the first ballot to an undialable proposer: {res:?}");
    assert!(nodes.agents[v].task_ctx.electorate_routes.contains(&id0), "the PREPARE warmed a route");
    assert!(nodes.agents[v].system_stats().electorate_route_floods >= 2, "the promise and the vote flooded, counted");
    nodes.stop_routes().await;
}
