//! Notes on other nodes' audit streams: what they are worth to a reader, who writes them, and when.

use super::*;
use crate::agent::audit::SignedAuditRecord;
use crate::agent::audit_history::tests::{at, chain, end, fresh, key, names, node, seal, signers, started, T};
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
        assert_eq!(names(&judged(&[says(1, &r[3], ms)]))[2], basis);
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

/// Records of `a`'s own, sealed as if hours ago: planted under its key where its chain goes on.
async fn aged(a: &GossipAgent, hours: u64) {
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
async fn three(tag: &str) -> ([GossipAgent; 3], std::path::PathBuf) {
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
    (all.try_into().map_err(|_| "three").unwrap(), dir)
}

fn notes_in(n: &GossipAgent) -> usize {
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
    // The witness rotates: what it said is said again under the new key, with the time it gave.
    let gave = b.audit_notes(&id).into_iter().find(|n| n.witness == *b.node_id()).unwrap();
    b.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    look(&b.task_ctx);
    look(&b.task_ctx);
    let new_key = b.identity_public_key().unwrap();
    let again: Vec<_> = b.audit_notes(&id).into_iter().filter(|n| n.key == new_key).collect();
    for n in [a, b, c] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((first, later), ([0, 1, 1], [0, 1, 1]), "one note each, and none for a note");
    assert_eq!(known, (both.clone(), both.clone(), both));
    assert_eq!(again.iter().map(|n| (n.seq, n.content_hash, n.at_ms)).collect::<Vec<_>>(), [(gave.seq, gave.content_hash, gave.at_ms)]);
}

/// Asked for, a note is there in seconds, from every other node of a fleet of three. A node alone has no witness, and is told so by an empty
/// list; one that sealed nothing has nothing to note.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_note_on_request_and_what_a_small_fleet_has() {
    let ([a, b, c], dir) = three("ask").await;
    let nothing = a.audit_note_now().await;
    seal(&a, "before the work");
    let (seq, asked) = a.audit_note_now().await.unwrap();
    let mut answered: Vec<(u16, Result<u64, String>)> = asked.into_iter().map(|n| (port_of(&n.witness), n.answer.map(|(seq, _)| seq))).collect();
    answered.sort();
    // A moment later, with nothing new, the same note answers.
    let before = notes_in(&b) + notes_in(&c);
    let again = a.audit_note_now().await.unwrap().1.iter().filter(|n| n.answer.is_ok()).count();
    let after = notes_in(&b) + notes_in(&c);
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
    assert_eq!((before, again, after), (2, 2, 2));
    assert_eq!(none, (0, vec![]));
}
