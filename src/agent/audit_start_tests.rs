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

/// A node without `[persistence]` that waits a minute for its log, so that a loaded machine does not run out the ten seconds before the test has done its part.
async fn patient(dir: &std::path::Path, port: u16, peer: u16) -> crate::GossipAgent {
    let mut cfg = config(dir, port, false);
    cfg.bootstrap_peers = vec![NodeId::new("127.0.0.1", peer).unwrap()];
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.task_ctx.audit_history.start_wait_ms.store(60_000, std::sync::atomic::Ordering::SeqCst);
    a.start().await.unwrap();
    a
}

/// **A plain restart without `[persistence]`** goes on with the log its peers hold: what it is asked to record at once waits for that, and is sealed in its
/// order behind it. The peer that remembers the log reads one history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_with_no_memory_goes_on_with_its_log() {
    let (dir, port) = fresh("no-memory");
    let peer_port = crate::test_util::alloc_port();
    let peer = joined(&dir, peer_port, true, port).await;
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
    let a = patient(&dir, port, peer_port).await;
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
    // At a node's first start a peer that has none of its log does not end the wait: only the time does, and then it goes on from what it has.
    let (dir5, port5) = fresh("bound-empty");
    let empty = started(&dir5, port5, false).await;
    let (dir2, port2) = fresh("bound-time");
    let b = joined(&dir2, port2, false, port5).await;
    let from = std::time::Instant::now();
    seal(&b, "waits");
    until("it stops waiting", || waiting(&b).0.is_none()).await;
    let (took, sealed, without) = (from.elapsed(), b.audit_stream(b.node_id()).len(), b.task_ctx.audit_chain.lock().unwrap().began_without_log);
    b.shutdown().await;
    empty.shutdown().await;
    let (dir3, port3) = fresh("bound-alone");
    let alone = started(&dir3, port3, false).await;
    let at_once = alone.audit(AuditAction::Write, "p", "x", AuditOutcome::Success, None).unwrap();
    alone.shutdown().await;
    let (dir4, port4) = fresh("bound-kept");
    let kept = joined(&dir4, port4, true, nobody).await;
    let kept_at_once = kept.audit(AuditAction::Write, "p", "x", AuditOutcome::Success, None).unwrap();
    kept.shutdown().await;
    for d in [dir, dir2, dir3, dir4, dir5] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(one_more.is_err_and(|e| e.to_string().contains("as many records as may wait")));
    assert_eq!((before, after), ((Some(MAX_WAITING), 1), (None, 1 + MAX_WAITING as u64)));
    assert!(took >= Duration::from_millis(WAIT_MS - 1_000), "{took:?}");
    assert_eq!((sealed, without), (1, true));
    assert!(at_once.content_hash().is_some() && kept_at_once.content_hash().is_some());
}

/// **A peer that has none of the log does not end the asking.** The node dials one that has just started and is empty; the one that has its log comes up only once the empty
/// one has answered. The node goes on with its log, and nobody reads a break. What a member planted far above is not taken for a record, and a peer that is fetching its own log says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_empty_peer_does_not_end_the_asking() {
    let (dir, port) = fresh("empty-first");
    let (pp, (dir2, qp)) = (crate::test_util::alloc_port(), fresh("empty-peer"));
    let peer = joined(&dir, pp, true, port).await;
    let a = joined(&dir, port, false, pp).await;
    let id = a.node_id().clone();
    until("its first start is over", || waiting(&a).0.is_none()).await;
    for i in 0..4 {
        seal(&a, &format!("t/{i}"));
    }
    until("the peer has the log", || peer.audit_stream(&id).len() == 4).await;
    a.shutdown().await;
    drop(a);
    assert!(peer.kv().set(crate::audit_key(&id, 4_000_000_000), b"planted".to_vec()));
    peer.shutdown().await;
    drop(peer);
    let mut cfg = config(&dir2, qp, false);
    cfg.tls.as_mut().unwrap().auto_cert_dir = dir.join("certs");
    let empty = crate::GossipAgent::new(NodeId::new("127.0.0.1", qp).unwrap(), cfg);
    empty.start().await.unwrap();
    let a = patient(&dir, port, qp).await;
    until("it is connected to the empty one", || a.task_ctx.peers.pin().get(empty.node_id()).is_some()).await;
    let ask = async |of: &crate::GossipAgent| crate::agent::rpc::rpc_call_ctx(&a.task_ctx, of.node_id().clone(), RPC_KIND.into(), bytes::Bytes::from_static(b"?"), Duration::from_secs(5)).await.unwrap();
    let none = ask(&empty).await;
    seal(&a, "after");
    let still = waiting(&a).0;
    let peer = joined(&dir, pp, true, port).await;
    until("nothing waits", || waiting(&a).0.is_none()).await;
    until("the peer has the newest", || read_as(&peer, &id).iter().any(|(t, _)| t == "after")).await;
    let number = ask(&peer).await;
    peer.task_ctx.audit_chain.lock().unwrap().waiting = Some(Vec::new());
    let later = ask(&peer).await;
    peer.task_ctx.audit_chain.lock().unwrap().waiting = None;
    let (read, without) = (read_as(&peer, &id), a.task_ctx.audit_chain.lock().unwrap().began_without_log);
    for n in [&a, &peer, &empty] {
        n.shutdown().await;
    }
    for d in [dir, dir2] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert_eq!((&none[..], still), (&b"none"[..], Some(1)), "the empty one has answered, and the record waits all the same");
    assert_eq!(read.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["t/0", "t/1", "t/2", "t/3", "after"]);
    assert!(!without && read.iter().all(|(_, b)| *b == "current_key"), "{read:?}");
    assert_eq!((&number[..], &later[..]), (&4u64.to_le_bytes()[..], LATER), "the highest record it signed, and not what was planted");
}

/// **Its own earlier records, come late, are not written over, and are no thief's.** A node that began without its log finds them above its head. Where it began with its
/// log they are somebody else's work with its key, and it says so.
#[tokio::test]
async fn earlier_records_that_come_late_are_kept_and_called_no_theft() {
    for (without, says, not) in [(true, "earlier records of this node have come", "somebody"), (false, "somebody", "earlier records of this node have come")] {
        let (dir, port) = fresh("late");
        let a = started(&dir, port, false).await;
        let id = a.node_id().clone();
        let began = std::mem::replace(&mut a.task_ctx.audit_chain.lock().unwrap().began_without_log, without);
        let (k, fleet) = (a.task_ctx.tls.get().unwrap().signing_key(), a.fleet_id().unwrap());
        let mut prev = [0; 32];
        for seq in 0..3 {
            let r = AuditRecord { node_id: id.clone(), seq, hlc: at(T + seq), principal: "p".into(), action: AuditAction::Write, target: format!("early/{seq}"), outcome: AuditOutcome::Success, detail: None, prev_hash: prev };
            prev = r.content_hash();
            assert!(a.kv().set(crate::audit_key(&id, seq), SignedAuditRecord::sign(r, fleet, &k).unwrap().encode()));
        }
        let log = crate::test_util::Warnings::capture();
        crate::agent::audit_history::look(&a.task_ctx);
        let said = log.take().join("\n");
        drop(log);
        seal(&a, "new");
        let targets: Vec<String> = a.audit_stream(&id).into_iter().map(|r| r.record.target).collect();
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(began, "a node with neither [persistence] nor a peer begins without its log");
        assert!(said.contains(says) && !said.contains(not), "began without its log: {without}; it says: {said}");
        assert_eq!(targets, ["early/0", "early/1", "early/2", "new"]);
    }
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
