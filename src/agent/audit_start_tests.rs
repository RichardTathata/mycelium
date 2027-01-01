//! What a node with no memory does before it seals, and how a node explains a second history.

use super::*;
use crate::agent::audit::SignedAuditRecord;
use crate::agent::audit_history::tests::{at, chain, config, end, fleet, fresh, joined, key, look_with, names, node, read_as, seal, signers, started, until, Key, T};
use crate::agent::audit_history::{look, AuditHistory, AuditKeyState};
use mycelium_core::removal::KeyEnd;
use std::time::Duration;

const MINUTE: u64 = 60_000;

fn waiting(a: &crate::GossipAgent) -> (Option<usize>, u64) {
    let chain = a.task_ctx.audit_chain.lock().unwrap();
    (chain.waiting.as_ref().map(Vec::len), chain.waiting_dropped)
}

/// **A plain restart without `[persistence]`** goes on with the log its peers hold: what it is asked to record at once waits for that, and is sealed in its
/// order behind it. The peer that remembers the log reads one history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_with_no_memory_goes_on_with_its_log() {
    let (dir, port) = fresh("no-memory");
    let peer_port = crate::test_util::alloc_port();
    let peer = joined(&dir, peer_port, false, port).await;
    let a = joined(&dir, port, false, peer_port).await;
    let id = a.node_id().clone();
    for i in 0..4 {
        seal(&a, &format!("t/{i}"));
    }
    until("the peer has the log", || peer.audit_stream(&id).len() == 4).await;
    let said = crate::agent::rpc::rpc_call_ctx(&a.task_ctx, peer.node_id().clone(), RPC_KIND.into(), bytes::Bytes::from_static(b"?"), Duration::from_secs(5)).await.unwrap();
    assert_eq!(&said[..], 3u64.to_le_bytes(), "how far it goes there");
    look(&peer.task_ctx);
    a.shutdown().await;
    drop(a);
    let a = joined(&dir, port, false, peer_port).await;
    let first = a.audit(AuditAction::Write, "p", "after/0", AuditOutcome::Success, None).unwrap();
    seal(&a, "after/1");
    until("nothing waits", || waiting(&a).0.is_none()).await;
    let then = a.audit(AuditAction::Write, "p", "after/2", AuditOutcome::Success, None).unwrap();
    until("the peer has them", || peer.audit_stream(&id).len() == 7).await;
    look(&peer.task_ctx);
    let (read, verified, troubles) = (read_as(&peer, &id), peer.audit_verify(&id), peer.task_ctx.audit_history.troubles());
    let dropped = waiting(&a).1;
    a.shutdown().await;
    peer.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((first, first.content_hash()), (AuditSealed::Waiting, None));
    assert!(then.content_hash().is_some());
    let targets: Vec<&str> = read.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(targets, ["t/0", "t/1", "t/2", "t/3", "after/0", "after/1", "after/2"]);
    assert!(read.iter().all(|(_, b)| *b == "current_key"), "{read:?}");
    assert_eq!((verified.map(|t| t.current_key), troubles, dropped), (Ok(7), (0, 0), 0));
}

/// The wait has a bound in number and in time, and what the bound or a stop costs is counted. A node with no peer to ask, or with `[persistence]`, does not
/// wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wait_is_bounded_and_loses_nothing_uncounted() {
    let nobody = crate::test_util::alloc_port();
    let (dir, port) = fresh("bound");
    let a = joined(&dir, port, false, nobody).await;
    for i in 0..MAX_WAITING {
        assert_eq!(a.audit(AuditAction::Write, "p", format!("w/{i}"), AuditOutcome::Success, None).unwrap(), AuditSealed::Waiting);
    }
    let one_more = a.audit(AuditAction::Write, "p", "one more", AuditOutcome::Success, None);
    let before = waiting(&a);
    a.shutdown().await;
    let after = waiting(&a);
    // The time passes with nobody there: it goes on from what it has.
    let (dir2, port2) = fresh("bound-time");
    let b = joined(&dir2, port2, false, nobody).await;
    let from = std::time::Instant::now();
    seal(&b, "waits");
    until("it stops waiting", || waiting(&b).0.is_none()).await;
    let (took, sealed) = (from.elapsed(), b.audit_stream(b.node_id()).len());
    b.shutdown().await;
    let (dir3, port3) = fresh("bound-alone");
    let alone = started(&dir3, port3, false).await;
    let at_once = alone.audit(AuditAction::Write, "p", "x", AuditOutcome::Success, None).unwrap();
    alone.shutdown().await;
    let (dir4, port4) = fresh("bound-kept");
    let kept = joined(&dir4, port4, true, nobody).await;
    let kept_at_once = kept.audit(AuditAction::Write, "p", "x", AuditOutcome::Success, None).unwrap();
    kept.shutdown().await;
    for d in [dir, dir2, dir3, dir4] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(one_more.is_err_and(|e| e.to_string().contains("as many records as may wait")));
    assert_eq!((before, after), ((Some(MAX_WAITING), 1), (None, 1 + MAX_WAITING as u64)));
    assert!(took >= Duration::from_millis(WAIT_MS - 1_000), "{took:?}");
    assert_eq!(sealed, 1);
    assert!(at_once.content_hash().is_some() && kept_at_once.content_hash().is_some());
}

/// A record that explains the points `of`, on top of `r`.
fn explains(r: &[SignedAuditRecord], k: &Key, ms: u64, of: &[&SignedAuditRecord]) -> SignedAuditRecord {
    let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let branches: Vec<_> = of.iter().map(|p| Named { seq: p.record.seq, content_hash: hex(p.record.content_hash()) }).collect();
    let (seq, prev) = end(r).unwrap();
    let detail = serde_json::to_string(&Branch { branches, reason: "a restart without [persistence]".into() }).unwrap();
    let record = AuditRecord { node_id: node(), seq: seq + 1, hlc: at(ms), principal: "token:fleet/ops".into(), action: AuditAction::Admin, target: BRANCH_TARGET.into(), outcome: AuditOutcome::Success, detail: Some(detail), prev_hash: prev };
    SignedAuditRecord::sign(record, fleet(), &k.0).unwrap()
}

/// **One record ends the conflict at readers that remember different points of the other history**: the point it names, and what that one links down to where the
/// reader saw it. A reader whose only point is another one needs that one named too. A second history nobody explained is a conflict again.
#[test]
fn an_explained_branch_ends_the_conflict_at_every_point_below_it() {
    let k = key(1);
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let old = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2), (&k, T + 3), (&k, T + 4)]);
    let new = chain(None, &[(&k, T + MINUTE), (&k, T + MINUTE + 1), (&k, T + MINUTE + 2), (&k, T + MINUTE + 3), (&k, T + MINUTE + 4)]);
    // One saw the old log grow to 2 and then to 4, one stopped looking at 2.
    let readers = || {
        let (far, near) = (AuditHistory::default(), AuditHistory::default());
        look_with(&far, &old[..3], &keys(), T + 10);
        look_with(&far, &old, &keys(), T + 20);
        look_with(&near, &old[..3], &keys(), T + 10);
        for h in [&far, &near] {
            let j = look_with(h, &new, &keys(), T + 2 * MINUTE);
            assert_eq!((j.conflict, j.unexplained.first().map(|p| p.seq)), (Some(2), Some(2)));
        }
        (far, near)
    };
    let with = |on: &[SignedAuditRecord], of: &[&SignedAuditRecord]| [new.clone(), vec![explains(on, &k, T + 3 * MINUTE, of)]].concat();
    let unexplained = |h: &AuditHistory, r: &[SignedAuditRecord]| look_with(h, r, &keys(), T + 3 * MINUTE).unexplained.iter().map(|p| p.seq).collect::<Vec<_>>();
    let (far, near) = readers();
    let said = with(&new, &[&old[4]]);
    assert_eq!((unexplained(&far, &said), unexplained(&near, &said)), (vec![], vec![2]), "the near one never saw that 4 links to its 2");
    let j = look_with(&far, &said, &keys(), T + 4 * MINUTE);
    assert!(j.conflict.is_none() && j.records.iter().all(|r| r.standing.is_attested()));
    assert_eq!(j.explained.iter().map(|b| (b.seq, b.asked_by.as_str(), b.said_at_seq)).collect::<Vec<_>>(), [(4, "token:fleet/ops", 5)]);
    // Both points in one record.
    let (far, near) = readers();
    let both = with(&new, &[&old[4], &old[2]]);
    assert_eq!((unexplained(&far, &both), unexplained(&near, &both)), (vec![], vec![]));
    // The word has to stand on top of the history it speaks for.
    let loose = with(&chain(Some((90, [7; 32])), &[(&k, T + 2 * MINUTE)]), &[&old[4], &old[2]]);
    assert_eq!(unexplained(&readers().1, &loose), [2]);
    // Naming the lower point says nothing of what came after it.
    assert_eq!(unexplained(&readers().0, &with(&new, &[&old[2]])), [4]);
    // A third history from the middle of this one.
    let third = [new[..2].to_vec(), chain(end(&new[..2]), &[(&k, T + 6 * MINUTE), (&k, T + 6 * MINUTE + 1), (&k, T + 6 * MINUTE + 2), (&k, T + 6 * MINUTE + 3)])].concat();
    assert!(look_with(&far, &third, &keys(), T + 7 * MINUTE).conflict.is_some(), "a second branch is a conflict again");
}

/// **A thief who explains.** With the node's key it can say that its own branch is the node's, and has to name it, for everybody to see. When the key is called stolen
/// from before that, the record counts for nothing and the conflict is back. With another key it cannot say it at all.
#[test]
fn a_thief_who_explains_a_branch_names_it_and_loses_it_with_the_key() {
    let (k, new, stranger) = (key(1), key(2), key(3));
    let good = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let honest = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let h = AuditHistory::default();
    look_with(&h, &honest, &good(), T + 10);
    // Hours later the thief's own history is in its place.
    const THEFT: u64 = T + 600 * MINUTE;
    let forged = chain(None, &[(&k, THEFT + 1), (&k, THEFT + 2), (&k, THEFT + 3)]);
    assert_eq!(look_with(&h, &forged, &good(), THEFT + 10).conflict, Some(2));
    let by_a_stranger = [forged.clone(), vec![explains(&forged, &stranger, THEFT + 20, &[&honest[2]])]].concat();
    let j = look_with(&h, &by_a_stranger, &good(), THEFT + 20);
    assert_eq!((j.conflict, j.explained.len()), (Some(2), 0));
    let told = [forged.clone(), vec![explains(&forged, &k, THEFT + 20, &[&honest[2]])]].concat();
    let j = look_with(&h, &told, &good(), THEFT + 30);
    assert_eq!((j.conflict, j.explained.first().map(|b| (b.seq, b.content_hash))), (None, Some((2, honest[2].record.content_hash()))), "ended, and named");
    // The node finds out, takes a new key and says since when the old one was stolen.
    let mut after = told;
    let link = chain(end(&after), &[(&new, THEFT + 100 * MINUTE)]);
    after.extend(link);
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), k.signer(1, AuditKeyState::Stolen, Some(KeyEnd::stolen(at(THEFT))))]);
    let j = look_with(&h, &after, &keys, THEFT + 101 * MINUTE);
    assert_eq!((j.explained.len(), names(&j)[3]), (0, "after_key_ended"));
    assert!(!j.unexplained.is_empty() || j.conflict.is_none() && names(&j)[..3].iter().all(|b| *b == "after_key_ended"), "nothing of the thief's stands: {:?}", names(&j));
}

/// Over the API: what may be named and why, who asked is on the record, and `audit_verify` never says a plain yes over it.
#[tokio::test]
async fn an_explanation_is_a_record_with_a_reason_and_a_name() {
    let (dir, port) = fresh("explain");
    let a = started(&dir, port, false).await;
    let id = a.node_id().clone();
    seal(&a, "one");
    let plain = a.audit_verify(&id).unwrap().explained_branch;
    for (points, reason) in [(vec![], "why"), (vec![(1, [1; 32]); MAX_BRANCHES + 1], "why"), (vec![(1, [1; 32])], " "), (vec![(1, [1; 32])], &*"x".repeat(MAX_REASON + 1))] {
        assert!(a.explain_audit_branch(&points, reason, "ops").is_err(), "{} points, {reason:?}", points.len());
    }
    let _ = a.explain_audit_branch(&[(7, [7; 32]), (3, [3; 32])], "two processes ran under this name", "token:fleet/ops").unwrap();
    let (said, tally, record) = (a.explained_audit_branches(&id), a.audit_verify(&id).unwrap(), a.audit_stream(&id).pop().unwrap().record);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((plain, tally.explained_branch, tally.current_key), (None, Some(3), 2));
    assert_eq!((record.target.as_str(), record.principal.as_str()), (BRANCH_TARGET, "token:fleet/ops"));
    assert_eq!(said.iter().map(|b| (b.seq, b.content_hash, b.reason.as_str())).collect::<Vec<_>>(), [(7, [7; 32], "two processes ran under this name"), (3, [3; 32], "two processes ran under this name")]);
}

/// A node that keeps an audit log and could not find it again says so before it runs, and one that can does not.
#[test]
fn a_node_that_could_not_find_its_log_again_is_told_so() {
    let me = NodeId::new("127.0.0.1", 7_000).unwrap();
    let dir = std::path::Path::new("/nowhere");
    let mut cfg = config(dir, 7_000, false);
    let mut said = vec![no_memory(&cfg, &me).is_some()];
    cfg.bootstrap_peers = vec![me.clone()];
    said.push(no_memory(&cfg, &me).is_some());
    cfg.bootstrap_peers.push(NodeId::new("127.0.0.1", 7_001).unwrap());
    said.push(no_memory(&cfg, &me).is_some());
    said.push(no_memory(&config(dir, 7_000, true), &me).is_some());
    said.push(no_memory(&crate::GossipConfig::default(), &me).is_some());
    assert_eq!(said, [true, true, false, false, false]);
}
