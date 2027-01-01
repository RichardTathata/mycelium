//! Notes on other nodes' audit streams: what they are worth to a reader, who writes them, and when.

use super::*;
use crate::agent::audit::SignedAuditRecord;
use crate::agent::audit_history::tests::{at, saw_another, chain, end, fresh, key, names, node, seal, signers, started, T};
use crate::agent::audit_history::{judge_with, look, AuditBasis, AuditKeyState, AuditStanding, THEFT_MARGIN_MS};
use crate::GossipAgent;
use mycelium_core::removal::KeyEnd;

fn who(n: u16) -> NodeId {
    NodeId::new("10.0.0.1", n).unwrap()
}

fn port_of(n: &NodeId) -> u16 {
    n.to_socket_addr().port()
}

fn says(witness: u16, r: &SignedAuditRecord, at_ms: u64) -> WitnessNote {
    WitnessNote { witness: who(witness), seq: r.record.seq, content_hash: r.record.content_hash(), at_ms, note_seq: 0, key: [0; 32] }
}

/// The word of others is worth more than the node's own after a theft, and only for what they saw five minutes before it. How many, and
/// the first of them when, is said.
#[test]
fn a_stolen_keys_record_stands_on_what_others_saw_before_the_theft() {
    let (k, new) = (key(1), key(2));
    let mut r = chain(None, &[(&k, T - 9_000_000), (&k, T - 8_000_000), (&k, T - 7_000_000)]);
    r.extend(chain(end(&r), &[(&new, T + 5)]));
    let keys = || signers(vec![new.signer(2, AuditKeyState::Current, None), k.signer(1, AuditKeyState::Stolen, Some(KeyEnd::stolen(at(T))))]);
    let judged = |notes: &[WitnessNote]| judge_with(&node(), r.clone(), &[], &keys(), &[], notes);
    assert_eq!(names(&judged(&[])), ["own_word", "own_word", "own_word", "current_key"]);
    let early = [says(1, &r[1], T - 2_000_000), says(2, &r[0], T - 3_000_000), says(2, &r[1], T - 1_000_000)];
    let j = judged(&early);
    assert_eq!(names(&j), ["witnessed", "witnessed", "own_word", "current_key"], "down through the links, never up");
    assert_eq!(j.records[0].standing, AuditStanding::Attested { basis: AuditBasis::Witnessed { witnesses: 2, at_ms: T - 3_000_000 }, key: AuditKeyState::Stolen });
    assert_eq!(j.records[1].standing, AuditStanding::Attested { basis: AuditBasis::Witnessed { witnesses: 2, at_ms: T - 2_000_000 }, key: AuditKeyState::Stolen });
    // The edge, and a note on the new key's record that links them.
    for (ms, basis) in [(T - THEFT_MARGIN_MS, "witnessed"), (T - THEFT_MARGIN_MS + 1, "own_word"), (T, "own_word"), (T + 9, "own_word")] {
        assert_eq!(names(&judged(&[says(1, &r[2], ms)]))[2], basis, "{} ms from the theft", ms as i64 - T as i64);
        // On the record that links it, written after the theft: nobody saw that one before, whatever a note says.
        assert_eq!(names(&judged(&[says(1, &r[3], ms)]))[2], "own_word");
    }
}

/// The history of a node that is gone, and has no current key, stands on what others saw of it. A node is no witness of itself.
#[test]
fn a_departed_nodes_records_stand_on_the_word_of_others() {
    let k = key(1);
    let r = chain(None, &[(&k, T), (&k, T + 1)]);
    let keys = || signers(vec![k.signer(1, AuditKeyState::Past, None)]);
    let of = |notes: &[WitnessNote]| names(&judge_with(&node(), r.clone(), &[], &keys(), &[], notes));
    assert_eq!(of(&[says(1, &r[1], T + 5)]), ["witnessed"; 2]);
    assert_eq!(of(&[WitnessNote { witness: node(), ..says(1, &r[1], T + 5) }]), ["not_linked"; 2], "its own word is no witness");
}

/// What a witness saw reaches down through the links and stops where one is broken.
#[test]
fn a_note_reaches_no_record_across_a_broken_link() {
    let k = key(1);
    let mut r = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    r[1] = chain(end(&r[..1]), &[(&k, T + 7)]).remove(0);
    let keys = signers(vec![k.signer(1, AuditKeyState::Past, None)]);
    let j = judge_with(&node(), r.clone(), &[], &keys, &[], &[says(1, &r[2], T + 9)]);
    assert_eq!(names(&j), ["not_linked", "not_linked", "witnessed"]);
}

/// A stream is owed a note until this node has noted it, or three others have; and only for records that are not notes. A note on another history does
/// not count.
#[tokio::test]
async fn a_stream_three_have_noted_is_owed_no_more() {
    let (dir, port) = fresh("owed");
    let a = started(&dir, port, false).await;
    let (k, me) = (key(1), a.node_id().clone());
    let now = T + 10_000;
    let r = chain(None, &[(&k, T), (&k, T + 1_000)]);
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let of = |r: &[SignedAuditRecord], notes: &[WitnessNote]| unnoted(&a.task_ctx, &node(), &judge_with(&node(), r.to_vec(), &[], &keys(), &[], &[]), notes).and_then(|u| owed(&a.task_ctx, &node(), u, now)).map(|o| (o.tip.0, o.age_ms));
    let by = |n: u16, i: usize| says(n, &r[i], T);
    let none = of(&r, &[]);
    let two_and_a_half = of(&r, &[by(1, 1), by(2, 1), by(3, 0)]);
    let three = of(&r, &[by(1, 1), by(2, 1), by(3, 1)]);
    let one_of_another = of(&r, &[by(1, 1), by(2, 1), WitnessNote { content_hash: [9; 32], ..by(3, 1) }]);
    let mine = of(&r, &[WitnessNote { witness: me, ..by(1, 1) }]);
    // A note on top is no news.
    let mut noted = r.clone();
    let (seq, prev) = end(&r).unwrap();
    let mut n = note(WITNESS_TARGET, "mycelium", AuditAction::Admin, "10.0.0.1:2", T);
    (n.node_id, n.seq, n.prev_hash) = (node(), seq + 1, prev);
    noted.push(SignedAuditRecord::sign(n, crate::agent::audit_history::tests::fleet(), &k.0).unwrap());
    let only_a_note = of(&noted, &[by(1, 1), by(2, 1), by(3, 1)]);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((none, two_and_a_half, three), (Some((1, 10_000)), Some((1, 9_000)), None));
    assert_eq!((one_of_another, mine, only_a_note), (Some((1, 10_000)), None, None));
}

/// **Three witnesses of one hand.** Without the node's key they make nothing stand: not a record nobody signed, not one signed with another key, and
/// not the end of the log going another way. They can only say nothing, or that they saw something else. **With a stolen key one of them is enough**: a forged record it says
/// it saw before the theft reads `witnessed`. The number and the names are all a reader has against that, and the honest witnesses' word beside it.
#[test]
fn what_lying_witnesses_can_and_cannot_do() {
    let (k, new, stranger) = (key(1), key(2), key(3));
    let honest = chain(None, &[(&k, T - 9_000_000), (&k, T - 8_000_000)]);
    let all_three = |r: &SignedAuditRecord| [says(1, r, T - 7_000_000), says(2, r, T - 7_000_000), says(3, r, T - 7_000_000)];
    // The key is not stolen, and they have none.
    let good = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let mut planted = honest.clone();
    planted.extend(chain(end(&honest), &[(&stranger, T - 7_500_000)]));
    let j = judge_with(&node(), planted.clone(), &[], &good(), &[], &all_three(&planted[2]));
    assert_eq!(names(&j), ["current_key", "current_key", "not_signed"], "a record the node did not sign stands on nobody's word");
    let j = judge_with(&node(), honest.clone(), &[], &good(), &[], &all_three(&planted[2]));
    assert_eq!((names(&j), j.conflict), (vec!["current_key"; 2], None));
    // The key is stolen, and the thief has it: what it wrote on top, dated back.
    let stolen = || signers(vec![new.signer(2, AuditKeyState::Current, None), k.signer(1, AuditKeyState::Stolen, Some(KeyEnd::stolen(at(T))))]);
    let mut forged = honest.clone();
    forged.extend(chain(end(&honest), &[(&k, T - 7_500_000)]));
    let truth = says(4, &honest[1], T - 1_000_000);
    assert_eq!(names(&judge_with(&node(), forged.clone(), &[], &stolen(), &[], std::slice::from_ref(&truth))), ["witnessed", "witnessed", "key_stolen"]);
    let j = judge_with(&node(), forged.clone(), &[], &stolen(), &[], &[truth, says(1, &forged[2], T - 7_000_000)]);
    assert_eq!(names(&j), ["witnessed"; 3], "one lying witness and the key are enough: the page says so");
    assert_eq!(j.records[2].standing, AuditStanding::Attested { basis: AuditBasis::Witnessed { witnesses: 1, at_ms: T - 7_000_000 }, key: AuditKeyState::Stolen }, "and the answer says that it was one");
}

/// A witness's clock. Ahead, its note is later than it should be and shows less. A note from before the record's own date shows nothing.
#[test]
fn a_witness_with_a_wrong_clock_shows_less_and_not_more() {
    let (k, new) = (key(1), key(2));
    let mut r = chain(None, &[(&k, T - 9_000_000)]);
    r.extend(chain(end(&r), &[(&new, T + 5)]));
    let keys = || signers(vec![new.signer(2, AuditKeyState::Current, None), k.signer(1, AuditKeyState::Stolen, Some(KeyEnd::stolen(at(T))))]);
    let of = |ms| names(&judge_with(&node(), r.clone(), &[], &keys(), &[], &[says(1, &r[0], ms)]))[0];
    assert_eq!(of(T - 8_000_000), "witnessed");
    assert_eq!(of(T + 86_400_000), "own_word", "a day ahead");
    assert_eq!(of(T - 9_000_000 - THEFT_MARGIN_MS), "witnessed");
    assert_eq!(of(T - 9_000_000 - THEFT_MARGIN_MS - 1), "own_word", "before the record was written");
}

/// What the notes cost, from the encoding: one record for all the streams a witness notes at a time.
#[test]
fn a_note_of_three_streams_is_small() {
    let saw: Vec<Saw> = (0..3).map(|i| Saw { node: format!("10.0.0.10{i}:8080"), seq: 1_421, content_hash: "ab".repeat(32), at_ms: T }).collect();
    let r = AuditRecord { node_id: who(1), seq: 1_421, hlc: at(T), principal: "mycelium".into(), action: AuditAction::Admin, target: WITNESS_TARGET.into(), outcome: AuditOutcome::Success, detail: Some(serde_json::to_string(&Note { saw }).unwrap()), prev_hash: [1; 32] };
    let bytes = SignedAuditRecord::sign(r, crate::agent::audit_history::tests::fleet(), &key(1).0).unwrap().encode().len() + crate::audit_key(&who(1), 1_421).len();
    assert!((600..800).contains(&bytes), "{bytes} bytes a note, which the page multiplies out");
}

/// One member that says it saw another record makes no conflict, or any member could make every stream one. It is shown.
#[test]
fn a_witness_that_disagrees_is_shown_and_decides_nothing() {
    let k = key(1);
    let r = chain(None, &[(&k, T), (&k, T + 1)]);
    let lie = WitnessNote { content_hash: [9; 32], ..says(1, &r[1], T + 5) };
    let j = judge_with(&node(), r, &[], &signers(vec![k.signer(1, AuditKeyState::Current, None)]), &[], std::slice::from_ref(&lie));
    assert_eq!((names(&j), j.conflict), (vec!["current_key"; 2], None));
    assert_eq!(j.disagreeing, [lie]);
}

fn note(target: &str, principal: &str, action: AuditAction, saw: &str, at_ms: u64) -> AuditRecord {
    let detail = format!("{{\"saw\":[{{\"node\":\"{saw}\",\"seq\":4,\"content_hash\":\"{}\",\"at_ms\":{at_ms}}}]}}", "ab".repeat(32));
    AuditRecord { node_id: who(1), seq: 7, hlc: at(T), principal: principal.into(), action, target: target.into(), outcome: AuditOutcome::Success, detail: Some(detail), prev_hash: [0; 32] }
}

/// A note is the substrate's own record. It speaks of others only, and of nothing later than itself.
#[test]
fn a_note_is_read_only_as_what_a_witness_can_say() {
    let of = |r: AuditRecord| read(&r, [3; 32]).into_iter().map(|(n, w)| (n, w.seq, w.at_ms, w.note_seq, w.key)).collect::<Vec<_>>();
    let other = "10.0.0.1:2";
    assert_eq!(of(note(WITNESS_TARGET, "mycelium", AuditAction::Admin, other, T)), [(who(2), 4, T, 7, [3; 32])]);
    for (what, r) in [
        ("a client's record", note(WITNESS_TARGET, "token:fleet/a", AuditAction::Admin, other, T)),
        ("a skill of that name", note(WITNESS_TARGET, "mycelium", AuditAction::Invoke, other, T)),
        ("another target", note("audit/key", "mycelium", AuditAction::Admin, other, T)),
        ("of its own stream", note(WITNESS_TARGET, "mycelium", AuditAction::Admin, "10.0.0.1:1", T)),
        ("dated after itself", note(WITNESS_TARGET, "mycelium", AuditAction::Admin, other, T + THEFT_MARGIN_MS + 1)),
        ("of no node", note(WITNESS_TARGET, "mycelium", AuditAction::Admin, "nobody", T)),
    ] {
        assert!(of(r).is_empty(), "{what}");
    }
}

/// The first three note at the interval, the next three a quarter of it later, where the first have not; and what is nearly due goes along.
#[test]
fn the_next_witnesses_step_in_later() {
    let hour = 3_600_000;
    let o = |n: u16, rank: usize, age_ms: u64| Owed { node: who(n), tip: (1, [0; 32]), age_ms, rank };
    let nodes = |owed: Vec<Owed>| due(owed, 6 * hour).iter().map(|o| port_of(&o.node)).collect::<Vec<_>>();
    assert!(nodes(vec![o(1, 0, 6 * hour - 1), o(2, 2, 5 * hour)]).is_empty(), "nothing is due yet");
    assert_eq!(nodes(vec![o(1, 0, 6 * hour), o(2, 2, 3 * hour), o(3, 1, 3 * hour - 1), o(4, 3, 7 * hour)]), [1, 2], "with what is half due, in one record");
    assert_eq!(nodes(vec![o(4, 3, 7 * hour + hour / 2)]), [4], "the fourth, an hour and a half later");
    assert!(nodes(vec![o(7, 6, 8 * hour)]).is_empty());
}

/// The time of a note is the fleet's: never behind what this node has heard, though its own clock is.
#[tokio::test]
async fn a_note_bears_the_fleets_time() {
    let (dir, port) = fresh("fleet-time");
    let a = started(&dir, port, false).await;
    let heard = mycelium_core::sim_seam::wall_now_ms() + 20_000;
    a.task_ctx.hlc.observe(at(heard));
    let now = fleet_now(&a.task_ctx);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(now >= heard, "{} ms behind what it has heard", heard.saturating_sub(now));
}

/// Records of `a`'s own, sealed as if hours ago: planted under its key where its chain goes on.
pub(crate) async fn aged(a: &GossipAgent, hours: u64) {
    let id = a.node_id();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let k = a.task_ctx.tls.get().unwrap().signing_key();
    let r = AuditRecord { node_id: id.clone(), seq: 0, hlc: at(now - hours * 3_600_000), principal: "p".into(), action: AuditAction::Write, target: "aged".into(), outcome: AuditOutcome::Success, detail: None, prev_hash: [0; 32] };
    assert!(a.kv().set(crate::audit_key(id, 0), SignedAuditRecord::sign(r, a.fleet_id().unwrap(), &k).unwrap().encode()));
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..800 {
        if ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{what}");
}

/// Three nodes under one CA.
pub(crate) async fn three(tag: &str) -> ([GossipAgent; 3], std::path::PathBuf) {
    let (dir, port) = fresh(tag);
    let a = started(&dir, port, false).await;
    let mut all = vec![a];
    for _ in 0..2 {
        let p = crate::test_util::alloc_port();
        let mut cfg = crate::agent::audit_history::tests::config(&dir, p, false);
        cfg.bootstrap_peers = vec![all[0].node_id().clone()];
        let n = GossipAgent::new(NodeId::new("127.0.0.1", p).unwrap(), cfg);
        n.start().await.unwrap();
        all.push(n);
    }
    until("three nodes know each other's keys", || all.iter().all(|n| all.iter().all(|m| n.node_id() == m.node_id() || !n.trusted_identity_keys(m.node_id()).is_empty()))).await;
    // Nobody knows their logs, so their first records wait the whole time.
    until("nothing waits", || all.iter().all(|n| n.task_ctx.audit_chain.lock().unwrap().waiting.is_none())).await;
    (all.try_into().map_err(|_| "three").unwrap(), dir)
}

pub(crate) fn notes_in(n: &GossipAgent) -> usize {
    n.audit_stream(n.node_id()).iter().filter(|r| is_note(&r.record)).count()
}

/// The two others note a stream once when it is due, and then no more: not for the notes themselves, which are records too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_others_note_a_stream_once_and_idle_nodes_write_nothing() {
    let ([a, b, c], dir) = three("witness").await;
    // Their own first looks are over; from here on the looks are this test's, and those that follow a note.
    until("the first looks", || [&a, &b, &c].iter().all(|n| n.task_ctx.audit_history.has_looked())).await;
    aged(&a, 7).await;
    let id = a.node_id().clone();
    until("the record reaches both", || [&b, &c].iter().all(|n| n.audit_stream(&id).len() == 1)).await;
    let everybody = || [&a, &b, &c].into_iter().for_each(|n| look(&n.task_ctx));
    everybody();
    everybody();
    let first = [notes_in(&a), notes_in(&b), notes_in(&c)];
    until("the notes reach everybody", || [&a, &b, &c].iter().all(|n| n.audit_stream(b.node_id()).len() == 1 && n.audit_stream(c.node_id()).len() == 1)).await;
    for _ in 0..4 {
        everybody();
    }
    let later = [notes_in(&a), notes_in(&b), notes_in(&c)];
    let said = |n: &GossipAgent| {
        let mut w: Vec<(NodeId, u64)> = n.audit_notes(&id).into_iter().map(|n| (n.witness, n.seq)).collect();
        w.sort_by_key(|(n, _)| port_of(n));
        w
    };
    let mut both = vec![(b.node_id().clone(), 0), (c.node_id().clone(), 0)];
    both.sort_by_key(|(n, _)| port_of(n));
    let known = (said(&a), said(&b), said(&c));
    // A witness whose key is called stolen is believed no more, by whoever has heard.
    let ended = |key| mycelium_core::removal::NodeStanding { anchored: None, ended: [(key, KeyEnd::stolen(1))].into() };
    a.task_ctx.key_standing.set(c.node_id(), ended(c.identity_public_key().unwrap()));
    let without = said(&a);
    // The witness rotates: what it said is said again under the new key, with the time it gave.
    let b_id = b.node_id().clone();
    let gave = b.audit_notes(&id).into_iter().find(|n| n.witness == *b.node_id()).unwrap();
    let looks = || b.task_ctx.audit_history.looks.load(std::sync::atomic::Ordering::SeqCst);
    // A rotation and a checkpoint wake the node's own look, which goes before this test's: a node has one at a time.
    let over = looks();
    b.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    until("its own look after the rotation", || looks() > over).await;
    look(&b.task_ctx);
    look(&b.task_ctx);
    let new_key = b.identity_public_key().unwrap();
    let again: Vec<_> = b.audit_notes(&id).into_iter().filter(|n| n.key == new_key).collect();
    // It prunes its own log, and the notes go with it: it says them again.
    let over = looks();
    b.audit_checkpoint().unwrap();
    until("its own look after the checkpoint", || looks() > over).await;
    let pruned = b.audit_prune_to_checkpoint();
    let between = notes_in(&b);
    look(&b.task_ctx);
    look(&b.task_ctx);
    let after_pruning: Vec<_> = b.audit_notes(&id).into_iter().filter(|n| n.witness == b_id).map(|n| (n.seq, n.content_hash, n.at_ms)).collect();
    let once = notes_in(&b);
    look(&b.task_ctx);
    let settled = notes_in(&b);
    for n in [a, b, c] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((pruned > 0, between, once, settled), (true, 0, 1, 1));
    assert_eq!(after_pruning, [(gave.seq, gave.content_hash, gave.at_ms)]);
    assert_eq!((first, later), ([0, 1, 1], [0, 1, 1]), "one note each, and none for a note");
    assert_eq!(known, (both.clone(), both.clone(), both));
    assert_eq!(without, [(b_id, 0)]);
    assert_eq!(again.iter().map(|n| (n.seq, n.content_hash, n.at_ms)).collect::<Vec<_>>(), [(gave.seq, gave.content_hash, gave.at_ms)]);
}

/// **A node whose own log does not stand in its own eyes writes no note**: its key was called stolen and it goes on with it, or there are two histories of it. Nobody could take its
/// word, and as it did not find its notes again it said them anew at each look, without end. With a new key it says each once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_witness_whose_own_log_does_not_stand_writes_nothing() {
    for stolen in [true, false] {
        let ([a, b, c], dir) = three("no-word").await;
        until("the first looks", || [&a, &b, &c].iter().all(|n| n.task_ctx.audit_history.has_looked())).await;
        aged(&a, 7).await;
        until("the record is there", || b.audit_stream(a.node_id()).len() == 1).await;
        look(&b.task_ctx);
        look(&b.task_ctx);
        let first = notes_in(&b);
        let key = b.identity_public_key().unwrap();
        if stolen {
            b.task_ctx.key_standing.set(b.node_id(), mycelium_core::removal::NodeStanding { anchored: None, ended: [(key, KeyEnd::stolen(1))].into() });
        } else {
            saw_another(&b.task_ctx.audit_history, b.node_id(), 0, key, mycelium_core::sim_seam::wall_now_ms());
        }
        let looks = || b.task_ctx.audit_history.looks.load(std::sync::atomic::Ordering::SeqCst);
        let over = looks();
        for _ in 0..5 {
            look(&b.task_ctx);
        }
        // No look of its own follows either: nothing wakes it.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let (then, own_looks) = (notes_in(&b), looks() - over - 5);
        seal(&a, "ask");
        let asked = a.audit_note_now().await.unwrap().1.into_iter().find(|n| n.witness == *b.node_id()).unwrap().answer;
        let again = if stolen {
            let over = looks();
            b.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
            until("its own look after the rotation", || looks() > over).await;
            for _ in 0..3 {
                look(&b.task_ctx);
            }
            notes_in(&b)
        } else {
            2
        };
        for n in [a, b, c] {
            n.shutdown().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((first, then, own_looks), (1, 1, 0), "stolen: {stolen}");
        assert!(asked.as_ref().is_err_and(|e| e.contains("does not stand")), "{asked:?}");
        assert_eq!(again, 2, "what it had said, once more under its new key");
    }
}

/// A note that this node's log did not take is said again at the next look, and then no more.
#[tokio::test]
async fn a_note_that_was_not_sealed_is_tried_again() {
    let (dir, port) = fresh("not-sealed");
    let a = started(&dir, port, false).await;
    let (ctx, stream) = (&a.task_ctx, NodeId::new("10.0.0.1", 1).unwrap());
    let mine = WitnessNote { witness: a.node_id().clone(), seq: 0, content_hash: [1; 32], at_ms: 1, note_seq: 0, key: [9; 32] };
    let (before, lowest): (Notes, HashMap<NodeId, u64>) = ([(stream.clone(), vec![mine])].into(), [(stream, 0)].into());
    let say = || {
        round(ctx, Vec::new(), &before, &mut Notes::new(), &lowest, 2);
        notes_in(&a)
    };
    // At the end of the sequence there is no place for another record.
    let next = std::mem::replace(&mut ctx.audit_chain.lock().unwrap().next_seq, u64::MAX);
    let refused = say();
    ctx.audit_chain.lock().unwrap().next_seq = next;
    let then = [say(), say()];
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((refused, then), (0, [1, 1]));
}

/// Asked for, a note is there in seconds, from every other node of a fleet of three. A node alone has no witness, and is told so by an empty
/// list; one that sealed nothing has nothing to note.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_note_on_request_and_what_a_small_fleet_has() {
    let ([a, b, c], dir) = three("ask").await;
    let nothing = a.audit_note_now().await;
    seal(&a, "before the work");
    // A node that is fetching its own log writes no note: it does not know yet what it had noted. It says so, and writes it afterwards.
    let b_waits = |w: Option<Vec<_>>| b.task_ctx.audit_chain.lock().unwrap().waiting = w;
    b_waits(Some(Vec::new()));
    let b_says = a.audit_note_now().await.unwrap().1.into_iter().find(|n| n.witness == *b.node_id()).unwrap().answer;
    let owed = vec![Owed { node: c.node_id().clone(), tip: (0, [1; 32]), age_ms: u64::MAX, rank: 0 }];
    let had = notes_in(&b);
    round(&b.task_ctx, owed, &Notes::new(), &mut Notes::new(), &HashMap::new(), 1);
    let while_waiting = notes_in(&b) > had || !b.task_ctx.audit_chain.lock().unwrap().waiting.as_ref().unwrap().is_empty();
    b_waits(None);
    let (seq, asked) = a.audit_note_now().await.unwrap();
    let mut answered: Vec<(u16, Result<u64, String>)> = asked.into_iter().map(|n| (port_of(&n.witness), n.answer.map(|(seq, _)| seq))).collect();
    answered.sort();
    // A moment later, with nothing new, the same note answers.
    let before = notes_in(&b) + notes_in(&c);
    let again = a.audit_note_now().await.unwrap().1.iter().filter(|n| n.answer.is_ok()).count();
    let after = notes_in(&b) + notes_in(&c);
    // What was noted a moment ago is in a file made now, though this node has not looked since.
    until("the notes are here", || [&b, &c].iter().all(|n| a.audit_stream(n.node_id()).iter().any(|r| is_note(&r.record)))).await;
    let in_the_file = a.audit_evidence(a.node_id()).lines().filter(|l| l.starts_with("{\"note\"")).count();
    a.task_ctx.audit_chain.lock().unwrap().waiting = Some(Vec::new());
    let asker_waits = a.audit_note_now().await;
    a.task_ctx.audit_chain.lock().unwrap().waiting = None;
    let mut others = vec![(port_of(b.node_id()), Ok(0)), (port_of(c.node_id()), Ok(0))];
    others.sort();
    for n in [a, b, c] {
        n.shutdown().await;
    }
    let (alone_dir, port) = fresh("ask-alone");
    let alone = started(&alone_dir, port, false).await;
    seal(&alone, "x");
    let none = alone.audit_note_now().await.unwrap();
    alone.shutdown().await;
    for d in [dir, alone_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(nothing.is_err_and(|e| e.to_string().contains("no audit record yet")));
    assert_eq!((seq, answered), (0, others));
    assert!(b_says.is_err_and(|e| e.contains("fetching its own log")) && !while_waiting);
    assert_eq!(in_the_file, 2);
    assert!(asker_waits.is_err_and(|e| e.to_string().contains("fetching its audit log")));
    assert_eq!((before, again, after), (2, 2, 2));
    assert_eq!(none, (0, vec![]));
}
