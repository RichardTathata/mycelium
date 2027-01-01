//! **A consensus message counts in the fleet it was signed for, and in no other**: a node with the same key and the same
//! address in two fleets makes promises and votes in one that the other's proposer and acceptor refuse.
use crate::consensus::{consensus_kind, decode_consensus_msg, encode_consensus_msg, value_digest, ConsensusConfig, ConsensusMsg, ConsensusResult, SignedConsensusMsg};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId, SignalScope};
use bytes::Bytes;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() { return true; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f()
}

fn fleet_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-two-fleets-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    crate::mint_ca(&dir).unwrap();
    dir
}

async fn node(port: u16, dir: &Path, peers: Vec<NodeId>) -> GossipAgent {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = peers;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.to_path_buf();
    cfg.tls = Some(tls);
    let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.start().await.unwrap();
    a
}

/// What `signer` answers, under its own fleet, to a request `asked`: a promise, or a vote for the value proposed.
fn answer(signer: &GossipAgent, asked: &Bytes, asked_by: u64) -> Option<Bytes> {
    let signed: SignedConsensusMsg = mycelium_core::serde_fixint::from_slice(asked).ok()?;
    let voter = signer.node_id().clone();
    let msg = match decode_consensus_msg(&signed.msg_bytes)? {
        ConsensusMsg::PrepareTerm { slot, ballot, .. } => ConsensusMsg::PrepareAckTerm {
            slot, ballot, voter, accepted_ballot: 0, accepted_digest: None, accepted: None, accepted_is_envelope: false,
            committed_digest: None, asked_by, at_ms: mycelium_core::sim_seam::wall_now_ms(),
        },
        ConsensusMsg::ProposeTerm { slot, ballot, envelope, .. } => ConsensusMsg::VoteForValue {
            slot, ballot, voter, value_digest: value_digest(&envelope), locality: None, asked_by,
        },
        _ => return None,
    };
    Some(crate::agent::electorate::engine(&signer.task_ctx).sign_payload(encode_consensus_msg(&msg)))
}

/// **A vote made in fleet A is refused in fleet B, with the same key and the same address.** V runs in A, then in B, from
/// one key file. P, in B, proposes with a quorum of two and hears only answers signed by V: V's as a node of B decide the
/// slot, V's as a node of A do not. The vote and the promise are each tried from A alone, beside the other from B.
///
/// Seen failing first: every case was `Committed`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vote_from_another_fleet_is_refused_whatever_its_key_and_address() {
    let (dir_a, dir_b) = (fleet_dir("a"), fleet_dir("b"));
    let (port_v, port_p) = (alloc_port(), alloc_port());
    let in_a = node(port_v, &dir_a, vec![]).await;
    in_a.shutdown().await;
    let key = std::fs::read_dir(&dir_a).unwrap().map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "key")).expect("V's key file");
    std::fs::copy(&key, dir_b.join(key.file_name().unwrap())).unwrap();

    let p = node(port_p, &dir_b, vec![]).await;
    let in_b = node(port_v, &dir_b, vec![p.node_id().clone()]).await;
    assert_eq!(in_a.identity_public_key(), in_b.identity_public_key(), "one key in both fleets");
    assert_ne!(in_a.fleet_id(), in_b.fleet_id());
    let v = in_b.node_id().clone();
    let held = in_b.identity_public_key().unwrap();
    assert!(until(Duration::from_secs(20), || p.task_ctx.trusted_keys(&v).contains(&held)).await, "P trusts V's key");
    in_b.shutdown().await;

    let run = |slot: &'static str, promises: &'static str, votes: &'static str| {
        let mut asked = p.task_ctx.signal_handlers.register_tap(Arc::from(consensus_kind::PROPOSE), 64);
        let (p, in_a, in_b) = (&p, &in_a, &in_b);
        async move {
            let cfg = ConsensusConfig {
                quorum_size: 2, max_ballots: 2, phase1_timeout: Duration::from_millis(1_500), ..ConsensusConfig::default()
            };
            let consensus = p.consensus();
            let proposing = consensus.cluster_propose(slot, Bytes::from_static(b"v"), cfg);
            tokio::pin!(proposing);
            loop {
                tokio::select! {
                    r = &mut proposing => return r,
                    Some(sig) = asked.recv() => {
                        let signed: SignedConsensusMsg = mycelium_core::serde_fixint::from_slice(&sig.payload).unwrap();
                        let proposal = matches!(decode_consensus_msg(&signed.msg_bytes), Some(ConsensusMsg::ProposeTerm { .. }));
                        let from = if (if proposal { votes } else { promises }) == "a" { in_a } else { in_b };
                        if let Some(payload) = answer(from, &sig.payload, sig.process ^ u64::from(slot == if proposal { "fleets/vote-for-another" } else { "fleets/promise-to-another" })) {
                            mycelium_core::ops::emit_signal(&p.task_ctx, Arc::from(consensus_kind::VOTE),
                                SignalScope::Individual(p.node_id().clone()), payload);
                        }
                    }
                }
            }
        }
    };
    let r = run("fleets/both-b", "b", "b").await;
    assert!(matches!(r, ConsensusResult::Committed { .. }), "the control: V's answers as a node of this fleet decide: {r:?}");
    // V's own promises and votes, for another process of P than the one that asks now: P's last one, or what a relay made of the name, which is in no signature.
    for slot in ["fleets/vote-for-another", "fleets/promise-to-another"] {
        let r = run(slot, "b", "b").await;
        assert!(!matches!(r, ConsensusResult::Committed { .. }), "{slot} was counted: {r:?}");
    }
    let before = p.task_ctx.consensus_refused.unverified.load(std::sync::atomic::Ordering::Relaxed);
    let mut decided = Vec::new();
    for (slot, promises, votes) in [("fleets/vote-a", "b", "a"), ("fleets/promise-a", "a", "b"), ("fleets/both-a", "a", "a")] {
        if let ConsensusResult::Committed { .. } = run(slot, promises, votes).await { decided.push(slot); }
    }
    assert_eq!(decided, Vec::<&str>::new(), "decided on answers another fleet's node signed");
    let refused = p.task_ctx.consensus_refused.unverified.load(std::sync::atomic::Ordering::Relaxed) - before;
    assert!(refused >= 3, "each is counted: {refused}");

    p.shutdown().await;
    for dir in [dir_a, dir_b] { let _ = std::fs::remove_dir_all(dir); }
}

/// **A kept key is only a key that was read, never an answer about whom it speaks for.** One vote, signed once, is judged as
/// its signer's keys change: refused before the key is trusted, taken after, refused once another key replaces it, taken when
/// it is back, and refused for good once revoked. A vote of the new key is judged beside it. The keys
/// `trusted_public_keys` gives are the same answer, for every record that is verified with them.
#[tokio::test]
async fn a_kept_key_follows_what_is_trusted_now() {
    use crate::sig::{self, PublicKey, Suite};
    let dir = fleet_dir("kept");
    let p = node(alloc_port(), &dir, vec![]).await;
    let ctx = &p.task_ctx;
    let engine = crate::agent::electorate::engine(ctx);
    let voter = NodeId::new("127.0.0.1", 1).unwrap();
    let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let raw = |seed: u8| key(seed).verifying_key().to_bytes();
    let vote = |seed: u8| {
        let msg_bytes = encode_consensus_msg(&ConsensusMsg::VoteForValue {
            slot: Arc::from("s"), ballot: 1, voter: voter.clone(), value_digest: [1; 32], locality: None, asked_by: 1,
        });
        let secret = sig::SecretKey::ed25519(&key(seed));
        let signature = sig::sign(&sig::domain::CONSENSUS_MESSAGE, p.fleet_id().unwrap(), &secret, &msg_bytes).unwrap();
        Bytes::from(mycelium_core::serde_fixint::to_vec(&SignedConsensusMsg { msg_bytes, signer: voter.clone(), signature }).unwrap())
    };
    let (first, second) = (vote(1), vote(2));
    /// What changed, the keys with a certificate, the revoked ones, and those that count.
    type Step = (&'static str, &'static [u8], &'static [u8], &'static [u8]);
    let steps: [Step; 7] = [
        ("before trust", &[], &[], &[]),
        ("after trust", &[1], &[], &[1]),
        ("a second key beside it", &[1, 2], &[], &[1, 2]),
        ("replaced", &[2], &[], &[2]),
        ("back", &[1, 2], &[], &[1, 2]),
        ("revoked", &[1, 2], &[1], &[2]),
        ("the last one revoked", &[1, 2], &[1, 2], &[]),
    ];
    for (step, anchored, revoked, counts) in steps {
        let set = |seeds: &[u8]| seeds.iter().map(|s| raw(*s)).collect::<std::collections::HashSet<_>>();
        ctx.key_standing.set(&voter, mycelium_core::removal::NodeStanding {
            anchored: Some(set(anchored)), ended: revoked.iter().map(|s| (raw(*s), mycelium_core::removal::KeyEnd::stolen(1))).collect(),
        });
        for again in 0..2 {
            let taken = [(1, &first), (2, &second)].into_iter().filter(|(_, v)| engine.decode_verify_uncounted(v).is_some());
            assert_eq!(taken.map(|(seed, _)| seed).collect::<Vec<u8>>(), counts, "{step}, read {again}: the votes taken");
            let kept: std::collections::HashSet<PublicKey> = ctx.trusted_public_keys(&voter).into_iter().collect();
            let want = counts.iter().map(|s| PublicKey::from_bytes(Suite::Ed25519, &raw(*s)).unwrap()).collect();
            assert_eq!(kept, want, "{step}, read {again}: the keys");
        }
    }
    assert!(ctx.trusted_public_keys(&NodeId::new("127.0.0.1", 2).unwrap()).is_empty(), "another node's");
    p.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}
