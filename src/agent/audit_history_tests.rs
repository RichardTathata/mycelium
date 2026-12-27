//! Whether an audit record counts, and on what basis. The judgment is a function of records, keys and points, so most of it is
//! tested without a node.

use super::*;
use crate::agent::audit::{AuditAction, AuditCheckpoint, AuditOutcome, AuditVerifyError};
use mycelium_core::sig::{FleetId, SecretKey};

const T: u64 = 1_800_000_000_000;

fn fleet() -> FleetId {
    FleetId::from_bytes([3; 32]).unwrap()
}

fn node() -> NodeId {
    NodeId::new("127.0.0.1", 7100).unwrap()
}

fn at(ms: u64) -> u64 {
    mycelium_core::hlc::pack(ms, 0)
}

struct Key(ed25519_dalek::SigningKey, SecretKey);

fn key(n: u8) -> Key {
    let ed = ed25519_dalek::SigningKey::from_bytes(&[n; 32]);
    let pair = SecretKey::pair(&ed, &[n; 32]).unwrap();
    Key(ed, pair)
}

impl Key {
    fn raw(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// First certified at `first`, its certificate not looked at.
    fn signer(&self, first: u64, state: AuditKeyState, end: Option<KeyEnd>) -> Signer {
        Signer {
            key: self.raw(),
            ed25519: PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &self.raw()).unwrap(),
            pair: self.1.public().clone(),
            record: Arc::from(vec![self.raw()[0]]),
            first_issued_ms: first,
            ends_ms: u64::MAX,
            state,
            end,
        }
    }
}

fn signers(keys: Vec<Signer>) -> Signers {
    Signers { fleet: fleet(), keys, unchecked: Vec::new() }
}

/// Records on top of `(seq, hash)`: each by its key, at its time.
fn chain(from: Option<(u64, [u8; 32])>, by: &[(&Key, u64)]) -> Vec<SignedAuditRecord> {
    let (mut seq, mut prev) = from.map_or((0, [0; 32]), |(s, h)| (s + 1, h));
    by.iter()
        .map(|(k, ms)| {
            let r = AuditRecord {
                node_id: node(), seq, hlc: at(*ms), principal: "p".into(), action: AuditAction::Admin, target: format!("t/{seq}/{ms}"),
                outcome: AuditOutcome::Success, detail: None, prev_hash: prev,
            };
            (seq, prev) = (seq + 1, r.content_hash());
            SignedAuditRecord::sign(r, fleet(), &k.0).unwrap()
        })
        .collect()
}

fn end(r: &[SignedAuditRecord]) -> Option<(u64, [u8; 32])> {
    r.last().map(|r| (r.record.seq, r.record.content_hash()))
}

fn checkpoint(k: &Key, seq: u64, prev_hash: [u8; 32]) -> SignedAuditCheckpoint {
    let c = AuditCheckpoint { node_id: node(), checkpoint_seq: seq, prev_hash, hlc: at(T), revocation_root: [0; 32], revocations: 0 };
    SignedAuditCheckpoint::sign(c, fleet(), &k.1).unwrap()
}

fn point(r: &SignedAuditRecord, k: &Key, at_ms: u64) -> Chain {
    Chain { points: vec![Point { seq: r.record.seq, hash: r.record.content_hash(), key: k.raw(), at_ms }] }
}

fn names(j: &Judged) -> Vec<&'static str> {
    j.records.iter().map(|r| r.standing.basis()).collect()
}

/// A key whose certificate has ended, or that was replaced: what it signed counts where the current key is linked on top of it, and a
/// record it signs afterwards counts for nothing, whatever date it bears.
#[test]
fn a_past_keys_records_count_by_what_is_linked_on_top_of_them() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let mut r = chain(None, &[(&old, T), (&old, T + 1), (&new, T + 2), (&new, T + 3)]);
    let late = chain(end(&r), &[(&old, T + 1)]);
    r.extend(late);
    let j = judge_with(&node(), r, &[], &keys, &[]);
    assert_eq!(names(&j), ["linked_by_current_key", "linked_by_current_key", "current_key", "current_key", "not_linked"]);
    // With no current key and nothing seen, a signature is all there is, and it is not enough.
    let gone = signers(vec![old.signer(1, AuditKeyState::Past, None)]);
    assert_eq!(names(&judge_with(&node(), chain(None, &[(&old, T)]), &[], &gone, &[])), ["not_linked"]);
}

/// Only the current key's checkpoint stands behind the records before it.
#[test]
fn a_checkpoint_counts_under_the_current_key_only() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&old, T + 1)]);
    let (_, head) = end(&r).unwrap();
    assert_eq!(names(&judge_with(&node(), r.clone(), &[checkpoint(&old, 2, head)], &keys, &[])), ["not_linked"; 2]);
    assert_eq!(names(&judge_with(&node(), r.clone(), &[checkpoint(&new, 2, [9; 32])], &keys, &[])), ["not_linked"; 2], "of another chain");
    assert_eq!(names(&judge_with(&node(), r, &[checkpoint(&new, 2, head)], &keys, &[])), ["linked_by_current_key"; 2]);
}

/// The table of the runbook, §3: a stolen key's record by what there is to show for it.
#[test]
fn a_stolen_keys_record_counts_only_with_something_from_before_the_theft() {
    let (k, new) = (key(1), key(2));
    let stolen = KeyEnd::stolen(at(T));
    let keys = |current| signers(vec![new.signer(2, if current { AuditKeyState::Current } else { AuditKeyState::Past }, None), k.signer(1, AuditKeyState::Stolen, Some(stolen))]);
    let before = chain(None, &[(&k, T - 3_600_000), (&k, T - 1_800_000)]);
    let judged = |points: &[Chain], current: bool| {
        let mut r = before.clone();
        if current {
            r.extend(chain(end(&r), &[(&new, T + 5)]));
        }
        names(&judge_with(&node(), r, &[], &keys(current), points))[..2].to_vec()
    };
    let seen = |ms| [point(&before[1], &k, ms)];
    assert_eq!(judged(&[], false), ["key_stolen"; 2]);
    assert_eq!(judged(&[], true), ["own_word"; 2]);
    assert_eq!(judged(&seen(T - THEFT_MARGIN_MS), true), ["seen_here"; 2], "more than the node's word");
    // Seen within the margin of the stated time, or after it, the thief may have made it.
    assert_eq!(judged(&seen(T - THEFT_MARGIN_MS + 1), false), ["key_stolen"; 2]);
    // The edge, for a point of the record itself and for one of the new key's record on top of it: the last moment that counts is five
    // minutes before the stated time. In the allowance, at the time and after it, there is the node's word and no more.
    let mut r = before.clone();
    r.extend(chain(end(&r), &[(&new, T + 5)]));
    for (ms, basis) in [(T - THEFT_MARGIN_MS, "seen_here"), (T - THEFT_MARGIN_MS + 1, "own_word"), (T - 1, "own_word"), (T, "own_word"), (T + 1, "own_word")] {
        for on_top in [point(&r[1], &k, ms), point(&r[2], &new, ms)] {
            let whose = on_top.points[0].seq;
            let j = judge_with(&node(), r.clone(), &[], &keys(true), &[on_top]);
            assert_eq!(names(&j), [basis, basis, "current_key"], "a point of record {whose}, seen {} ms from the theft", ms as i64 - T as i64);
        }
    }
    // Two points, one from before the theft and one after it: the early one counts.
    let both = [point(&r[1], &k, T - THEFT_MARGIN_MS), point(&r[2], &new, T + 6)];
    assert_eq!(names(&judge_with(&node(), r, &[], &keys(true), &both)), ["seen_here", "seen_here", "current_key"]);
    // A point reaches down through the links, never up.
    assert_eq!(judged(&[point(&before[0], &k, T - 3_000_000)], false), ["seen_here", "key_stolen"]);
    // After the stated time nothing counts, not even linked under the new key; what is before it does.
    let mut r = chain(None, &[(&k, T - 1), (&k, T + 1)]);
    r.extend(chain(end(&r), &[(&new, T + 2)]));
    assert_eq!(names(&judge_with(&node(), r, &[], &keys(true), &[])), ["own_word", "after_key_ended", "current_key"]);
}

/// A retired key is the node's own: up to its end it counts as any past key does.
#[test]
fn a_retired_keys_record_counts_up_to_its_end() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Retired, Some(KeyEnd::retired(at(T))))]);
    let j = judge_with(&node(), chain(None, &[(&old, T), (&old, T + 1), (&new, T + 2)]), &[], &keys, &[]);
    assert_eq!(names(&j), ["linked_by_current_key", "after_key_ended", "current_key"]);
    assert_eq!(j.records[0].standing.key(), Some("retired"));
}

/// A record of another node, one nobody known signed and one whose link is broken carry nothing.
#[test]
fn nothing_reaches_a_record_through_a_broken_link() {
    let (old, new, stranger) = (key(1), key(2), key(3));
    let keys = || signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&old, T + 1), (&new, T + 2)]);
    let mut other = r.clone();
    other[1] = chain(end(&r[..1]), &[(&old, T + 9)]).remove(0);
    assert_eq!(names(&judge_with(&node(), other, &[], &keys(), &[])), ["not_linked", "not_linked", "current_key"]);
    let mut planted = r.clone();
    planted[1] = chain(end(&r[..1]), &[(&stranger, T + 1)]).remove(0);
    assert_eq!(names(&judge_with(&node(), planted, &[], &keys(), &[])), ["not_linked", "not_signed", "current_key"]);
    assert_eq!(names(&judge_with(&NodeId::new("127.0.0.1", 7101).unwrap(), r, &[], &keys(), &[])), ["not_signed"; 3]);
}

/// What somebody puts between two records detaches neither from the other: a node seals past a slot that is taken, and the link goes by the hash.
#[test]
fn a_record_in_between_detaches_nothing() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&old, T + 1)]);
    let between = chain(end(&r), &[(&old, T + 1)]);
    let mut link = chain(end(&r), &[(&new, T + 5)]).remove(0).record;
    link.seq = 3;
    let link = SignedAuditRecord::sign(link, fleet(), &new.0).unwrap();
    let j = judge_with(&node(), [r, between, vec![link]].concat(), &[], &keys, &[]);
    assert_eq!(names(&j), ["linked_by_current_key", "linked_by_current_key", "not_linked", "current_key"]);
    assert_eq!(j.tips.iter().map(|t| t.seq).collect::<Vec<_>>(), [3]);
}

/// A record under a key whose certificate this node cannot check is neither forged nor unsigned, and says so. It carries nothing.
#[test]
fn a_record_this_node_cannot_check_has_a_name_of_its_own() {
    let (earlier, new, stranger) = (key(1), key(2), key(3));
    let mut keys = signers(vec![new.signer(2, AuditKeyState::Current, None)]);
    keys.unchecked.push(PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &earlier.raw()).unwrap());
    let j = judge_with(&node(), chain(None, &[(&earlier, T), (&stranger, T + 1), (&new, T + 2)]), &[], &keys, &[]);
    assert_eq!(names(&j), ["signer_unknown", "not_signed", "current_key"]);
    assert!(j.records[0].standing.explain().contains("CA this node does not trust"));
}

/// Two histories, both signed under a good key: neither is chosen, and what lies below the fork is not touched.
#[test]
fn two_branches_with_support_are_a_conflict_from_the_fork_on() {
    let k = key(1);
    let keys = signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let honest = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let mut forked = honest[..1].to_vec();
    forked.extend(chain(end(&forked), &[(&k, T + 7), (&k, T + 8)]));
    let j = judge_with(&node(), forked, &[], &keys, &[point(&honest[1], &k, T + 3)]);
    assert_eq!((j.conflict, names(&j)), (Some(1), vec!["current_key", "two_branches", "two_branches"]));
    assert!(judge_with(&node(), honest.clone(), &[], &keys, &[point(&honest[1], &k, T + 3)]).conflict.is_none());
}

fn look_with(h: &AuditHistory, records: &[SignedAuditRecord], keys: &Signers, now: u64) -> Judged {
    let chains = h.lock().chains.get(&node()).cloned().unwrap_or_default();
    let j = judge_with(&node(), records.to_vec(), &[], keys, &chains);
    let held = records.iter().flat_map(|r| [r.record.content_hash(), r.record.prev_hash]).collect();
    h.remember(&node(), &j, keys, &held, now);
    j
}

/// A forged high sequence number does not make a reader forget the chain it knew, and a chain that found no place pushes no other out.
#[test]
fn what_was_seen_is_not_pushed_out() {
    let (k, h) = (key(1), AuditHistory::default());
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let honest = chain(None, &[(&k, T), (&k, T + 1)]);
    look_with(&h, &honest, &keys(), T + 10);
    let mut all = honest.clone();
    for i in 0..MAX_CHAINS as u64 {
        all.extend(chain(Some((1_000 * (i + 1), [i as u8 + 1; 32])), &[(&k, T + 2)]));
        look_with(&h, &all, &keys(), T + 20 + i);
    }
    let inner = h.lock();
    let chains = &inner.chains[&node()];
    assert_eq!(chains.len(), MAX_CHAINS);
    assert_eq!((chains[0].points[0].seq, chains[0].points[0].hash), end(&honest).unwrap(), "the first keeps its place");
    assert!(inner.full.contains(&node()), "and the one without a place is said");
}

/// One chain is followed as it grows: points close together now, further apart the older they are, and the first is kept.
#[test]
fn a_chains_points_thin_out_with_age() {
    let mut c = Chain::default();
    for i in 0..2_000u64 {
        c.push(Point { seq: i, hash: [0; 32], key: [0; 32], at_ms: T + i * 600_000 });
        assert!(c.points.len() <= MAX_POINTS);
    }
    let ages: Vec<u64> = c.points.iter().map(|p| 1_999 - p.seq).collect();
    assert_eq!((ages[0], *ages.last().unwrap()), (1_999, 0));
    // Whatever the time of a theft, a point from before it is not more than about as long before it as it is ago.
    for theft in 1..1_900 {
        let last = ages.iter().rev().find(|a| **a >= theft).unwrap();
        assert!(*last <= 3 * theft + 3, "theft {theft} ago, last point {last} ago: {ages:?}");
    }
}

/// Once a key is called stolen, its points from after the time are void, and give their place up.
#[test]
fn a_stolen_keys_later_points_are_void() {
    let (k, h) = (key(1), AuditHistory::default());
    let r = chain(None, &[(&k, T - 7_200_000), (&k, T - 3_600_000), (&k, T + 1)]);
    let good = signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    look_with(&h, &r[..2], &good, T - 3_000_000);
    look_with(&h, &r, &good, T + 2);
    let bad = signers(vec![k.signer(1, AuditKeyState::Stolen, Some(KeyEnd::stolen(at(T))))]);
    assert_eq!(names(&look_with(&h, &r, &bad, T + 9)), ["seen_here", "seen_here", "after_key_ended"]);
    let left: Vec<u64> = h.lock().chains[&node()].iter().flat_map(|c| &c.points).map(|p| p.seq).collect();
    assert_eq!(left, [1]);
}

/// A certificate is kept for as long as its key signed something held here, and no other is.
#[test]
fn a_certificate_is_kept_while_a_record_needs_it() {
    let (old, new, idle, h) = (key(1), key(2), key(9), AuditHistory::default());
    let keys = || signers(vec![new.signer(3, AuditKeyState::Current, None), idle.signer(2, AuditKeyState::Past, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&new, T + 1)]);
    let kept = |h: &AuditHistory| {
        let mut k: Vec<[u8; 32]> = h.lock().certificates[&node()].keys().copied().collect();
        k.sort();
        k
    };
    let mut both = vec![old.raw(), new.raw()];
    both.sort();
    look_with(&h, &r, &keys(), T);
    assert_eq!(kept(&h), both, "not the key that signed nothing here");
    look_with(&h, &r[1..], &keys(), T + 1);
    assert_eq!(kept(&h), [new.raw()], "the old key's record is gone");
}

/// The journal gives back what was seen, across a restart and a compaction.
#[tokio::test]
async fn what_was_seen_survives_a_restart() {
    let path = std::env::temp_dir().join(format!("myc-audit-history-{}", crate::test_util::alloc_port())).join("history.journal");
    let k = key(1);
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let r = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let own = OwnCheckpoint { seq: 2, prev_hash: [7; 32], key: k.raw() };
    let h = AuditHistory::default();
    h.install(AuditHistory::open(&path).unwrap());
    for n in 1..=3 {
        look_with(&h, &r[..n], &keys(), T + n as u64);
        h.write().await;
    }
    h.made_checkpoint(own);
    h.write().await;
    // The certificate of this test is no certificate, so it does not read back: leave it out.
    h.lock().certificates.clear();
    h.compact().await;
    let chains = h.lock().chains.clone();
    drop(h);
    let again = AuditHistory::default();
    again.install(AuditHistory::open(&path).unwrap());
    let read = again.lock().chains.clone();
    assert_eq!((read, again.own_checkpoints(&k.raw())), (chains, vec![own]));
    assert_eq!(crate::agent::journal::read_journal(&path).unwrap().len(), 2, "one entry of points, the last, and the checkpoint");
    drop(again);
    std::fs::write(&path, crate::agent::journal::frame(b"hello").unwrap()).unwrap();
    assert!(AuditHistory::open(&path).err().is_some_and(|e| e.contains("history.journal")), "one that does not read refuses, by name");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

// ── On nodes ────────────────────────────────────────────────────────────────────────────────

fn config(dir: &std::path::Path, port: u16, persisted: bool) -> crate::GossipConfig {
    let mut cfg = crate::GossipConfig::default();
    cfg.bind_port = port;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.join("certs");
    cfg.tls = Some(tls);
    if persisted {
        let mut p = crate::config::PersistenceConfig::new(dir.join("data"));
        p.sync_mode = crate::config::SyncMode::Flush;
        cfg.persistence = Some(p);
    }
    cfg
}

async fn started(dir: &std::path::Path, port: u16, persisted: bool) -> crate::GossipAgent {
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config(dir, port, persisted));
    a.start().await.unwrap();
    a
}

fn fresh(tag: &str) -> (std::path::PathBuf, u16) {
    let port = crate::test_util::alloc_port();
    let dir = std::env::temp_dir().join(format!("myc-audit-standing-{tag}-{port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    (dir, port)
}

fn seal(a: &crate::GossipAgent, target: &str) {
    a.audit(AuditAction::Write, "p", target, AuditOutcome::Success, None).unwrap();
}

/// A checkpoint in the store under this node's current key is not one this node made: whoever had the key could write it. Only its own
/// memory says which it made, and it outlives a restart.
#[tokio::test]
async fn a_node_prunes_only_to_a_checkpoint_it_made_itself() {
    let (dir, port) = fresh("prune");
    let a = started(&dir, port, true).await;
    let id = a.node_id().clone();
    for i in 0..4 {
        seal(&a, &format!("t/{i}"));
    }
    let head = a.audit_stream(&id).last().unwrap().record.content_hash();
    let tls = a.task_ctx.tls.get().unwrap();
    let c = AuditCheckpoint { node_id: id.clone(), checkpoint_seq: 4, prev_hash: head, hlc: 1, revocation_root: [0; 32], revocations: 0 };
    let forged = SignedAuditCheckpoint::sign(c, tls.fleet(), &tls.identity_pair()).unwrap();
    assert!(a.kv().set(crate::checkpoint_key(&id, 4), forged.encode()));
    assert_eq!(a.audit_prune_to_checkpoint(), 0, "PRUNED to a checkpoint this node did not make");
    a.audit_checkpoint().unwrap();
    seal(&a, "after");
    a.shutdown().await;
    drop(a);
    let a = started(&dir, port, true).await;
    let pruned = a.audit_prune_to_checkpoint();
    let left = a.audit_verify(&id);
    // The memory gone, nothing is pruned until a checkpoint is made again.
    a.shutdown().await;
    drop(a);
    std::fs::remove_file(AuditHistory::path(&config(&dir, port, true).persistence.unwrap(), &id)).unwrap();
    let a = started(&dir, port, true).await;
    let forgotten = a.audit_prune_to_checkpoint();
    a.audit_checkpoint().unwrap();
    let again = a.audit_prune_to_checkpoint();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((pruned, forgotten, again), (4, 0, 1));
    assert_eq!(left.map(|t| t.current_key), Ok(1), "the stream reads from the checkpoint");
}

/// Nor to one it made of another history, as after its store was lost and grew again, nor to one under a key it has replaced since.
#[tokio::test]
async fn a_checkpoint_of_another_history_or_under_an_older_key_prunes_nothing() {
    let (dir, port) = fresh("prune-other");
    let a = started(&dir, port, false).await;
    let id = a.node_id().clone();
    for i in 0..3 {
        seal(&a, &format!("t/{i}"));
    }
    let key = a.identity_public_key().unwrap();
    a.task_ctx.audit_history.made_checkpoint(OwnCheckpoint { seq: 2, prev_hash: [9; 32], key });
    let another = a.audit_prune_to_checkpoint();
    a.audit_checkpoint().unwrap();
    a.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    let older_key = a.audit_prune_to_checkpoint();
    a.audit_checkpoint().unwrap();
    // The three, and the record that linked them under the new key.
    let own = a.audit_prune_to_checkpoint();
    let left = a.audit_stream(&id).len();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((another, older_key, own, left), (0, 0, 4, 0));
}

/// The fleet's CA can end the key a node signs with now. The node hears it like any other, and then its own records are not under a current
/// key to itself either.
#[tokio::test]
async fn a_nodes_own_key_that_the_ca_has_ended_is_not_current_to_the_node() {
    let (dir, port) = fresh("ca-ended");
    let a = started(&dir, port, false).await;
    let id = a.node_id().clone();
    seal(&a, "before");
    let basis = || a.audit_history(&id)[0].standing.basis();
    let good = basis();
    let key = a.identity_public_key().unwrap();
    a.task_ctx.key_standing.set(&id, mycelium_core::removal::NodeStanding {
        anchored: None,
        ended: [(key, KeyEnd::stolen(at(mycelium_core::sim_seam::wall_now_ms() + 1_000)))].into(),
    });
    let ended = basis();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((good, ended), ("current_key", "key_stolen"));
}

/// After a theft the node links its history under its new key at once, and the answer says that this is its own word. A record the thief
/// wrote on top of the node's last is not taken up by a restart, so the new key does not vouch for it.
#[tokio::test]
async fn a_theft_leaves_the_nodes_own_word_and_a_restart_takes_up_no_forgery() {
    let (dir, port) = fresh("theft");
    let a = started(&dir, port, true).await;
    let id = a.node_id().clone();
    seal(&a, "honest/0");
    seal(&a, "honest/1");
    look(&a.task_ctx);
    let before_the_rotation = mycelium_core::sim_seam::wall_now_ms();
    let (thief, stolen) = (a.task_ctx.tls.get().unwrap().signing_key(), a.identity_public_key().unwrap());
    a.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    let last = a.audit_stream(&id).last().unwrap().record.clone();
    let linked = (last.target.clone(), last.seq);
    let since = mycelium_core::sim_seam::wall_now_ms();
    a.revoke_identity_key(stolen, since).unwrap();
    let after_theft = a.audit_verify(&id);
    // Planted at the head's next slot: under the stolen key, linked, dated before the theft and before the rotation, which retired the key.
    let forged = AuditRecord { node_id: id.clone(), seq: last.seq + 1, hlc: at(before_the_rotation), principal: "thief".into(), action: AuditAction::Admin, target: "forged".into(), outcome: AuditOutcome::Success, detail: None, prev_hash: last.content_hash() };
    assert!(a.kv().set(crate::audit_key(&id, last.seq + 1), SignedAuditRecord::sign(forged, a.fleet_id().unwrap(), &thief).unwrap().encode()));
    a.shutdown().await;
    drop(a);
    let a = started(&dir, port, true).await;
    seal(&a, "honest/2");
    let history = a.audit_history(&id);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(linked, (crate::KEY_LINK_TARGET.to_string(), 2), "sealed at once under the new key");
    // Two records under the stolen key, and the link under the new one.
    assert_eq!(after_theft.map(|t| (t.own_word, t.current_key)), Ok((2, 1)));
    let of = |target: &str| history.iter().find(|j| j.signed.record.target == target).map(|j| (j.standing.name(), j.standing.basis()));
    assert_eq!(of("honest/1"), Some(("attested", "own_word")));
    assert_eq!(of("forged"), Some(("unattested", "key_stolen")), "VOUCHED: the new key links what the thief wrote");
    assert_eq!(of("honest/2"), Some(("attested", "current_key")));
}

/// What a dropped CA had certified stays readable where this node had judged it, and that CA makes nothing new count.
#[tokio::test]
async fn a_dropped_ca_keeps_what_was_read_and_adds_nothing() {
    let ((dir, port), (other, _)) = (fresh("here"), fresh("other-ca"));
    let b = started(&dir, port, false).await;
    // Another CA, as one this node used to trust, and a node it certified.
    let peer = NodeId::new("127.0.0.1", 7100).unwrap();
    mycelium_core::tls::mint_ca(&other).unwrap();
    let (cert, key_file) = mycelium_core::tls::issue_node_cert(&other, &peer, &other.join("out")).unwrap();
    let record = mycelium_core::tls::node_record::from_pem(&std::fs::read_to_string(cert).unwrap()).unwrap();
    let parsed = NodeRecord::parse(&record).unwrap().identity.key;
    let path = crate::agent::revocation::cert_record_key(&peer, &parsed);
    assert!(b.kv().set(path, record.clone()));
    let sk = mycelium_core::tls::key_file::PairKey::parse(&std::fs::read(&key_file).unwrap()).unwrap();
    let r = AuditRecord { node_id: peer.clone(), seq: 0, hlc: 1, principal: "p".into(), action: AuditAction::Admin, target: "t".into(), outcome: AuditOutcome::Success, detail: None, prev_hash: [0; 32] };
    assert!(b.kv().set(crate::audit_key(&peer, 0), SignedAuditRecord::sign(r, b.fleet_id().unwrap(), sk.ed25519()).unwrap().encode()));
    let of_record = || b.audit_history(&peer)[0].standing.basis();
    let (offered, unchecked) = (super::signers(&b.task_ctx, &peer).keys.len(), of_record());
    let verified = b.audit_verify(&peer);
    b.task_ctx.audit_history.lock().certificates.entry(peer.clone()).or_default().insert(parsed, record.into());
    let kept: Vec<_> = super::signers(&b.task_ctx, &peer).keys.iter().map(|k| (k.key, k.state)).collect();
    let checked = of_record();
    b.shutdown().await;
    for d in [dir, other] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert_eq!((unchecked, checked), ("signer_unknown", "not_linked"));
    assert_eq!(verified, Err(AuditVerifyError::UnknownSigner), "no key of it can be checked at all");
    assert_eq!(offered, 0, "a certificate of a CA this node does not trust shows nothing");
    assert_eq!(kept, [(parsed, AuditKeyState::Past)], "one it judged while it did shows whose key it was, and is never the current one");
}

/// An export checks without the node: the sink is given each key's certificate, and with the CA's certificate that is enough.
#[tokio::test]
async fn an_export_carries_the_certificates_that_check_it() {
    #[derive(Default)]
    struct Archive(std::sync::Mutex<(Vec<Vec<u8>>, Vec<SignedAuditRecord>)>);
    impl crate::AuditSink for Archive {
        fn certificate(&self, _: &NodeId, record: &[u8]) {
            self.0.lock().unwrap().0.push(record.to_vec());
        }
        fn export(&self, r: &SignedAuditRecord) {
            self.0.lock().unwrap().1.push(r.clone());
        }
    }
    let ((dir, port), (stranger, _)) = (fresh("export"), fresh("export-stranger"));
    let archive = Arc::new(Archive::default());
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config(&dir, port, false));
    a.with_audit_sink(Arc::clone(&archive) as Arc<dyn crate::AuditSink>);
    a.start().await.unwrap();
    let id = a.node_id().clone();
    seal(&a, "one");
    a.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    seal(&a, "three");
    let got = || archive.0.lock().unwrap().1.len() == 3;
    for _ in 0..400 {
        if got() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let cas = a.task_ctx.tls.get().unwrap().roots_der();
    // A checkpoint says what the node's revocation list was: the rotation put one in it.
    a.audit_checkpoint().unwrap();
    let said = crate::agent::audit::stored_checkpoints(&a.task_ctx, &id).pop().unwrap().checkpoint;
    let list = crate::agent::transparency::revocation_head(&a.task_ctx, &id);
    a.shutdown().await;
    assert_eq!((said.revocation_root, said.revocations), (list.0, list.1 as u64));
    assert_eq!(said.revocations, 1);
    mycelium_core::tls::mint_ca(&stranger).unwrap();
    let (certificates, records) = archive.0.lock().unwrap().clone();
    assert_eq!((certificates.len(), records.len()), (2, 3), "each key's certificate once");
    let signers = crate::AuditSigners::from_certificates(&id, &cas, &certificates).unwrap();
    assert_eq!(crate::verify_stream_from_genesis(&records, &id, &signers), Ok(()));
    let one = crate::AuditSigners::from_certificates(&id, &cas, &certificates[1..]).unwrap();
    assert_eq!(crate::verify_stream_from_genesis(&records, &id, &one), Err(AuditVerifyError::BadSignature { seq: 0 }));
    assert!(crate::AuditSigners::from_certificates(&NodeId::new("127.0.0.1", 9).unwrap(), &cas, &certificates).is_err(), "another node's");
    for d in [dir, stranger] {
        let _ = std::fs::remove_dir_all(d);
    }
}

// ── What a start takes on ───────────────────────────────────────────────────────────────────

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..800 {
        if ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{what}");
}

async fn joined(dir: &std::path::Path, port: u16, persisted: bool, peer: u16) -> crate::GossipAgent {
    let mut cfg = config(dir, port, persisted);
    if let Some(p) = cfg.persistence.as_mut() {
        p.base_path = dir.join(format!("data-{port}"));
    }
    cfg.bootstrap_peers = vec![NodeId::new("127.0.0.1", peer).unwrap()];
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.start().await.unwrap();
    a
}

fn by_thief(id: &NodeId, fleet: FleetId, k: &ed25519_dalek::SigningKey, seq: u64, ms: u64, prev: [u8; 32], target: &str) -> SignedAuditRecord {
    let r = AuditRecord { node_id: id.clone(), seq, hlc: at(ms), principal: "thief".into(), action: AuditAction::Admin, target: target.into(), outcome: AuditOutcome::Success, detail: None, prev_hash: prev };
    SignedAuditRecord::sign(r, fleet, k).unwrap()
}

fn read_as(n: &crate::GossipAgent, id: &NodeId) -> Vec<(String, &'static str)> {
    n.audit_history(id).iter().map(|j| (j.signed.record.target.clone(), j.standing.basis())).collect()
}

/// **A start takes on nothing an older key signed for where it stands in the stream.** The node replaced its key in the ordinary way, and somebody has the old
/// one. Any member can write what that key signs: on top of the log, dated before the rotation; or in the slots of the newest records, so that no record under
/// the new key is left to show the order; or a checkpoint over a log that was deleted. The node's next record must link none of it, or a peer reads it
/// as the node's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_takes_on_nothing_a_replaced_key_signed() {
    let mut vouched = Vec::new();
    for how in ["on top", "in their place", "a checkpoint"] {
        for persisted in [true, false] {
            let (dir, port) = fresh("replaced");
            let peer_port = crate::test_util::alloc_port();
            let peer = joined(&dir, peer_port, false, port).await;
            let a = joined(&dir, port, persisted, peer_port).await;
            let id = a.node_id().clone();
            seal(&a, "honest/0");
            seal(&a, "honest/1");
            let fleet = a.fleet_id().unwrap();
            let (old, old_pair) = { let tls = a.task_ctx.tls.get().unwrap(); (tls.signing_key(), tls.identity_pair()) };
            let when = mycelium_core::sim_seam::wall_now_ms();
            a.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
            seal(&a, "honest/2");
            let held = a.audit_stream(&id);
            until("the peer has the log", || peer.audit_stream(&id).len() == held.len()).await;
            let from = if how == "in their place" { 2 } else { held.len() };
            let mut prev = held[from - 1].record.content_hash();
            for (i, target) in ["FORGED/1", "FORGED/2", "FORGED/3"].iter().enumerate() {
                let r = by_thief(&id, fleet, &old, (from + i) as u64, when, prev, target);
                prev = r.record.content_hash();
                assert!(peer.kv().set(crate::audit_key(&id, r.record.seq), r.encode()));
            }
            if how == "a checkpoint" {
                let c = AuditCheckpoint { node_id: id.clone(), checkpoint_seq: 4 + 3, prev_hash: prev, hlc: at(when), revocation_root: [0; 32], revocations: 0 };
                assert!(peer.kv().set(crate::checkpoint_key(&id, 7), SignedAuditCheckpoint::sign(c, fleet, &old_pair).unwrap().encode()));
                for seq in 0..4 {
                    assert!(peer.kv().delete(crate::audit_key(&id, seq)));
                }
            }
            let forged = |n: &crate::GossipAgent| n.audit_stream(&id).iter().filter(|r| r.record.target.starts_with("FORGED")).count();
            until("the forgeries are at the node", || forged(&a) == 3).await;
            a.shutdown().await;
            drop(a);
            let a = joined(&dir, port, persisted, peer_port).await;
            until("the node has what the peer holds of its log", || forged(&a) == 3).await;
            seal(&a, "honest/after");
            until("the peer has the newest record", || peer.audit_stream(&id).iter().any(|r| r.record.target == "honest/after")).await;
            let read = read_as(&peer, &id);
            a.shutdown().await;
            peer.shutdown().await;
            let _ = std::fs::remove_dir_all(&dir);
            vouched.extend(read.iter().filter(|(t, b)| t.starts_with("FORGED") && *b != "not_linked").map(|(t, b)| format!("{how}, persisted {persisted}: {t} reads {b}")));
            assert!(read.iter().any(|(t, b)| t == "honest/after" && *b == "current_key"), "{how}, persisted {persisted}: {read:?}");
        }
    }
    assert!(vouched.is_empty(), "VOUCHED FOR A THIEF: {vouched:#?}");
}

/// A node that got a new key while it was down goes on from its own log: what it sealed last under the old key it wrote down itself. What stands on top of that
/// it does not take on.
#[tokio::test]
async fn a_new_key_at_a_start_carries_the_nodes_own_log_and_nothing_on_top_of_it() {
    let (dir, port) = fresh("offline-key");
    let a = started(&dir, port, true).await;
    let id = a.node_id().clone();
    seal(&a, "honest/0");
    seal(&a, "honest/1");
    let (old, fleet) = (a.task_ctx.tls.get().unwrap().signing_key(), a.fleet_id().unwrap());
    // Written by a member just before the stop, on top of the node's last, which it has not seen: the node seals no more.
    let last = a.audit_stream(&id).last().unwrap().record.clone();
    let r = by_thief(&id, fleet, &old, last.seq + 1, mycelium_core::sim_seam::wall_now_ms() - 1_000, last.content_hash(), "FORGED");
    assert!(a.kv().set(crate::audit_key(&id, r.record.seq), r.encode()));
    a.shutdown().await;
    drop(a);
    for f in std::fs::read_dir(dir.join("certs")).unwrap().map(|e| e.unwrap().path()) {
        if f.is_file() && !f.file_name().unwrap().to_string_lossy().starts_with("ca") {
            std::fs::remove_file(f).unwrap();
        }
    }
    let a = started(&dir, port, true).await;
    let new = a.identity_public_key().unwrap();
    seal(&a, "honest/2");
    let read = read_as(&a, &id);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_ne!(new, old.verifying_key().to_bytes(), "a new key");
    let of = |t: &str| read.iter().find(|(n, _)| n == t).map(|(_, b)| *b);
    assert_eq!((of("honest/1"), of("FORGED"), of("honest/2")), (Some("linked_by_current_key"), Some("not_linked"), Some("current_key")), "{read:?}");
}

/// A node that rotates while it seals puts no record under the old key above one under the new.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn a_rotation_among_seals_keeps_the_keys_in_order() {
    let (dir, port) = fresh("order");
    let a = Arc::new(started(&dir, port, false).await);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writers: Vec<_> = (0..4)
        .map(|w| {
            let (a, stop) = (Arc::clone(&a), Arc::clone(&stop));
            std::thread::spawn(move || {
                let mut i = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    i += 1;
                    seal(&a, &format!("w{w}/{i}"));
                    std::thread::sleep(std::time::Duration::from_micros(300));
                }
            })
        })
        .collect();
    for _ in 0..3 {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        a.rotate_identity(std::time::Duration::from_millis(20)).await.unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writers.into_iter().for_each(|w| w.join().unwrap());
    let id = a.node_id().clone();
    let keys = super::signers(&a.task_ctx, &id);
    let first: Vec<u64> = a.audit_stream(&id).iter().map(|r| keys.of_record(r).unwrap().first_issued_ms).collect();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(first.len() > 100 && first.first() != first.last(), "{} records", first.len());
    assert_eq!(first.windows(2).filter(|w| w[1] < w[0]).count(), 0, "an older key above a newer");
}
