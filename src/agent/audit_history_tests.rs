//! Whether an audit record counts, and on what basis. The judgment is a function of records, keys and points, so most of it is
//! tested without a node.

use super::*;
use crate::agent::audit::{AuditAction, AuditCheckpoint, AuditOutcome, AuditVerifyError};
use mycelium_core::sig::{FleetId, SecretKey};

pub(crate) const T: u64 = 1_800_000_000_000;

pub(crate) fn fleet() -> FleetId {
    FleetId::from_bytes([3; 32]).unwrap()
}

pub(crate) fn node() -> NodeId {
    NodeId::new("127.0.0.1", 7100).unwrap()
}

pub(crate) fn at(ms: u64) -> u64 {
    mycelium_core::hlc::pack(ms, 0)
}

pub(crate) struct Key(pub(crate) ed25519_dalek::SigningKey, pub(crate) SecretKey);

pub(crate) fn key(n: u8) -> Key {
    let ed = ed25519_dalek::SigningKey::from_bytes(&[n; 32]);
    let pair = SecretKey::pair(&ed, &[n; 32]).unwrap();
    Key(ed, pair)
}

impl Key {
    pub(crate) fn raw(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// First certified at `first`, its certificate not looked at.
    pub(crate) fn signer(&self, first: u64, state: AuditKeyState, end: Option<KeyEnd>) -> Signer {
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

pub(crate) fn signers(keys: Vec<Signer>) -> Signers {
    Signers { fleet: fleet(), keys, unchecked: Vec::new(), known: None }
}

/// Records on top of `(seq, hash)`: each by its key, at its time.
pub(crate) fn chain(from: Option<(u64, [u8; 32])>, by: &[(&Key, u64)]) -> Vec<SignedAuditRecord> {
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

/// `h` saw another record at `seq` of `of`'s stream under `key`, at `at_ms`.
pub(crate) fn saw_another(h: &AuditHistory, of: &NodeId, seq: u64, key: [u8; 32], at_ms: u64) {
    h.lock().chains.entry(of.clone()).or_default().push(Chain { points: vec![Point { seq, hash: [9; 32], key, at_ms }] });
}

pub(crate) fn end(r: &[SignedAuditRecord]) -> Option<(u64, [u8; 32])> {
    r.last().map(|r| (r.record.seq, r.record.content_hash()))
}

fn checkpoint(k: &Key, seq: u64, prev_hash: [u8; 32]) -> SignedAuditCheckpoint {
    let c = AuditCheckpoint { node_id: node(), checkpoint_seq: seq, prev_hash, hlc: at(T), revocation_root: [0; 32], revocations: 0 };
    SignedAuditCheckpoint::sign(c, fleet(), &k.1).unwrap()
}

fn point(r: &SignedAuditRecord, k: &Key, at_ms: u64) -> Chain {
    Chain { points: vec![Point { seq: r.record.seq, hash: r.record.content_hash(), key: k.raw(), at_ms }] }
}

pub(crate) fn names(j: &Judged) -> Vec<&'static str> {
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
    let j = judge_with(&node(), r, &[], &keys, &[], &[]);
    assert_eq!(names(&j), ["linked_by_current_key", "linked_by_current_key", "current_key", "current_key", "not_linked"]);
    // With no current key and nothing seen, a signature is all there is, and it is not enough.
    let gone = signers(vec![old.signer(1, AuditKeyState::Past, None)]);
    assert_eq!(names(&judge_with(&node(), chain(None, &[(&old, T)]), &[], &gone, &[], &[])), ["not_linked"]);
}

/// Only the current key's checkpoint stands behind the records before it.
#[test]
fn a_checkpoint_counts_under_the_current_key_only() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&old, T + 1)]);
    let (_, head) = end(&r).unwrap();
    assert_eq!(names(&judge_with(&node(), r.clone(), &[checkpoint(&old, 2, head)], &keys, &[], &[])), ["not_linked"; 2]);
    assert_eq!(names(&judge_with(&node(), r.clone(), &[checkpoint(&new, 2, [9; 32])], &keys, &[], &[])), ["not_linked"; 2], "of another chain");
    assert_eq!(names(&judge_with(&node(), r, &[checkpoint(&new, 2, head)], &keys, &[], &[])), ["linked_by_current_key"; 2]);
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
        names(&judge_with(&node(), r, &[], &keys(current), points, &[]))[..2].to_vec()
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
            let j = judge_with(&node(), r.clone(), &[], &keys(true), &[on_top], &[]);
            assert_eq!(names(&j), [basis, basis, "current_key"], "a point of record {whose}, seen {} ms from the theft", ms as i64 - T as i64);
        }
    }
    // Two points, one from before the theft and one after it: the early one counts.
    let both = [point(&r[1], &k, T - THEFT_MARGIN_MS), point(&r[2], &new, T + 6)];
    assert_eq!(names(&judge_with(&node(), r, &[], &keys(true), &both, &[])), ["seen_here", "seen_here", "current_key"]);
    // A point reaches down through the links, never up.
    assert_eq!(judged(&[point(&before[0], &k, T - 3_000_000)], false), ["seen_here", "key_stolen"]);
    // After the stated time nothing counts, not even linked under the new key; what is before it does.
    let mut r = chain(None, &[(&k, T - 1), (&k, T + 1)]);
    r.extend(chain(end(&r), &[(&new, T + 2)]));
    assert_eq!(names(&judge_with(&node(), r, &[], &keys(true), &[], &[])), ["own_word", "after_key_ended", "current_key"]);
}

/// A retired key is the node's own: up to its end it counts as any past key does.
#[test]
fn a_retired_keys_record_counts_up_to_its_end() {
    let (old, new) = (key(1), key(2));
    let keys = signers(vec![new.signer(2, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Retired, Some(KeyEnd::retired(at(T))))]);
    let j = judge_with(&node(), chain(None, &[(&old, T), (&old, T + 1), (&new, T + 2)]), &[], &keys, &[], &[]);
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
    assert_eq!(names(&judge_with(&node(), other, &[], &keys(), &[], &[])), ["not_linked", "not_linked", "current_key"]);
    let mut planted = r.clone();
    planted[1] = chain(end(&r[..1]), &[(&stranger, T + 1)]).remove(0);
    assert_eq!(names(&judge_with(&node(), planted, &[], &keys(), &[], &[])), ["not_linked", "not_signed", "current_key"]);
    assert_eq!(names(&judge_with(&NodeId::new("127.0.0.1", 7101).unwrap(), r, &[], &keys(), &[], &[])), ["not_signed"; 3]);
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
    let j = judge_with(&node(), [r, between, vec![link]].concat(), &[], &keys, &[], &[]);
    assert_eq!(names(&j), ["linked_by_current_key", "linked_by_current_key", "not_linked", "current_key"]);
    assert_eq!(j.tips.iter().map(|t| t.seq).collect::<Vec<_>>(), [3]);
}

/// A record under a key whose certificate this node cannot check is neither forged nor unsigned, and says so. It carries nothing.
#[test]
fn a_record_this_node_cannot_check_has_a_name_of_its_own() {
    let (earlier, new, stranger) = (key(1), key(2), key(3));
    let mut keys = signers(vec![new.signer(2, AuditKeyState::Current, None)]);
    keys.unchecked.push(PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &earlier.raw()).unwrap());
    let j = judge_with(&node(), chain(None, &[(&earlier, T), (&stranger, T + 1), (&new, T + 2)]), &[], &keys, &[], &[]);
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
    let j = judge_with(&node(), forked, &[], &keys, &[point(&honest[1], &k, T + 3)], &[]);
    assert_eq!((j.conflict, names(&j)), (Some(1), vec!["current_key", "two_branches", "two_branches"]));
    assert!(judge_with(&node(), honest.clone(), &[], &keys, &[point(&honest[1], &k, T + 3)], &[]).conflict.is_none());
}

pub(crate) fn look_with(h: &AuditHistory, records: &[SignedAuditRecord], keys: &Signers, now: u64) -> Judged {
    let chains = h.lock().chains.get(&node()).cloned().unwrap_or_default();
    let j = judge_with(&node(), records.to_vec(), &[], keys, &chains, &[]);
    let held = records.iter().flat_map(|r| [r.record.content_hash(), r.record.prev_hash]).collect();
    h.remember(&node(), &j, keys, &held, now, &|_| true);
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
    assert_eq!(h.troubles(), (0, 1), "an operator is told");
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
    for i in 1..=6 {
        assert_eq!(kept(&h), both);
        look_with(&h, &r[1..], &keys(), T + i * 1_200_000);
    }
    assert_eq!(kept(&h), [new.raw()], "the old key's record is gone, and stayed away");
}

/// The journal gives back what was seen, across a restart and a compaction.
#[tokio::test]
async fn what_was_seen_survives_a_restart() {
    let path = fresh("hist-restart").0.join("history.journal");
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

pub(crate) fn config(dir: &std::path::Path, port: u16, persisted: bool) -> crate::GossipConfig {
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

pub(crate) async fn started(dir: &std::path::Path, port: u16, persisted: bool) -> crate::GossipAgent {
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config(dir, port, persisted));
    a.start().await.unwrap();
    a
}

pub(crate) fn fresh(tag: &str) -> (std::path::PathBuf, u16) {
    let port = crate::test_util::alloc_port();
    let dir = std::env::temp_dir().join(format!("myc-audit-standing-{tag}-{port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    (dir, port)
}

pub(crate) fn seal(a: &crate::GossipAgent, target: &str) {
    let _ = a.audit(AuditAction::Write, "p", target, AuditOutcome::Success, None).unwrap();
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

pub(crate) async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..800 {
        if ok() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{what}");
}

pub(crate) async fn joined(dir: &std::path::Path, port: u16, persisted: bool, peer: u16) -> crate::GossipAgent {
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

pub(crate) fn read_as(n: &crate::GossipAgent, id: &NodeId) -> Vec<(String, &'static str)> {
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
            let peer = joined(&dir, peer_port, true, port).await;
            let a = joined(&dir, port, persisted, peer_port).await;
            until("nothing waits", || a.task_ctx.audit_chain.lock().unwrap().waiting.is_none()).await;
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

// ── What a look costs, and what it keeps ────────────────────────────────────────────────────

/// Histories whose records are gone take no place from one that is here, however many there were; and two that stand are said.
#[test]
fn past_histories_take_no_place_from_a_present_one() {
    let (k, h) = (key(1), AuditHistory::default());
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let of = |i: u8, ms: u64| chain(Some((1_000 * i as u64, [i; 32])), &[(&k, ms)]);
    for i in 1..=MAX_CHAINS as u8 {
        look_with(&h, &of(i, T), &keys(), T + i as u64);
    }
    let now = of(200, T + 9);
    look_with(&h, &now, &keys(), T + 100);
    assert_eq!(h.troubles(), (0, 0));
    assert!(h.lock().chains[&node()].iter().any(|c| c.points.iter().any(|p| p.hash == now[0].record.content_hash())), "the one that is here is remembered");
    // The same place, another record.
    look_with(&h, &of(200, T + 10), &keys(), T + 200);
    assert_eq!(h.troubles().0, 1);
}

/// A certificate is what shows whose records a key signed. It stays while the records are away for some looks, and for good while no CA this node trusts vouches
/// for it: nobody could show it again.
#[test]
fn a_certificate_outlasts_its_records_being_away() {
    const LOOK: u64 = 600_000;
    let (old, new) = (key(1), key(2));
    let keys = || signers(vec![new.signer(3, AuditKeyState::Current, None), old.signer(1, AuditKeyState::Past, None)]);
    let r = chain(None, &[(&old, T), (&old, T + 1), (&new, T + 2)]);
    let look = |h: &AuditHistory, r: &[SignedAuditRecord], i: u64, trusted: bool| {
        let j = judge_with(&node(), r.to_vec(), &[], &keys(), &[], &[]);
        h.remember(&node(), &j, &keys(), &HashSet::new(), T + i * LOOK, &|_| trusted);
        h.lock().certificates[&node()].len()
    };
    let h = AuditHistory::default();
    assert_eq!(look(&h, &r, 0, true), 2);
    assert_eq!((1..=6).map(|i| look(&h, &r[2..], i, true)).collect::<Vec<_>>(), [2; 6], "for an hour");
    assert_eq!((look(&h, &r, 7, true), look(&h, &r[2..], 8, true)), (2, 2), "back, and counted anew");
    assert_eq!((9..=14).map(|i| look(&h, &r[2..], i, true)).collect::<Vec<_>>(), [2, 2, 2, 2, 2, 1], "then it goes");
    let h = AuditHistory::default();
    look(&h, &r, 0, true);
    assert_eq!((1..=500).map(|i| look(&h, &r[2..], i, false)).min(), Some(2), "its CA is not trusted any more");
}

/// A journal that takes nothing costs no more with time: what waits for it is the newest of each.
#[tokio::test]
async fn what_waits_for_the_journal_does_not_grow() {
    let (k, h) = (key(1), AuditHistory::default());
    let keys = || signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let path = fresh("hist-full").0.join("history.journal");
    let fault = Arc::new(std::sync::atomic::AtomicBool::new(true));
    h.lock().journal = Some(crate::agent::journal::Journal::open_with_fault(&path, STREAM, Arc::clone(&fault)).unwrap());
    let mut most = 0;
    for i in 1..=300u64 {
        look_with(&h, &chain(None, &[(&k, T + i)]), &keys(), T + i * 600_000);
        h.made_checkpoint(OwnCheckpoint { seq: i, prev_hash: [1; 32], key: k.raw() });
        h.write().await;
        most = most.max(h.lock().unwritten.len());
    }
    // One that comes while the journal is refusing an older one is not lost for it.
    fault.store(true, std::sync::atomic::Ordering::SeqCst);
    look_with(&h, &chain(None, &[(&k, T + 301)]), &keys(), T + 301 * 600_000);
    tokio::join!(h.write(), async { look_with(&h, &chain(None, &[(&k, T + 302)]), &keys(), T + 302 * 600_000); });
    let newest = h.lock().unwritten.get(&What::Points(node())).cloned();
    let (version, chains) = { let inner = h.lock(); (inner.version, inner.chains[&node()].clone()) };
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    assert!(most <= MAX_POINTS + 2, "{most} entries wait");
    assert!(matches!(newest, Some(Entry::Points { version: v, chains: c, .. }) if v == version && c == chains), "and the newest is among them");
}

/// A look checks what is new, or was changed, and no more: a record's own bytes, or its signature alone. What nobody signed is remembered too, until a
/// certificate comes that may explain it.
#[test]
fn a_record_is_checked_once_until_it_or_the_keys_change() {
    let (k, stranger, later) = (key(1), key(3), key(4));
    let mut r = chain(None, &[(&k, T), (&k, T + 1), (&k, T + 2)]);
    let junk = chain(end(&r), &[(&stranger, T + 3)]);
    r.extend(junk);
    let mut known: Option<Arc<Checked>> = None;
    let mut look = |r: &[SignedAuditRecord], keys: Vec<Signer>| {
        CHECKED.set(0);
        let s = Signers { known: known.take(), ..signers(keys) };
        let mut j = judge_with(&node(), r.to_vec(), &[], &s, &[], &[]);
        known = Some(Arc::new(std::mem::take(&mut j.checked)));
        (CHECKED.get(), names(&j))
    };
    let one = || vec![k.signer(1, AuditKeyState::Current, None)];
    let good = vec!["current_key", "current_key", "current_key", "not_signed"];
    assert_eq!(look(&r, one()), (4, good.clone()));
    assert_eq!(look(&r, one()), (0, good.clone()));
    // A signature that was put in the place of the right one, and a record changed: each is seen, and the others are not checked again.
    let mut touched = r.clone();
    touched[0].sig = r[1].sig.clone();
    assert_eq!(look(&touched, one()), (1, vec!["not_signed", "current_key", "current_key", "not_signed"]));
    let mut touched = r.clone();
    touched[2].record.target = "other".into();
    assert_eq!(look(&touched, one()).1[2], "not_signed");
    assert_eq!(look(&r, one()), (1, good));
    // A key more: only what nobody had signed is asked about again. The first key is no longer at the place it had.
    let two = vec![later.signer(9, AuditKeyState::Current, None), stranger.signer(3, AuditKeyState::Past, None), k.signer(1, AuditKeyState::Past, None)];
    assert_eq!(look(&r, two), (1, vec!["not_linked"; 4]));
}

/// **On a node: a stream in which nothing has changed is not judged again**, and each change is seen: a record more, one replaced by a member, a key ended.
/// Reading it over the API checks nothing a look has checked.
#[tokio::test]
async fn a_look_judges_what_has_changed_alone() {
    let (dir, port) = fresh("changed-alone");
    let a = started(&dir, port, false).await;
    let (id, ctx) = (a.node_id().clone(), Arc::clone(&a.task_ctx));
    for i in 0..5 {
        seal(&a, &format!("t/{i}"));
    }
    let look = || {
        CHECKED.set(0);
        let had = ctx.audit_history.checked.pin().get(&id).cloned();
        look_at(&ctx, &id, &crate::agent::audit::StreamRows::of(&ctx, &id));
        let has = ctx.audit_history.checked.pin().get(&id).cloned().unwrap();
        (CHECKED.get(), had.is_none_or(|had| !Arc::ptr_eq(&had, &has)))
    };
    // The second is made with what the first remembered, the third with nothing new.
    let first = [look(), look(), look()];
    CHECKED.set(0);
    let read = (a.audit_verify(&id).map(|t| t.current_key), a.audit_segments(&id).linked.len(), a.audit_history(&id).len(), CHECKED.get());
    seal(&a, "t/5");
    let grown = [look(), look(), look()];
    let other = a.audit_stream(&id)[1].encode();
    assert!(a.kv().set(crate::audit_key(&id, 3), other));
    let replaced = look();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(first, [(5, true), (0, true), (0, false)]);
    assert_eq!(read, (Ok(5), 5, 5, 0));
    assert_eq!(grown, [(1, true), (0, true), (0, false)]);
    assert!(replaced.1, "a record that was replaced is looked at");
}

/// **The key is the one of the moment the seq is taken.** A seal waits for the chain while the node's key is changed under it: its record is under the new key, for it
/// stands above whatever the old one signed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seal_that_waited_through_a_change_of_keys_signs_with_the_new_one() {
    let (dir, port) = fresh("key-in-lock");
    let a = Arc::new(started(&dir, port, false).await);
    let (id, tls) = (a.node_id().clone(), a.task_ctx.tls.get().unwrap());
    let old = tls.verifying_key_bytes();
    let material = tls.rotation_after(a.task_ctx.config.tls.as_ref().unwrap(), &id, 0).unwrap();
    let sealing = {
        let held = a.task_ctx.audit_chain.lock().unwrap();
        let (b, (tx, begun)) = (Arc::clone(&a), std::sync::mpsc::channel());
        let sealing = std::thread::spawn(move || {
            let event = crate::agent::audit_start::Event { hlc: b.task_ctx.hlc.tick(), principal: "p".into(), action: AuditAction::Write, target: "waited".into(), outcome: AuditOutcome::Success, detail: None };
            tx.send(()).unwrap();
            // Past the question whether records wait, which takes the same lock and would hide what is asked here.
            crate::agent::audit::seal_now(&b.task_ctx, event).unwrap();
        });
        begun.recv().unwrap();
        // Time to come to the lock, where a seal that had read its key already would stand with the old one.
        std::thread::sleep(std::time::Duration::from_millis(300));
        tls.activate(material).unwrap();
        drop(held);
        sealing
    };
    sealing.join().unwrap();
    let (new, record) = (tls.verifying_key_bytes(), a.audit_stream(&id).pop().unwrap());
    let by = super::signers(&a.task_ctx, &id).of_record(&record).map(|s| s.key);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(new != old && by == Some(new), "signed by {:?}, the new key is {:?}", by.map(|k| k[0]), new[0]);
}

/// A reading for the gateway before the first look leaves what it checked, and the look checks none of it again; one stream is read at a time.
#[tokio::test]
async fn what_a_caller_had_checked_is_not_checked_again() {
    let (dir, port) = fresh("read-first");
    let a = started(&dir, port, false).await;
    for i in 0..5 {
        seal(&a, &format!("t/{i}"));
    }
    let id = a.node_id().clone();
    CHECKED.set(0);
    let mut checked = vec![];
    for _ in 0..2 {
        assert!(a.audit_verify(&id).is_ok());
        checked.push(CHECKED.replace(0));
    }
    look(&a.task_ctx);
    checked.push(CHECKED.replace(0));
    let judged = a.task_ctx.audit_history.lock().chains.contains_key(&id);
    // A name without a stream leaves nothing behind.
    let nobody = NodeId::new("10.9.9.9", 9).unwrap();
    let _ = a.audit_verify(&nobody);
    let kept = a.task_ctx.audit_history.checked.pin().contains_key(&nobody);
    let turn = a.task_ctx.audit_history.turn().await;
    let second = tokio::time::timeout(std::time::Duration::from_millis(50), a.task_ctx.audit_history.turn()).await;
    drop(turn);
    let third = a.task_ctx.audit_history.turn().await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((checked, judged, kept), (vec![5, 0, 0], true, false));
    assert!(second.is_err() && third.is_some());
}

/// **All streams taken at once are each as it reads alone**: its records, its checkpoints and its certificates, of an older key too.
#[tokio::test]
async fn streams_taken_at_once_are_each_as_read_alone() {
    let (dir, port) = fresh("at-once");
    let a = started(&dir, port, false).await;
    seal(&a, "one");
    a.rotate_identity(std::time::Duration::from_millis(20)).await.unwrap();
    seal(&a, "two");
    a.audit_checkpoint().unwrap();
    let (other, k, fleet) = (NodeId::new("10.0.0.1", 7_000).unwrap(), key(5), a.fleet_id().unwrap());
    let cert = crate::agent::revocation_tests::record_of(&dir.join("certs"), &other, &k.0, 1_717_200_000_000, 2099);
    assert!(a.kv().set(crate::agent::revocation::cert_record_key(&other, &k.raw()), cert));
    assert!(a.kv().set(crate::audit_key(&other, 0), by_thief(&other, fleet, &k.0, 0, T, [0; 32], "theirs").encode()));
    crate::agent::revocation::refresh_through_for_test(&a.task_ctx);
    let all = crate::agent::audit::StreamRows::of_all(&a.task_ctx);
    let set = |rows: &crate::agent::audit::StreamRows| rows.certificates.iter().cloned().collect::<HashSet<_>>();
    let alone = |id: &NodeId| crate::agent::audit::StreamRows::of(&a.task_ctx, id);
    let same = all.values().map(|(id, rows)| {
        let one = alone(id);
        (rows.records == one.records, rows.checkpoints == one.checkpoints, set(rows) == set(&one))
    }).collect::<Vec<_>>();
    let (id, own) = (a.node_id().clone(), &all[&a.node_id().to_string()].1);
    let sizes = (own.records.len(), own.checkpoints.len(), own.certificates.len() >= 2, !all[&other.to_string()].1.certificates.is_empty());
    let verified = crate::agent::audit::judge_rows(&a.task_ctx, &id, own).verify().is_ok();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(same, [(true, true, true); 2]);
    assert_eq!((sizes, verified), ((3, 1, true, true), true), "two records and the rotation's");
}

/// **What holds when a member takes the newest records away.** What is left verifies. A node that saw them says how far the log went; one that did not says nothing. The
/// next record the owner seals links to what is gone, and then it shows to everybody. What the owner pruned to its checkpoint is no such lack.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn newest_records_taken_away_show_to_who_saw_them_and_with_the_next_record() {
    let (dir, port) = fresh("cut-tail");
    let (pp, sp) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
    let saw = joined(&dir, pp, true, port).await;
    let a = joined(&dir, port, true, pp).await;
    let stranger = joined(&dir, sp, true, pp).await;
    let id = a.node_id().clone();
    // A node looks at every stream by itself a few seconds after its start, and then after ten minutes: a stranger that did so while the four stood would have seen them.
    until("the looks of the start are over", || [&saw, &stranger].iter().all(|n| n.task_ctx.audit_history.has_looked())).await;
    for i in 0..4 {
        seal(&a, &format!("t/{i}"));
    }
    until("both have the log", || [&saw, &stranger].iter().all(|n| n.audit_stream(&id).len() == 4)).await;
    look_at(&saw.task_ctx, &id, &crate::agent::audit::StreamRows::of(&saw.task_ctx, &id));
    for seq in [2, 3] {
        assert!(saw.kv().delete(crate::audit_key(&id, seq)));
    }
    until("they are gone everywhere", || [&saw, &stranger, &a].iter().all(|n| n.audit_stream(&id).len() == 2)).await;
    let says = |n: &crate::GossipAgent| n.audit_verify(&id).map(|t| (t.current_key, t.seen_beyond));
    let cut = (says(&saw), says(&stranger));
    seal(&a, "next");
    until("the next record is there", || [&saw, &stranger].iter().all(|n| n.audit_stream(&id).len() == 3)).await;
    let next = (says(&saw), says(&stranger));
    for n in [&a, &saw, &stranger] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(cut, (Ok((2, Some(3))), Ok((2, None))));
    assert!(next.0.is_err() && next.1.is_err(), "{next:?}");
    // Pruned by the owner to its checkpoint: nothing is missing.
    let (k, h) = (key(1), AuditHistory::default());
    let keys = signers(vec![k.signer(1, AuditKeyState::Current, None)]);
    let r = chain(None, &[(&k, T), (&k, T + 1)]);
    look_with(&h, &r, &keys, T + 9);
    let chains = h.lock().chains[&node()].clone();
    let (seq, hash) = end(&r).unwrap();
    let beyond = |cps: &[SignedAuditCheckpoint]| judge_with(&node(), vec![], cps, &keys, &chains, &[]).seen_beyond;
    assert_eq!((beyond(&[]), beyond(&[checkpoint(&k, seq + 1, hash)])), (Some(1), None));
}

/// **Two looks at once write a note once.** The two that did it twice: the look that a rotation or a checkpoint wakes, and another that had begun before that one had written. Here
/// both have seen that a note is due, and then that one has to be said again; the one that ends second writes nothing, nor does one that began while the first was writing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_looks_at_once_write_a_note_once() {
    use crate::agent::audit_witness::tests::{aged, notes_in, three};
    let ([a, b, c], dir) = three("two-looks").await;
    until("the first looks", || [&a, &b, &c].iter().all(|n| n.task_ctx.audit_history.has_looked())).await;
    aged(&a, 7).await;
    until("the record is there", || b.audit_stream(a.node_id()).len() == 1).await;
    let ctx = &b.task_ctx;
    let begun = || {
        let mut round = Round::begin(ctx);
        for (node, rows) in crate::agent::audit::StreamRows::of_all(ctx).into_values() {
            let looked = look_at(ctx, &node, &rows);
            round.take(ctx, &node, &looked);
        }
        round
    };
    let (one, other) = (begun(), begun());
    one.end(ctx);
    other.end(ctx);
    let due = notes_in(&b);
    let looks = || ctx.audit_history.looks.load(std::sync::atomic::Ordering::SeqCst);
    // The rotation wakes the node's own look, which says the note again; this one had begun before it.
    let over = looks();
    b.rotate_identity(std::time::Duration::from_millis(50)).await.unwrap();
    let late = begun();
    until("its own look after the rotation", || looks() > over).await;
    late.end(ctx);
    look(ctx);
    let again = notes_in(&b);
    // One that begins while another writes.
    ctx.audit_history.rounds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let meanwhile = begun();
    let over = looks();
    meanwhile.end(ctx);
    let wrote = looks() > over;
    ctx.audit_history.rounds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    look(ctx);
    let goes_on = looks() > over;
    for n in [a, b, c] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((due, again), (1, 2), "one when it was due, and that one again under the new key");
    assert!(!wrote && goes_on, "the next look writes again");
}

/// A note dated further ahead than clocks may differ does not count yet, and counts when its time has come.
#[test]
fn a_note_dated_ahead_waits_for_its_time() {
    let now = mycelium_core::sim_seam::wall_now_ms();
    let note = |at_ms| (node(), WitnessNote { witness: NodeId::new("10.0.0.1", 1).unwrap(), seq: 0, content_hash: [1; 32], at_ms, note_seq: 0, key: [1; 32] });
    // What is said again is so once, until the key changes or the log begins elsewhere.
    let (h, one) = (AuditHistory::default(), NodeId::new("10.0.0.1", 1).unwrap());
    let still = |since| h.to_say_again(since, &(one.clone(), 7, [7; 32]));
    let first = ([1; 32], Some(0));
    assert!(still(first) && still(first), "asking does not say it");
    h.has_said_again((one.clone(), 7, [7; 32]));
    assert!(!still(first) && still(([2; 32], Some(0))) && still(([2; 32], Some(4))));
    let looked = Looked { said: Arc::new(vec![note(now - 1), note(now + THEFT_MARGIN_MS / 2), note(now + 2 * THEFT_MARGIN_MS)]), ..Default::default() };
    assert_eq!(timely(&looked).len(), 2);
}

/// A stop in a look keeps what was looked at, and what this node itself sealed is written first.
#[tokio::test]
async fn a_stop_in_a_look_loses_only_what_was_not_looked_at() {
    let (dir, port) = fresh("stop-look");
    let a = started(&dir, port, true).await;
    let id = a.node_id().clone();
    seal(&a, "one");
    let ctx = Arc::clone(&a.task_ctx);
    let (_tx, stopped) = tokio::sync::watch::channel(true);
    look_and_write(&ctx, &stopped, false).await.unwrap();
    let state = || { let inner = ctx.audit_history.lock(); (inner.sealed, inner.chains.len(), inner.unwritten.len()) };
    let between = state();
    look_and_write(&ctx, &stopped, true).await.unwrap();
    let after = state();
    // A node that stops notes nothing more; one that goes on does.
    let (_tx, runs) = tokio::sync::watch::channel(false);
    let at_the_stop = ctx.audit_history.has_looked();
    look_and_write(&ctx, &runs, false).await.unwrap();
    let noted = (at_the_stop, ctx.audit_history.has_looked());
    // What others say of a stream is part of what a look at it is made from.
    let print = |notes: &[WitnessNote]| print_of(&ctx, &crate::agent::audit::StreamRows::of(&ctx, &id), &signers_by(&ctx, &id, &[]), &[], notes);
    let note = WitnessNote { witness: NodeId::new("10.0.0.1", 1).unwrap(), seq: 0, content_hash: [1; 32], at_ms: 1, note_seq: 0, key: [1; 32] };
    let prints = (print(&[]), print(&[note]));
    let head = a.audit_stream(&id).last().map(|r| (r.record.seq, r.record.content_hash()));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(between, (head, 0, 0), "its own last record is on disk, and no stream was looked at");
    assert_eq!(after, (head, 1, 0), "the last look comes to it");
    assert_eq!(noted, (false, true));
    assert_ne!(prints.0, prints.1);
}

/// What a look costs with 100 streams of 10,000 records:
/// `CARGO_PROFILE_TEST_OPT_LEVEL=2 cargo test --lib --features compliance,a2a -- --ignored --nocapture what_a_look_costs`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a measurement, not a check"]
async fn what_a_look_costs() {
    let env = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let put_and_judged = |a: &crate::GossipAgent, key: String, value: Vec<u8>| {
        assert!(a.kv().set(key, value));
        crate::agent::revocation::refresh_through_for_test(&a.task_ctx);
    };
    let (streams, each) = (env("LOOK_STREAMS", 100), env("LOOK_RECORDS", 10_000));
    let (dir, port) = fresh("cost");
    let mut cfg = config(&dir, port, true);
    cfg.max_store_entries = 0;
    let a = crate::GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.start().await.unwrap();
    let (fleet, ctx) = (a.fleet_id().unwrap(), Arc::clone(&a.task_ctx));
    let put = |key: String, value: bytes::Bytes| {
        let u = mycelium_core::framing::make_gossip_update(&ctx.node_id, 1, Arc::from(key.as_str()), value, false, &ctx.hlc);
        crate::store::apply_and_notify(&ctx.kv_state, &u);
    };
    let mut ends = Vec::new();
    let bytes = std::cell::Cell::new(0);
    let mut grow = |of: std::ops::Range<u64>, from: u64, to: u64| {
        for s in of {
            let id = NodeId::new("10.0.0.1", 1_000 + s as u16).unwrap();
            let k = ed25519_dalek::SigningKey::from_bytes(&[s as u8 + 1; 32]);
            if from == 0 {
                let cert = crate::agent::revocation_tests::record_of(&dir.join("certs"), &id, &k, 1_717_200_000_000, 2099);
                put_and_judged(&a, crate::agent::revocation::cert_record_key(&id, &k.verifying_key().to_bytes()), cert);
                ends.push([0; 32]);
            }
            for seq in from..to {
                let r = AuditRecord { node_id: id.clone(), seq, hlc: at(T + seq), principal: "10.0.0.3:8080".into(), action: AuditAction::Invoke, target: "orders/place".into(), outcome: AuditOutcome::Success, detail: Some("{\"duration_ms\":12}".into()), prev_hash: ends[s as usize] };
                ends[s as usize] = r.content_hash();
                let b = SignedAuditRecord::sign(r, fleet, &k).unwrap().encode();
                bytes.set(bytes.get() + b.len());
                put(crate::audit_key(&id, seq), b);
            }
        }
    };
    grow(0..streams, 0, each);
    let (_tx, go) = tokio::sync::watch::channel(false);
    let time = async |what: &str| {
        let from = std::time::Instant::now();
        look_and_write(&ctx, &go, false).await.unwrap();
        println!("LOOK {streams} streams of {each}: {what} {:?}", from.elapsed());
    };
    println!("LOOK held {} B of records", bytes.get());
    time("the first").await;
    let points = ctx.audit_history.lock().chains.values().filter(|c| !c.is_empty()).count();
    assert!(points as u64 >= streams, "{points} streams are remembered");
    time("the second").await;
    time("one with nothing new").await;
    grow(0..streams, each, each + 10);
    time("one with ten new records in each").await;
    time("the one after it").await;
    grow(0..1, each + 10, each + 11);
    time("one with one new record in one").await;
    let one = NodeId::new("10.0.0.1", 1_000).unwrap();
    let from = std::time::Instant::now();
    let verified = a.audit_verify(&one).is_ok();
    println!("LOOK audit_verify of one stream {:?}", from.elapsed());
    assert!(verified);
    let from = std::time::Instant::now();
    let all = crate::agent::audit::StreamRows::of_all(&ctx).into_values().filter(|(n, rows)| crate::agent::audit::judge_rows(&ctx, n, rows).verify().is_ok()).count();
    println!("LOOK every stream judged, as for GET /gateway/audit, {:?}", from.elapsed());
    assert_eq!(all as u64, streams);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
