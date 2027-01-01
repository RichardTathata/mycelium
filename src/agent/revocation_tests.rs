//! **A revocation proves itself, counts for good, and says from when**: the record's own checks, what a node remembers of it,
//! and who writes one, by itself or because a person says so.
use super::revocation::{self, REVOCATION_PREFIX};
#[cfg(all(feature = "gateway", feature = "compliance"))]
use serde_json::json;
use super::*;
use crate::test_util::{alloc_port, endorsed, revocation_by, secret_pair};
use ed25519_dalek::SigningKey;
use mycelium_core::hlc::{pack, physical_ms};
use mycelium_core::sig::FleetId;
use std::path::{Path, PathBuf};

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-revoke-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One CA for the tests that need no node, and its fleet.
fn shared_ca() -> &'static (PathBuf, FleetId) {
    static CA: std::sync::OnceLock<(PathBuf, FleetId)> = std::sync::OnceLock::new();
    CA.get_or_init(|| {
        let dir = fresh("shared-ca");
        crate::mint_ca(&dir).unwrap();
        let fleet = fleet_of(&dir);
        (dir, fleet)
    })
}

fn fleet_of(ca: &Path) -> FleetId {
    use rustls::pki_types::pem::PemObject;
    crate::fleet_profile(&rustls::pki_types::CertificateDer::from_pem_file(ca.join("ca-cert.pem")).unwrap()).unwrap().fleet
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(sk: &SigningKey) -> [u8; 32] {
    sk.verifying_key().to_bytes()
}

/// The certificate record this CA makes for `sk` as `node`, first certified and issued at `issued`, good until `until` (year).
pub(crate) fn record_of(ca: &Path, node: &NodeId, sk: &SigningKey, issued: u64, until: i32) -> Vec<u8> {
    record_with(ca, node, sk, issued, until, vec![])
}

/// [`record_of`], with extensions its owner asked for.
fn record_with(ca: &Path, node: &NodeId, sk: &SigningKey, issued: u64, until: i32, more: Vec<rcgen::CustomExtension>) -> Vec<u8> {
    use ed25519_dalek::pkcs8::EncodePrivateKey;
    let kp = rcgen::KeyPair::try_from(sk.to_pkcs8_der().unwrap().as_bytes()).unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    p.subject_alt_names = vec![
        rcgen::SanType::IpAddress(node.to_socket_addr().ip()),
        rcgen::SanType::URI(rcgen::string::Ia5String::try_from(format!("mycelium://{node}")).unwrap()),
    ];
    p.serial_number = Some(rcgen::SerialNumber::from(issued));
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(until, 1, 1);
    p.custom_extensions = [vec![crate::test_util::first_issue(issued)], more].concat();
    endorsed(ca, p.signed_by(&kp, &crate::test_util::fleet_issuer(ca)).unwrap().der())
}

/// 1 June 2024, ms.
const T: u64 = 1_717_200_000_000;

/// A genuine record in the shared CA's fleet: `node`'s key `old` ended by its key 200.
pub(super) fn record(node: &NodeId, old: u8, kind: RevocationKind, cut_off: u64) -> SignedRevocation {
    let (ca, fleet) = shared_ca();
    let (by, of) = (record_of(ca, node, &key(200), T + 1_000_000, 2099), record_of(ca, node, &key(old), T + u64::from(old), 2099));
    let (_, bytes) = revocation_by(node, *fleet, (&secret_pair(&key(200)), &by), (public(&key(old)), &of), kind, cut_off);
    SignedRevocation::decode(&bytes).unwrap()
}

fn config(port: u16, certs: &Path, bootstrap: Vec<NodeId>) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = bootstrap;
    cfg.health_check_interval_secs = 60;
    cfg.reconnect_backoff_secs = 1;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = certs.to_path_buf();
    cfg.tls = Some(tls);
    cfg
}

fn persisted(dir: PathBuf) -> crate::config::PersistenceConfig {
    let mut p = crate::config::PersistenceConfig::new(dir);
    p.sync_mode = crate::config::SyncMode::Flush;
    p
}

async fn started(cfg: GossipConfig) -> (NodeId, GossipAgent) {
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let a = GossipAgent::new(id.clone(), cfg);
    a.start().await.unwrap();
    (id, a)
}

async fn within(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let t = std::time::Instant::now();
    while !f() {
        if t.elapsed() > std::time::Duration::from_secs(secs) {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    true
}

fn put(a: &GossipAgent, (path, value): (String, Vec<u8>)) {
    let _ = mycelium_core::ops::kv_set(&a.task_ctx, path.into(), value.into());
    revocation::refresh_through_for_test(&a.task_ctx);
}

fn end_of(a: &GossipAgent, node: &NodeId, sk: &SigningKey) -> Option<mycelium_core::removal::KeyEnd> {
    a.task_ctx.key_standing.end_of(node, &public(sk))
}

/// Every part of a record is held against the others before a signature is looked at, and changing any byte that is signed
/// breaks it.
#[test]
fn a_record_whose_parts_do_not_fit_is_not_read() {
    use RevocationRefused as R;
    let node: NodeId = "127.0.0.1:9000".parse().unwrap();
    let other: NodeId = "127.0.0.1:9001".parse().unwrap();
    let (ca, fleet) = shared_ca();
    let good = record(&node, 1, RevocationKind::Stolen, 7);
    assert_eq!(SignedRevocation::decode(&good.encode()), Ok(good.clone()));
    assert!(good.verify_signature(*fleet));
    let refused = |change: &dyn Fn(&mut SignedRevocation)| {
        let mut r = good.clone();
        change(&mut r);
        SignedRevocation::decode(&r.encode()).err()
    };
    let of_other = record_of(ca, &other, &key(1), T, 2099);
    assert_eq!(refused(&|r| r.revoked_record.clear()), Some(R::Certificates), "without the revoked key's certificate");
    assert_eq!(refused(&|r| r.revoker_record.clear()), Some(R::Certificates));
    assert_eq!(refused(&|r| std::mem::swap(&mut r.revoked_record, &mut r.revoker_record)), Some(R::Certificates));
    assert_eq!(refused(&|r| r.revocation.revoked_key = public(&key(2))), Some(R::Certificates), "another key than the certificate's");
    assert_eq!(refused(&|r| {
        r.revoked_record = of_other.clone();
        r.revocation.revoked_certificate = mycelium_core::tls::sha256(&of_other);
    }), Some(R::Certificates), "a certificate of that key for another node");
    assert_eq!(refused(&|r| {
        r.revoked_record = r.revoker_record.clone();
        r.revocation.revoked_certificate = r.revocation.revoker_certificate;
        r.revocation.revoked_key = public(&key(200));
    }), Some(R::Itself));
    assert_eq!(refused(&|r| r.revocation.cut_off = r.revocation.stamp + 1), Some(R::CutOff));
    assert_eq!(refused(&|r| r.revocation.reason = Some("x".repeat(MAX_REVOCATION_REASON + 1))), Some(R::Malformed));
    let mut longer = good.encode().to_vec();
    longer.push(0);
    assert_eq!(SignedRevocation::decode(&longer), Err(R::Malformed), "bytes after the record");
    assert_eq!(SignedRevocation::decode(&vec![0; 40_000]), Err(R::TooLong));
    // Read, and signed by nobody: each signed field, and another fleet.
    let changed: [&dyn Fn(&mut Revocation); 4] = [&|r| r.cut_off = 6, &|r| r.stamp = 8, &|r| r.kind = RevocationKind::Retired, &|r| r.reason = Some("x".into())];
    for change in changed {
        let mut r = good.clone();
        change(&mut r.revocation);
        assert!(!SignedRevocation::decode(&r.encode()).unwrap().verify_signature(*fleet), "a changed field still verifies: {:?}", r.revocation);
    }
    assert!(!good.verify_signature(FleetId::from_bytes([9; 32]).unwrap()), "in another fleet");
}

/// **A revocation counts for as long as anybody could use the key it ends**, and not only while the certificate of the key that
/// signed it runs: this node reads the record for the first time after both certificates have ended.
///
/// Seen failing first with the certificates judged as of now: the record did not count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revocation_counts_after_its_signers_certificate_has_ended() {
    let dir = fresh("ended");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let node = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let fleet = fleet_of(&dir);
    let (old, new) = (key(1), key(2));
    // Both ended at the start of 2025.
    let (of, by) = (record_of(&dir, &node, &old, T, 2025), record_of(&dir, &node, &new, T + 1, 2025));
    put(&a, revocation_by(&node, fleet, (&secret_pair(&new), &by), (public(&old), &of), RevocationKind::Retired, pack(T, 0)));
    let end = end_of(&a, &node, &old);
    let live = a.trusted_identity_keys(&node);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(end.map(|e| e.cut_off), Some(pack(T, 0)), "ENDED: the revocation stopped counting with its signer's certificate");
    assert!(live.is_empty(), "and neither key is good for live use: {live:?}");
}

/// Who may revoke whom, by the two certificates the record carries: each one the CA's, the revoking key's first issued later.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_later_certified_key_of_the_same_node_revokes() {
    let dir = fresh("rank");
    let foreign = fresh("rank-foreign");
    crate::mint_ca(&foreign).unwrap();
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let fleet = fleet_of(&dir);
    let now = mycelium_core::sim_seam::wall_now_ms();
    let mut seen = Vec::new();
    for (case, by_ca, by_at, of_ca, counts) in [
        ("later", &dir, T + 1, &dir, true),
        ("at the same moment", &dir, T, &dir, false),
        ("earlier", &dir, T - 1, &dir, false),
        ("dated ahead of the clock", &dir, now + 86_400_000, &dir, false),
        ("certified by another CA", &foreign, T + 1, &dir, false),
        ("of a key another CA certified", &dir, T + 1, &foreign, false),
    ] {
        let node = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let (of, by) = (record_of(of_ca, &node, &key(1), T, 2099), record_of(by_ca, &node, &key(2), by_at, 2099));
        put(&a, revocation_by(&node, fleet, (&secret_pair(&key(2)), &by), (public(&key(1)), &of), RevocationKind::Stolen, 9));
        // Signed by another pair than the certificate's: never.
        let forged = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let (of, by) = (record_of(of_ca, &forged, &key(1), T, 2099), record_of(by_ca, &forged, &key(2), by_at, 2099));
        let (_, bytes) = revocation_by(&forged, fleet, (&secret_pair(&key(3)), &by), (public(&key(1)), &of), RevocationKind::Stolen, 9);
        let path = SignedRevocation::decode(&bytes).unwrap().path();
        put(&a, (path, bytes));
        seen.push((case, end_of(&a, &node, &key(1)).is_some() == counts, end_of(&a, &forged, &key(1)).is_none()));
    }
    a.shutdown().await;
    for d in [dir, foreign] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(seen.iter().all(|(_, rank, forged)| *rank && *forged), "{seen:?}");
}

/// **The earliest cut-off holds, whatever the order**, at the node and in what it remembers of it after a restart over the same
/// journal with every record gone from the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_earliest_cut_off_holds_in_any_order_and_after_a_restart() {
    let dir = fresh("order");
    let fleet_dir = dir.join("tls");
    let mut ends = Vec::new();
    for round in 0..3 {
        let mut cfg = config(alloc_port(), &fleet_dir, vec![]);
        cfg.persistence = Some(persisted(dir.join(format!("data-{round}"))));
        let (id, a) = started(cfg.clone()).await;
        let node: NodeId = "127.0.0.1:9100".parse().unwrap();
        let fleet = fleet_of(&fleet_dir);
        let of = record_of(&fleet_dir, &node, &key(1), T, 2099);
        let mut records: Vec<(String, Vec<u8>)> = [(2, RevocationKind::Retired, 50), (3, RevocationKind::Stolen, 70), (4, RevocationKind::Stolen, 60), (5, RevocationKind::Retired, 40)]
            .into_iter()
            .map(|(by, kind, cut_off)| {
                let record = record_of(&fleet_dir, &node, &key(by), T + u64::from(by), 2099);
                revocation_by(&node, fleet, (&secret_pair(&key(by)), &record), (public(&key(1)), &of), kind, cut_off)
            })
            .collect();
        match round { 0 => {} 1 => records.reverse(), _ => records.rotate_left(2) }
        let paths: Vec<String> = records.iter().map(|(p, _)| p.clone()).collect();
        for r in records {
            put(&a, r);
        }
        ends.push(end_of(&a, &node, &key(1)));
        for p in paths {
            let _ = a.kv().delete(p);
        }
        a.shutdown().await;
        drop(a);
        let again = GossipAgent::new(id, cfg);
        again.start().await.unwrap();
        revocation::refresh_through_for_test(&again.task_ctx);
        let gone = again.kv().scan_prefix(&format!("{REVOCATION_PREFIX}{node}/")).is_empty();
        ends.push(end_of(&again, &node, &key(1)));
        again.shutdown().await;
        assert!(gone, "setup: the records are gone from the store");
    }
    let _ = std::fs::remove_dir_all(&dir);
    let want = Some(mycelium_core::removal::KeyEnd { cut_off: 40, stolen: Some(60) });
    assert!(ends.iter().all(|e| *e == want), "{ends:?}");
}

/// **No certificate keeps the revocation of its key out of the journal.** Its owner put the journal's own marker into it. The key is called stolen, the record goes from
/// the store, and the node knows it after a restart all the same, and starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_certificate_with_the_journals_marker_in_it_is_revoked_for_good() {
    let dir = fresh("marker");
    let fleet_dir = dir.join("tls");
    let mut cfg = config(alloc_port(), &fleet_dir, vec![]);
    cfg.persistence = Some(persisted(dir.join("data")));
    let (id, a) = started(cfg.clone()).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let marker = super::journal::frame(b"").unwrap()[..8].to_vec();
    let theirs = rcgen::CustomExtension::from_oid_content(&[1, 3, 6, 1, 4, 1, 99_999, 1], marker.clone());
    let of = record_with(&fleet_dir, &node, &key(1), T, 2099, vec![theirs]);
    let by = record_of(&fleet_dir, &node, &key(2), T + 2, 2099);
    let (path, value) = revocation_by(&node, fleet_of(&fleet_dir), (&secret_pair(&key(2)), &by), (public(&key(1)), &of), RevocationKind::Stolen, 60);
    let holds = value.windows(8).any(|w| w == marker);
    put(&a, (path.clone(), value));
    let before = end_of(&a, &node, &key(1));
    let _ = a.kv().delete(path);
    a.shutdown().await;
    drop(a);
    let again = GossipAgent::new(id, cfg);
    let started = again.start().await;
    revocation::refresh_through_for_test(&again.task_ctx);
    let gone = again.kv().scan_prefix(&format!("{REVOCATION_PREFIX}{node}/")).is_empty();
    let after = end_of(&again, &node, &key(1));
    again.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(holds && gone && started.is_ok(), "setup: the record holds the marker ({holds}) and is gone from the store ({gone}); {started:?}");
    let want = Some(mycelium_core::removal::KeyEnd { cut_off: 60, stolen: Some(60) });
    assert_eq!((before, after), (want, want));
}

/// **A node that starts under a new key retires the one it replaced**, with a cut-off no lower than anything that key signed: its
/// last write was stamped by a clock that ran an hour ahead, and the clock is right again at the start.
///
/// Seen failing first, twice: with nothing retired at a start, the old key stayed good at the peer; and with the cut-off taken
/// from the clock, it lay below the node's own last write.
#[cfg(not(feature = "sim"))]
#[tokio::test]
async fn a_start_under_a_new_key_retires_the_old_one_no_earlier_than_its_last_write() {
    let dir = fresh("replaced");
    let certs = dir.join("tls");
    let (ib, b) = started(config(alloc_port(), &certs, vec![])).await;
    let port = alloc_port();
    let mut cfg = config(port, &certs, vec![ib]);
    cfg.persistence = Some(persisted(dir.join("data")));
    let (ia, a) = started(cfg.clone()).await;
    let k0 = a.identity_public_key().unwrap();
    let met = within(20, || b.trusted_identity_keys(&ia).contains(&k0)).await;
    mycelium_core::sim_seam::step_wall_clock_for_test(3_600_000);
    let _ = a.kv().set("last".to_string(), b"v".to_vec());
    mycelium_core::sim_seam::step_wall_clock_for_test(0);
    let last = a.task_ctx.kv_state.store.pin().get("last").unwrap().timestamp;
    a.shutdown().await;
    drop(a);
    // Its key file is gone; the node makes a new one.
    let mut removed = 0;
    for f in std::fs::read_dir(&certs).unwrap().flatten() {
        if f.file_name().to_string_lossy().starts_with(&ia.as_str().replace([':', '.'], "_")) && f.file_name().to_string_lossy().ends_with(".key") {
            std::fs::remove_file(f.path()).unwrap();
            removed += 1;
        }
    }
    let (_, a) = started(cfg.clone()).await;
    let k1 = a.identity_public_key().unwrap();
    let retired = within(20, || b.task_ctx.key_standing.end_of(&ia, &k0).is_some() && b.trusted_identity_keys(&ia).contains(&k1)).await;
    let end = b.task_ctx.key_standing.end_of(&ia, &k0);
    a.shutdown().await;
    drop(a);
    // Once is enough: the next start writes no second record.
    let (_, a) = started(cfg).await;
    let records = a.kv().scan_prefix(&format!("{REVOCATION_PREFIX}{ia}/")).len();
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && removed == 1 && k1 != k0, "setup: {met} {removed}");
    assert!(retired, "REPLACED: the old key is still good at the peer: {end:?}");
    let end = end.unwrap();
    assert!(end.cut_off >= last, "TOO EARLY: retired as of {}, and it signed at {}", physical_ms(end.cut_off), physical_ms(last));
    assert!(end.stolen.is_none() && end.cut_off <= last + pack(1, 0), "a clean stop leaves the stamp itself: {end:?} {last}");
    assert_eq!(records, 1);
}

/// **Without persistence the old certificate comes back from a peer**, and the node retires its key then.
#[tokio::test]
async fn a_node_that_kept_nothing_retires_its_old_key_once_a_peer_shows_it() {
    let dir = fresh("from-peer");
    let (ib, b) = started(config(alloc_port(), &dir, vec![])).await;
    let cfg = config(alloc_port(), &dir, vec![ib]);
    let (ia, a) = started(cfg.clone()).await;
    let k0 = a.identity_public_key().unwrap();
    let met = within(20, || b.trusted_identity_keys(&ia).contains(&k0)).await;
    a.shutdown().await;
    drop(a);
    std::fs::remove_file(dir.join(format!("{}.key", ia.as_str().replace([':', '.'], "_")))).unwrap();
    let (_, a) = started(cfg).await;
    let retired = within(30, || b.task_ctx.key_standing.end_of(&ia, &k0).is_some_and(|e| e.stolen.is_none())).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && retired, "{met} {retired}");
}

/// **What a node remembers of ended keys is bounded**: past the limit the oldest retired key leaves, a stolen one never does,
/// and a superseded record leaves the journal when it is rewritten, but not before the one that took its place is on disk.
#[test]
fn a_stolen_key_is_never_forgotten_for_a_retired_one() {
    use super::revocation::{EndedKeys, JOURNAL_PER_NODE};
    let node: NodeId = "127.0.0.1:9000".parse().unwrap();
    let ended = EndedKeys::default();
    let add = |seed: u8, kind| ended.add_for_test(&node, &record(&node, seed, kind, 5));
    assert!(add(1, RevocationKind::Stolen));
    for seed in 2..=JOURNAL_PER_NODE as u8 + 3 {
        assert!(add(seed, RevocationKind::Retired));
    }
    let kept = ended.keys_for_test(&node);
    assert_eq!(kept.len(), JOURNAL_PER_NODE);
    assert!(kept.contains(&public(&key(1))), "FORGOTTEN: a stolen key");
    assert!((2..5).all(|seed| !kept.contains(&public(&key(seed)))), "the oldest retired ones left");
    assert!(!add(2, RevocationKind::Retired), "and an older one does not push a newer one out");
    // Superseded, and the one in its place not on disk yet.
    let (first, earlier) = (record(&node, 1, RevocationKind::Stolen, 5), record(&node, 1, RevocationKind::Stolen, 4));
    let keeps = |r: &SignedRevocation| ended.keeps_for_test(&node, r);
    assert!(ended.add_for_test(&node, &earlier));
    assert!(keeps(&first) && keeps(&earlier), "LOST: dropped before its successor was on disk");
    ended.on_disk_for_test(&node);
    assert!(!keeps(&first) && keeps(&earlier));
}

/// **More signers than are remembered do not bring a key back.** Of more than four that ended one key, those certified last leave first.
/// A record falls only with a signer dated ahead. While that date is to come such a key is certified last, so what stays stands,
/// whoever signed it: a thief with several of the node's older keys can push an honest record out, and only by leaving records that stand.
/// **Not where the date has passed** and the node's honest key was certified after it: the honest record then leaves first
/// (`docs/operations/what-is-proven.md`, *A stolen key stays ended past four signers*).
#[test]
fn a_fifth_signer_pushes_out_no_record_that_must_stand() {
    use super::revocation::EndedKeys;
    let node: NodeId = "127.0.0.1:9000".parse().unwrap();
    let (ca, fleet) = shared_ca();
    let old = record_of(ca, &node, &key(1), T, 2099);
    let signed = |by: u8, first: u64, cut_off: u64| {
        let r = record_of(ca, &node, &key(by), first, 2099);
        SignedRevocation::decode(&revocation_by(&node, *fleet, (&secret_pair(&key(by)), &r), (public(&key(1)), &old), RevocationKind::Stolen, cut_off).1).unwrap()
    };
    // Three older keys in a thief's hands, the honest one, and four dated ahead, whose word is the earliest and will fall.
    let ahead = mycelium_core::sim_seam::wall_now_ms() + 86_400_000;
    let ahead_ca = fresh("ahead-ca");
    for f in ["ca-cert.pem", "ca-key.pem"] {
        std::fs::copy(ca.join(f), ahead_ca.join(f)).unwrap();
    }
    let records = [signed(2, T + 1, 50), signed(3, T + 2, 50), signed(4, T + 3, 50), signed(5, T + 4, 40), signed(6, ahead, 2), signed(7, ahead + 1, 1), signed(8, ahead + 2, 3), signed(9, ahead + 3, 4)];
    for turn in 0..records.len() {
        let ended = EndedKeys::default();
        for i in 0..records.len() {
            ended.add_for_test(&node, &records[(turn + i) % records.len()]);
        }
        assert_eq!(ended.signers_for_test(&node), 4);
        let ends = super::ca_ended::CaEnded::default();
        for (key, first) in [(6, ahead), (7, ahead + 1), (8, ahead + 2), (9, ahead + 3)] {
            // Made while that date was to come, so its time is not raised.
            let word = by_ca(&ahead_ca, &node, &record_of(&ahead_ca, &node, &self::key(key), first, 2099), RevocationKind::Stolen, T);
            ends.add_for_test(&word);
        }
        ended.uphold(&node, &ends.of(&node), &std::collections::HashMap::new());
        assert!(ended.keys_for_test(&node).contains(&public(&key(1))), "BACK: with the records from {turn} on");
    }
    let _ = std::fs::remove_dir_all(&ahead_ca);
}

/// **A theft is recorded with its time or not at all**, through the route an operator uses; and the other route lists what this node
/// counts, each with the record that proves it.
///
/// Seen failing first: without a time, the key was called revoked and the answer was 200.
#[cfg(all(feature = "gateway", feature = "compliance"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_theft_needs_its_time_and_the_list_proves_itself() {
    use base64::Engine as _;
    let dir = fresh("route");
    let http = alloc_port();
    let mut cfg = config(alloc_port(), &dir, vec![]);
    cfg.http_port = Some(http);
    cfg.gateway_scoped_tokens = vec![crate::GatewayToken::new("w", vec!["identity:write".into()]), crate::GatewayToken::new("r", vec!["transparency:read".into()])];
    let (id, a) = started(cfg).await;
    let old = a.identity_public_key().unwrap();
    let new = a.rotate_identity(std::time::Duration::from_millis(10)).await.unwrap();
    revocation::refresh_through_for_test(&a.task_ctx);
    let fleet = fleet_of(&dir);
    let hex = |k: &[u8; 32]| revocation::hex32(k);
    let client = reqwest::Client::new();
    let post = async |body: serde_json::Value| {
        let r = client.post(format!("http://127.0.0.1:{http}/gateway/identity/revoke")).bearer_auth("w").json(&body).send().await.unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap())
    };
    let get = async |query: &str, token: &str| {
        let r = client.get(format!("http://127.0.0.1:{http}/gateway/identity/revoked{query}")).bearer_auth(token).send().await.unwrap();
        (r.status().as_u16(), r.json::<serde_json::Value>().await.unwrap_or_default())
    };
    let no_time = post(json!({ "revoked_key": hex(&old), "reason": "lost laptop" })).await;
    let before = get("", "r").await;
    let current = post(json!({ "revoked_key": hex(&new), "stolen_since_ms": 1_000 })).await.0;
    let stranger = post(json!({ "revoked_key": "ab".repeat(32), "stolen_since_ms": 1_000 })).await.0;
    let said = post(json!({ "revoked_key": hex(&old), "stolen_since_ms": 1_700_000_000_000u64, "reason": "lost laptop" })).await;
    let later = post(json!({ "revoked_key": hex(&old), "stolen_since_ms": 1_700_000_000_001u64 })).await;
    let after = get(&format!("?node={id}&records=true"), "r").await;
    let (elsewhere, forbidden, bad) = (get("?node=127.0.0.1:1", "r").await.1, get("", "w").await.0, get("?node=nonsense", "r").await.0);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((no_time.0, no_time.1["reason"].as_str()), (422, Some("stolen_since_ms_required")), "NO TIME: {no_time:?}");
    let kinds = |list: &serde_json::Value| list["revocations"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(kinds(&before.1), ["retired"], "the rotation's own record, and none for the refused theft");
    assert!(before.1["revocations"][0].get("record").is_none());
    assert_eq!((current, stranger), (422, 422), "the key in use, and one that is not this node's");
    assert_eq!((said.0, said.1["stolen_since_ms"].as_u64()), (200, Some(1_700_000_000_000)), "{said:?}");
    assert_eq!(later.1["stolen_since_ms"].as_u64(), Some(1_700_000_000_000), "the earlier time stands");
    assert_eq!(kinds(&after.1), ["stolen", "retired"]);
    let stolen = &after.1["revocations"][0];
    assert_eq!((stolen["cut_off_ms"].as_u64(), stolen["reason"].as_str()), (Some(1_700_000_000_000), Some("lost laptop")));
    assert_eq!((stolen["revoked_key"].as_str(), stolen["revoked_by"].as_str(), stolen["node"].as_str()), (Some(&*hex(&old)), Some(&*hex(&new)), Some(id.as_str())));
    for r in after.1["revocations"].as_array().unwrap() {
        let bytes = base64::engine::general_purpose::STANDARD.decode(r["record"].as_str().unwrap()).unwrap();
        assert!(SignedRevocation::decode(&bytes).unwrap().verify_signature(fleet), "a listed record does not prove itself");
    }
    assert_eq!((elsewhere["revocations"].clone(), forbidden, bad), (json!([]), 403, 400));
}

/// **A retired key signs nothing that takes effect now, and still vouches for what stands.** The keys a node checks a mandate, a
/// grant or a checkpoint with leave it out; those it checks a knowledge record or an audit log with keep it, and lose it when
/// it is called stolen. The running node says its role claim again under the new key.
#[cfg(all(feature = "gateway", feature = "compliance"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retired_key_is_for_the_past_and_a_stolen_one_for_nothing() {
    let dir = fresh("past");
    let (ib, b) = started(config(alloc_port(), &dir, vec![])).await;
    let (ia, a) = started(config(alloc_port(), &dir, vec![ib])).await;
    a.advertise_roles(["cook".into()], 2).unwrap();
    let k0 = a.identity_public_key().unwrap();
    let met = within(20, || b.roles_of(&ia).is_some_and(|c| c.has_role("cook"))).await;
    a.rotate_identity(std::time::Duration::from_millis(300)).await.unwrap();
    let retired = within(20, || b.task_ctx.is_key_retired(&ia, &k0)).await;
    let said_again = within(20, || b.roles_of(&ia).is_some_and(|c| c.has_role("cook") && c.clearance == 2)).await;
    let views = || {
        let (live, past) = (knowledge_keys::live_member_keys_of(&b.task_ctx), knowledge_keys::member_keys_of(&b.task_ctx));
        (live[&ia].revoked.contains(&k0), past[&ia].revoked.contains(&k0), b.past_identity_keys(&ia).contains(&k0), b.trusted_identity_keys(&ia).contains(&k0))
    };
    let after_retired = views();
    let since = mycelium_core::sim_seam::wall_now_ms() - 60_000;
    tokio::task::block_in_place(|| a.revoke_identity_key(k0, since)).unwrap();
    let stolen = within(20, || b.task_ctx.key_standing.end_of(&ia, &k0).is_some_and(|e| e.stolen == Some(pack(since, 0)))).await;
    let after_stolen = views();
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && retired && stolen, "setup: {met} {retired} {stolen}");
    assert_eq!(after_retired, (true, false, true, false), "LIVE: (refused live, refused as past, past key, trusted now)");
    assert_eq!(after_stolen, (true, true, false, false), "a stolen key vouches for nothing");
    assert!(said_again, "the role claim is gone with the key that signed it");
}

/// **Junk delays a genuine record**, also when no key that signed one is known here: a fold checks so many records for the first time and
/// remembers what it found while they are in the store, so the next one goes on where it stopped.
///
/// Seen failing first with nothing remembered: each fold checked the same records, and never came to the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn junk_delays_a_genuine_record_and_never_hides_it() {
    let dir = fresh("junk");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let fleet = fleet_of(&dir);
    let old = record_of(&dir, &node, &key(1), T, 2099);
    let write = |(path, bytes): (String, Vec<u8>)| mycelium_core::ops::kv_set(&a.task_ctx, path.into(), bytes.into());
    for i in 0..300u16 {
        let junk = SigningKey::from_bytes(&[[i as u8, (i >> 8) as u8 + 1]; 16].concat().try_into().unwrap());
        write(revocation_by(&node, fleet, (&secret_pair(&junk), &old), (public(&key(1)), &old), RevocationKind::Stolen, 1));
    }
    let by = record_of(&dir, &node, &key(9), T + 9, 2025);
    for seed in 2..8 {
        let of = record_of(&dir, &node, &key(seed), T + u64::from(seed), 2025);
        write(revocation_by(&node, fleet, (&secret_pair(&key(9)), &by), (public(&key(seed)), &of), RevocationKind::Retired, 5));
    }
    let mut folds = 0;
    while folds < 12 && !(2..8).all(|seed| end_of(&a, &node, &key(seed)).is_some()) {
        revocation::refresh_through_for_test(&a.task_ctx);
        folds += 1;
    }
    let (found, junked) = ((2..8).filter(|seed| end_of(&a, &node, &key(*seed)).is_some()).count(), end_of(&a, &node, &key(1)));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((found, junked), (6, None), "HIDDEN: after {folds} folds");
}

/// The CA in `ca` ends `sk` as `node`'s key, named by its certificate `record`: the file's text.
fn by_ca(ca: &Path, node: &NodeId, record: &[u8], kind: RevocationKind, cut_off_ms: u64) -> String {
    let pem = mycelium_core::tls::node_record::to_pem(record).unwrap();
    crate::revoke_node_key(ca, node, crate::RevokedKey::Certificate(&pem), kind, cut_off_ms, None).unwrap().to_pem()
}

/// **A stolen key dated ahead never takes its node's name over once the CA has ended it.** The CA certified a key while its clock
/// ran a day ahead, and somebody took it; the node runs under another, issued since. No key of the node's ranks above the stolen
/// one, so nothing the node signs can end it, and on its date it would be believed and end the live one. The CA ends it: before
/// that day or after the takeover, at a member that knew the node and at one that starts later.
///
/// Seen failing first: on its date the stolen key was trusted and the live one was not, at every member and for good.
#[cfg(not(feature = "sim"))]
#[tokio::test]
async fn a_stolen_key_dated_ahead_takes_no_name_over_once_the_ca_has_ended_it() {
    use mycelium_core::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
    const DAY: u64 = 86_400_000;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let mut seen = Vec::new();
    for ca_first in [true, false] {
        let dir = fresh("ahead");
        let certs = dir.join("tls");
        let mut cfg = config(alloc_port(), &certs, vec![]);
        cfg.persistence = Some(persisted(dir.join("data")));
        let (id, a) = started(cfg.clone()).await;
        let (fleet, now) = (fleet_of(&certs), wall_now_ms());
        let (stolen, live) = (record_of(&certs, &node, &key(1), now + DAY, 2099), record_of(&certs, &node, &key(2), now, 2099));
        put(&a, (revocation::cert_record_key(&node, &public(&key(1))), stolen.clone()));
        put(&a, (revocation::cert_record_key(&node, &public(&key(2))), live.clone()));
        let file = by_ca(&certs, &node, &stolen, RevocationKind::Stolen, now - DAY);
        // What the thief can say, on the day: in its own name, and with a stamp from before the theft.
        let thief = [now + DAY + 60_000, now - 2 * DAY].map(|at| {
            revocation_by(&node, fleet, (&secret_pair(&key(1)), &stolen), (public(&key(2)), &live), RevocationKind::Stolen, pack(at, 0))
        });
        if ca_first {
            a.carry_ca_revocation(&file).unwrap();
        }
        step((DAY + 120_000) as i64);
        for r in thief {
            put(&a, r);
        }
        let taken = end_of(&a, &node, &key(2)).is_some();
        if !ca_first {
            a.carry_ca_revocation(&file).unwrap();
        }
        let trusted = |a: &GossipAgent| {
            revocation::refresh_through_for_test(&a.task_ctx);
            [1, 2].map(|k| a.task_ctx.trusted_keys(&node).contains(&public(&key(k))))
        };
        let there = trusted(&a);
        // Hidden before the restart, so the node has it from its own journal alone.
        let _ = a.kv().delete(crate::SignedCaRevocation::from_pem(&file).unwrap().path());
        a.shutdown().await;
        drop(a);
        let again = GossipAgent::new(id, cfg);
        again.start().await.unwrap();
        let restarted = trusted(&again);
        again.shutdown().await;
        step(0);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(taken, !ca_first, "setup: without the CA's word the thief takes the name");
        seen.push((there, restarted));
    }
    assert_eq!(seen, [([false, true], [false, true]); 2], "TAKEN OVER: (stolen, live) trusted, with the CA's word first and last, and after a restart");
}

/// The record by which `by` ends the key certified in `of`.
fn ended_by(ca: &Path, node: &NodeId, by: (&SigningKey, &[u8]), of: &[u8], cut_off: u64, stamp: u64) -> (String, Vec<u8>) {
    let e = super::revocation_record::Ending { node, kind: RevocationKind::Stolen, cut_off, stamp, reason: None, revoker_record: by.1.to_vec(), revoked_record: of.to_vec() };
    let r = SignedRevocation::sign(fleet_of(ca), &secret_pair(by.0), e).unwrap();
    (r.path(), r.encode().to_vec())
}

fn certificate(node: &NodeId, sk: &SigningKey, record: &[u8]) -> (String, Vec<u8>) {
    (revocation::cert_record_key(node, &public(sk)), record.to_vec())
}

/// **Ending a key brings back none that it ended**: not one the node ended with it honestly, whatever time the operator gives for the
/// theft, and not an older one that the thief ended, which cannot be told from it. A key certified after the ended one is out of
/// its reach.
///
/// Seen failing first: with a time between the two, the key the node had called stolen was trusted again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_a_key_brings_back_none_that_it_ended() {
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let mut seen = Vec::new();
    // Before the key was certified, between that and what it ended, and after both.
    for since in [T + 900, T + 2_500, T + 9_500] {
        let dir = fresh("before");
        let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
        let of = |seed: u8, first: u64| record_of(&dir, &node, &key(seed), first, 2099);
        let (old, next, other, live) = (of(1, T), of(2, T + 1_000), of(3, T + 500), of(4, T + 1_500));
        for (seed, r) in [(1, &old), (2, &next), (3, &other), (4, &live)] {
            put(&a, certificate(&node, &key(seed), r));
        }
        put(&a, ended_by(&dir, &node, (&key(2), &next), &old, pack(T + 800, 0), pack(T + 3_000, 0)));
        put(&a, ended_by(&dir, &node, (&key(2), &next), &other, 1, pack(T + 9_000, 0)));
        put(&a, ended_by(&dir, &node, (&key(2), &next), &live, 1, pack(T + 9_000, 0)));
        a.carry_ca_revocation(&by_ca(&dir, &node, &next, RevocationKind::Stolen, since)).unwrap();
        let ended = [1, 2, 3, 4].map(|k| end_of(&a, &node, &key(k)).is_some());
        // A node with no room for another stolen key is trusted by its newest key alone, and one the CA ended is not that.
        put(&a, certificate(&node, &key(5), &of(5, T + 900)));
        a.task_ctx.identity_ledger.ca_ended.add_for_test(&by_ca(&dir, &node, &live, RevocationKind::Stolen, T + 1_500));
        a.task_ctx.identity_ledger.saturated.pin().insert(node.clone());
        revocation::refresh_through_for_test(&a.task_ctx);
        let newest = a.task_ctx.trusted_keys(&node);
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        seen.push(ended);
        assert_eq!(newest, [public(&key(5))], "a full node's newest key");
    }
    assert_eq!(seen, [[true, true, true, false]; 3], "BACK: (honestly ended, ended by the CA, ended by the thief, certified later) ended");
}

/// **A thief's record does not stand in for an honest one**: it ends the same key with an earlier cut-off, a delete marker covers the
/// honest record, and then the CA ends the thief's key, whose word falls with it, since that key was dated ahead. The key that was
/// honestly ended stays ended.
///
/// Seen failing first: only the record with the earliest cut-off was remembered, and the older key was trusted again.
#[cfg(not(feature = "sim"))]
#[tokio::test]
async fn a_thiefs_record_does_not_stand_in_for_an_honest_one() {
    use mycelium_core::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
    const DAY: u64 = 86_400_000;
    let dir = fresh("masked");
    let certs = dir.join("tls");
    let mut cfg = config(alloc_port(), &certs, vec![]);
    cfg.persistence = Some(persisted(dir.join("data")));
    let (id, a) = started(cfg.clone()).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let now = wall_now_ms();
    let of = |seed: u8, first: u64| record_of(&certs, &node, &key(seed), first, 2099);
    let (old, next, ahead) = (of(1, T), of(2, T + 1_000), of(3, now + DAY));
    for (seed, r) in [(1, &old), (2, &next), (3, &ahead)] {
        put(&a, certificate(&node, &key(seed), r));
    }
    let honest = ended_by(&certs, &node, (&key(2), &next), &old, pack(T + 800, 0), pack(T + 2_000, 0));
    put(&a, honest.clone());
    // Made before that key's date: after it, the CA could not tell that it was dated ahead.
    let word = by_ca(&certs, &node, &ahead, RevocationKind::Stolen, now - DAY);
    step(2 * DAY as i64);
    put(&a, ended_by(&certs, &node, (&key(3), &ahead), &old, 1, pack(now + DAY, 0)));
    let _ = a.kv().delete(honest.0);
    a.carry_ca_revocation(&word).unwrap();
    let there = end_of(&a, &node, &key(1));
    a.shutdown().await;
    drop(a);
    let again = GossipAgent::new(id, cfg);
    again.start().await.unwrap();
    revocation::refresh_through_for_test(&again.task_ctx);
    let restarted = end_of(&again, &node, &key(1));
    again.shutdown().await;
    step(0);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((there, restarted).0.map(|e| e.cut_off), Some(pack(T + 800, 0)), "BACK: the honestly ended key");
    assert_eq!(restarted, there, "and after a restart");
}

/// **Junk holds up no record that is carried, and hides none that arrives.** A member has written thousands of records beside it: bytes
/// that are none, and well-formed ones no CA signed. The CA's record carried at a node is in force there when that returns; one that
/// comes over gossip, and a node's own, are found once the junk has been looked at.
///
/// Seen failing first: the carried key was still trusted, and past 4,096 pieces of junk no record was ever found.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn junk_holds_up_no_carried_record_and_hides_none() {
    let dir = fresh("pile");
    let (ia, a) = started(config(alloc_port(), &dir, vec![])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia])).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let of = |seed: u8, first: u64| record_of(&dir, &node, &key(seed), first, 2099);
    let (old, stolen, next) = (of(1, T), of(2, T + 1_000), of(3, T + 500));
    let file = by_ca(&dir, &node, &stolen, RevocationKind::Stolen, T + 2_000);
    let good = crate::SignedCaRevocation::from_pem(&file).unwrap();
    // Into B's store alone, before anything genuine: garbage under both prefixes, and records that parse.
    let put_b = |path: String, value: Vec<u8>| { let _ = mycelium_core::ops::kv_set(&b.task_ctx, path.into(), value.into()); };
    let ours = ended_by(&dir, &node, (&key(2), &stolen), &old, 1, 2);
    let mut forged = SignedRevocation::decode(&ours.1).unwrap();
    for i in 0..4_300u64 {
        put_b(good.path().rsplit_once('/').map(|(base, _)| format!("{base}/{i:064x}")).unwrap(), vec![1; 8]);
        put_b(format!("{REVOCATION_PREFIX}{node}/{i:064x}/{}/stolen", revocation::hex32(&public(&key(2)))), vec![1; 8]);
    }
    for i in 0..300u64 {
        let mut r = good.clone();
        r.revocation.reason = Some(format!("junk {i}"));
        put_b(r.path(), r.encode());
        forged.revocation.reason = Some(format!("junk {i}"));
        forged.revoker_record = record_of(&dir, &node, &SigningKey::from_bytes(&[&i.to_le_bytes()[..], &[9; 24]].concat().try_into().unwrap()), T + 9_000, 2099);
        forged.revocation.revoker_certificate = mycelium_core::tls::sha256(&forged.revoker_record);
        put_b(forged.path(), forged.encode().to_vec());
    }
    for (seed, r) in [(1, &old), (2, &stolen), (3, &next)] {
        put(&a, certificate(&node, &key(seed), r));
    }
    let known = within(20, || b.task_ctx.trusted_keys(&node).len() == 3).await;
    // Carried at B, over the junk there.
    let third = by_ca(&dir, &node, &next, RevocationKind::Stolen, T + 600);
    let carried = b.carry_ca_revocation(&third).is_ok() && end_of(&b, &node, &key(3)).is_some();
    // Arriving at B from A.
    put(&a, ours);
    a.carry_ca_revocation(&file).unwrap();
    let arrived = within(60, || [1, 2].iter().all(|k| end_of(&b, &node, &key(*k)).is_some())).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(known, "setup");
    assert!(carried, "NOT IN FORCE: when carrying it returned");
    assert!(arrived, "HIDDEN: behind the junk");
}

/// **Where more records wait than one fold checks, the next fold follows by itself**, and not at the next change or the next round: a
/// pile is written in one go, the genuine record somewhere in it, and nothing after. A pile of the node's own revocations and one of
/// the CA's, each at a node of its own, since what is left of one would carry the other along.
///
/// Seen failing first: the genuine record waited for a fold that nothing asked for.
#[tokio::test]
async fn the_records_that_wait_are_checked_without_another_event() {
    let dir = fresh("slices");
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let mut found = Vec::new();
    for by_the_ca in [false, true] {
        let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
        let old = record_of(&dir, &node, &key(1), T, 2099);
        let mut pile = Vec::new();
        if by_the_ca {
            let word = crate::SignedCaRevocation::from_pem(&by_ca(&dir, &node, &old, RevocationKind::Stolen, T)).unwrap();
            pile.push((word.path(), word.encode()));
            for i in 0..600 {
                let mut r = word.clone();
                r.revocation.reason = Some(format!("junk {i}"));
                pile.push((r.path(), r.encode()));
            }
        } else {
            let next = record_of(&dir, &node, &key(2), T + 1_000, 2099);
            let own = ended_by(&dir, &node, (&key(2), &next), &old, 1, 2);
            pile.push(own.clone());
            for i in 0..600u32 {
                let mut forged = SignedRevocation::decode(&own.1).unwrap();
                let by = record_of(&dir, &node, &SigningKey::from_bytes(&[&i.to_le_bytes()[..], &[7; 28]].concat().try_into().unwrap()), T + 9_000, 2099);
                (forged.revocation.revoker_certificate, forged.revoker_record) = (mycelium_core::tls::sha256(&by), by);
                pile.push((forged.path(), forged.encode().to_vec()));
            }
        }
        // One thread, and no pause between: the node sees them all at once.
        for (path, value) in pile {
            let _ = mycelium_core::ops::kv_set(&a.task_ctx, path.into(), value.into());
        }
        let ledger = &a.task_ctx.identity_ledger;
        let known = || if by_the_ca { ledger.ca_ended.refused.held(&node) } else { ledger.judged_records.held(&node) };
        // The genuine one may be among the first: that the whole pile is through shows that none waits. How long the pile takes is the
        // machine's affair; that it goes on by itself is what is asked, so the limit is on the time without progress, well below the
        // minute after which the next round would come.
        let (mut most, mut moved) = (0, std::time::Instant::now());
        let through = loop {
            let now = known();
            if now >= 600 && end_of(&a, &node, &key(1)).is_some() { break true; }
            if now > most { (most, moved) = (now, std::time::Instant::now()); }
            if moved.elapsed() > std::time::Duration::from_secs(20) { break false; }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };
        found.push((by_the_ca, through, known() >= 600));
        a.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, [(false, true, true), (true, true, true)], "WAITS: for an event that does not come (the CA's, found, all checked)");
}

/// `key` made a little smaller, and larger with every `n`: what sorts just before a record about `key`.
fn just_before(key: [u8; 32], n: u64) -> [u8; 32] {
    let mut k = key;
    k[..8].copy_from_slice(&(u64::from_be_bytes(key[..8].try_into().unwrap()) - 1).to_be_bytes());
    k[8..16].copy_from_slice(&n.to_be_bytes());
    k
}

/// **A revocation is counted within a few passes, whatever else members write**: one of the node's own, and one of the CA's, with 100, 250
/// and 2,000 others that are new at every pass and sort just before it.
///
/// **The limit.** At every pass the record has one chance in four at least, whichever records came before: a pass checks 64 of those that
/// wait, or a quarter of the pile where that is more. Of a node's own, half the turns go first to those that name a key with a
/// certificate here, which the others do and the genuine one does not: one in eight is left. So it is not counted after 60 passes with a
/// chance of (3/4)^60, 3 in 10^8, and after 130 with one of (7/8)^130, 3 in 10^8.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revocation_counts_within_a_few_passes_whatever_else_is_written() {
    type Others = Box<dyn Fn(u64) -> (String, Vec<u8>)>;
    let dir = fresh("turns");
    // Its first start makes the CA.
    started(config(alloc_port(), &dir, vec![])).await.1.shutdown().await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let (old, next, known) = (record_of(&dir, &node, &key(1), T, 2099), record_of(&dir, &node, &key(2), T + 1_000, 2099), record_of(&dir, &node, &key(5), T + 500, 2099));
    let word = crate::SignedCaRevocation::from_pem(&by_ca(&dir, &node, &old, RevocationKind::Stolen, T)).unwrap();
    let own = ended_by(&dir, &node, (&key(2), &next), &old, 1, 2);
    let signed = SignedRevocation::decode(&own.1).unwrap();
    let of_the_ca: Others = Box::new({ let word = word.clone(); move |n| {
        let mut r = word.clone();
        r.revocation.revoked_key = just_before(public(&key(1)), n);
        (r.path(), r.encode())
    }});
    let of_the_node: Others = Box::new({ let (old, known) = (old.clone(), known.clone()); move |n| {
        let (was, k) = (public(&key(1)), just_before(public(&key(1)), n));
        let mut record = old.clone();
        for at in (0..record.len() - 31).filter(|at| old[*at..at + 32] == was).collect::<Vec<_>>() {
            record[at..at + 32].copy_from_slice(&k);
        }
        let mut r = signed.clone();
        (r.revocation.revoked_key, r.revocation.revoked_certificate) = (k, mycelium_core::tls::sha256(&record));
        (r.revocation.revoker_certificate, r.revoker_record, r.revoked_record) = (mycelium_core::tls::sha256(&known), known.clone(), record);
        (r.path(), r.encode().to_vec())
    }});
    for (whose, genuine, others, limit) in [("the CA's", (word.path(), word.encode()), of_the_ca, 60), ("its own", own, of_the_node, 130)] {
        let first = others(0);
        assert!(first.0 < genuine.0 && others(1).0 > first.0, "setup: just before it, and nearer each time");
        for each_pass in [100u64, 250, 2_000] {
            // Stopped again: each pass below is this test's own.
            let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
            a.shutdown().await;
            let ctx = &a.task_ctx;
            put(&a, certificate(&node, &key(5), &known));
            let write = |(path, value): (String, Vec<u8>)| { let _ = mycelium_core::ops::kv_set(ctx, path.into(), value.into()); };
            write(genuine.clone());
            let mut last: Vec<String> = Vec::new();
            let passes = (1..=limit).find(|pass| {
                for path in std::mem::take(&mut last) {
                    let _ = mycelium_core::ops::kv_delete(ctx, path.into());
                }
                for i in 0..each_pass {
                    let other = others(pass * each_pass + i);
                    last.push(other.0.clone());
                    write(other);
                }
                revocation::refresh_through_for_test(ctx);
                end_of(&a, &node, &key(1)).is_some()
            });
            assert!(passes.is_some(), "NOT COUNTED: {whose}, after {limit} passes with {each_pass} others new at each");
            println!("{whose}, {each_pass} others new at every pass: counted at pass {passes:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A judging walks over the store as often for a hundred names as for one**: each kind of record is read once and shared out by
/// node. One tiny record under each made-up name was enough to make it slow, since every name cost walks of its own. The same holds
/// for the list of the keys ended.
///
/// Seen failing first: three walks and three more for each name.
#[tokio::test]
async fn the_number_of_names_does_not_multiply_the_walks_over_the_store() {
    let dir = fresh("names");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    a.shutdown().await;
    let ctx = &a.task_ctx;
    let walks = || ctx.identity_ledger.store_walks.load(std::sync::atomic::Ordering::Relaxed);
    let mut found = Vec::new();
    for names in [1, 100] {
        for i in 0..names {
            for prefix in [revocation::CERT_PREFIX, REVOCATION_PREFIX, crate::CA_REVOCATION_PREFIX] {
                let _ = mycelium_core::ops::kv_set(ctx, format!("{prefix}10.0.0.{i}:7000/x").into(), vec![1u8; 8].into());
            }
        }
        let before = walks();
        revocation::refresh_through_for_test(ctx);
        let folded = walks();
        assert!(all_counted(ctx).is_empty());
        found.push((folded - before, walks() - folded));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, [(3, 3), (3, 3)], "SQUARE: (walks of a judging, of the list), for 1 name and for 100");
}

/// **A fold publishes nothing older than what a connection judged meanwhile.** The fleet-wide fold has read the store when a
/// connection applies the record that ends a key and judges its node; the key stays ended when the fold comes to that node.
#[tokio::test]
async fn a_fold_does_not_write_over_what_a_connection_judged_since_it_read() {
    let dir = fresh("since");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    a.shutdown().await;
    let ctx = Arc::clone(&a.task_ctx);
    let node: NodeId = "10.0.0.9:7000".parse().unwrap();
    let (old, next) = (record_of(&dir, &node, &key(1), T, 2099), record_of(&dir, &node, &key(2), T + 1_000, 2099));
    let written = [certificate(&node, &key(1), &old), certificate(&node, &key(2), &next), ended_by(&dir, &node, (&key(2), &next), &old, 1, 2)];
    // Something that brings the fold to the node.
    let _ = mycelium_core::ops::kv_set(&ctx, format!("{REVOCATION_PREFIX}{node}/x/x").into(), vec![1u8].into());
    let stands = |ctx: &TaskCtx, n: &NodeId| (ctx.trusted_keys(n) == [public(&key(2))], ctx.key_standing.end_of(n, &public(&key(1))).is_some());
    let judged = Arc::new(std::sync::Mutex::new(None));
    let (plant, of, by_connection) = (Arc::downgrade(&ctx), node.clone(), Arc::clone(&judged));
    ctx.identity_ledger.between_reads.store(Some(Arc::new(Box::new(move |n: &NodeId| {
        let mut judged = by_connection.lock().unwrap();
        if *n == of && judged.is_none() {
            let ctx = plant.upgrade().unwrap();
            for (path, bytes) in &written {
                let _ = mycelium_core::ops::kv_set(&ctx, path.clone().into(), bytes.clone().into());
            }
            revocation::judge_node(&ctx, n);
            *judged = Some(stands(&ctx, n));
        }
    }))));
    revocation::refresh_through_for_test(&ctx);
    let after = stands(&ctx, &node);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(*judged.lock().unwrap(), Some((true, true)), "the connection's own judging: the next key counts and the old one ended");
    assert_eq!(after, (true, true), "OLDER: the fold published what it had read before");
}

/// Every key ended that counts at this node, as the routes list them.
fn all_counted(ctx: &TaskCtx) -> Vec<SignedRevocation> {
    revocation::all_counted_revocations(ctx).into_iter().flat_map(|(_, counted)| counted).collect()
}

/// **What is known of records is forgotten with them**: junk for a node that is none, and then a delete marker over each piece.
#[tokio::test]
async fn what_is_known_of_nobodys_records_is_forgotten() {
    let dir = fresh("forgotten");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let ledger = &a.task_ctx.identity_ledger;
    let ghost: NodeId = "127.0.0.1:9777".parse().unwrap();
    let memory = || (ledger.judged_records.held(&ghost), ledger.ca_ended.refused.held(&ghost));
    let nobody = ["127.0.0.1:9777"].map(|n| [format!("{REVOCATION_PREFIX}{n}/aa/bb/stolen"), format!("{}{n}/aa/bb", crate::CA_REVOCATION_PREFIX)]).concat();
    let base = memory();
    for path in &nobody {
        put(&a, (path.clone(), vec![1; 8]));
    }
    let with = memory();
    for path in nobody {
        let _ = a.kv().delete(path);
    }
    revocation::refresh_through_for_test(&a.task_ctx);
    let after = memory();
    let (remembered, forgotten) = ((with.0 - base.0, with.1 - base.1), (after.0 - base.0, after.1 - base.1));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(remembered, (1, 1), "setup: what was checked is remembered for the node");
    assert_eq!(forgotten, (0, 0), "KEPT: what is known of records of a node nothing names any more");
}

/// **A steady flood of junk keeps the node busy half the time at most, and hides nothing.** Two hundred records a second that parse
/// and that no CA signed; a genuine one arrives among them, and another in the very last moment. The watcher rests as long as it worked,
/// and takes up at the end of a rest what changed during it.
///
/// Seen failing first: the watcher worked without a pause for as long as the flood went on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flood_of_junk_takes_half_the_time_and_hides_nothing() {
    let dir = fresh("flood");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let word = |k: u8| crate::SignedCaRevocation::from_pem(&by_ca(&dir, &node, &record_of(&dir, &node, &key(k), T, 2099), RevocationKind::Stolen, T)).unwrap();
    let (first, last) = (word(1), word(2));
    let write = |r: &crate::SignedCaRevocation| { let _ = mycelium_core::ops::kv_set(&a.task_ctx, r.path().into(), r.encode().into()); };
    let worked = || a.task_ctx.identity_ledger.watcher_busy_ns.load(std::sync::atomic::Ordering::Relaxed);
    // Past the start's own work.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let (began, before) = (std::time::Instant::now(), worked());
    let mut found = None;
    let mut sent = None;
    for i in 0..1_200u32 {
        let mut junk = first.clone();
        junk.revocation.reason = Some(format!("junk {i}"));
        write(&junk);
        if i == 400 {
            write(&first);
            sent = Some(std::time::Instant::now());
        }
        if found.is_none() && end_of(&a, &node, &key(1)).is_some() {
            found = sent.map(|t| t.elapsed());
        }
        let due = std::time::Duration::from_millis(5 * u64::from(i + 1));
        if let Some(rest) = due.checked_sub(began.elapsed()) {
            tokio::time::sleep(rest).await;
        }
    }
    let share = (worked() - before) as f64 / began.elapsed().as_nanos() as f64;
    write(&last);
    let both = within(60, || [1, 2].iter().all(|k| end_of(&a, &node, &key(*k)).is_some())).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    println!("flood: the watcher worked {:.0} % of the time; the genuine record counted after {found:?}", share * 100.0);
    // A pass that is under way when the flood ends has not rested yet.
    assert!(share < 0.65, "BUSY: {:.0} % of the time", share * 100.0);
    assert!(both, "HIDDEN: a genuine record in the flood, or the one at its end");
}

/// **What one pass checks for the first time grows with the pile it reads**, so a pile is through after few passes, however large: each
/// pass reads all of it. For the node's own revocations and for the CA's. A connection's reader, which others wait for, checks no more
/// than the fixed number, whatever the pile.
///
/// Seen failing first: sixty-four in each pass, and ten passes.
#[tokio::test]
async fn a_pass_checks_more_the_larger_the_pile() {
    let dir = fresh("slice");
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    // Stopped again: each pass below is this test's own.
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    a.shutdown().await;
    let old = record_of(&dir, &node, &key(1), T, 2099);
    let own = ended_by(&dir, &node, (&key(2), &record_of(&dir, &node, &key(2), T + 1_000, 2099)), &old, 1, 2);
    let mut found = Vec::new();
    for by_the_ca in [false, true] {
        let ledger = &a.task_ctx.identity_ledger;
        let known = || if by_the_ca { ledger.ca_ended.refused.held(&node) } else { ledger.judged_records.held(&node) };
        let set = |path: String, value: Vec<u8>| { let _ = mycelium_core::ops::kv_set(&a.task_ctx, path.into(), value.into()); };
        let prefix = if by_the_ca { mycelium_core::tls::ca_revocation::CA_REVOCATION_PREFIX } else { REVOCATION_PREFIX };
        for i in 0..3_000 {
            set(format!("{prefix}{node}/{i:064x}/x"), vec![1; 8]);
        }
        revocation::refresh_through_for_test(&a.task_ctx);
        assert_eq!(known(), 3_000, "none of these costs a signature");
        let word = crate::SignedCaRevocation::from_pem(&by_ca(&dir, &node, &old, RevocationKind::Stolen, T)).unwrap();
        for i in 0..640u32 {
            if by_the_ca {
                let mut r = word.clone();
                r.revocation.reason = Some(format!("junk {i}"));
                set(r.path(), r.encode());
            } else {
                let mut r = SignedRevocation::decode(&own.1).unwrap();
                let by = record_of(&dir, &node, &SigningKey::from_bytes(&[&i.to_le_bytes()[..], &[7; 28]].concat().try_into().unwrap()), T + 9_000, 2099);
                (r.revocation.revoker_certificate, r.revoker_record) = (mycelium_core::tls::sha256(&by), by);
                set(r.path(), r.encode().to_vec());
            }
        }
        revocation::judge_node(&a.task_ctx, &node);
        let by_a_reader = known() - 3_000;
        let mut passes = 0;
        while known() < 3_640 && passes < 20 {
            revocation::refresh_through_for_test(&a.task_ctx);
            passes += 1;
        }
        found.push((by_a_reader, passes));
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, [(64, 1), (64, 1)], "SLOW: (checked by a reader, passes for the rest)");
}

/// **Each kind of record gets its turn**: while one kind changes without a pause, a client certificate and a revocation by the CA are
/// taken up all the same.
///
/// Seen failing first: the task served the first of its channels that had something, and so never the later ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kind_that_never_rests_starves_no_other() {
    let dir = fresh("turns");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let a = Arc::new(a);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // Something to read, so that a pass takes longer than the pause of what follows.
    for i in 0..3_000 {
        let _ = mycelium_core::ops::kv_set(&a.task_ctx, format!("{REVOCATION_PREFIX}127.0.0.1:9100/{i:064x}/x").into(), vec![1u8; 8].into());
    }
    let noise = std::thread::spawn({
        let (a, stop) = (Arc::clone(&a), Arc::clone(&stop));
        move || {
            for i in 0u64.. {
                if stop.load(std::sync::atomic::Ordering::Acquire) {
                    return;
                }
                let _ = mycelium_core::ops::kv_set(&a.task_ctx, "sys/identity-noise/x".into(), i.to_be_bytes().to_vec().into());
                std::thread::sleep(std::time::Duration::from_micros(20));
            }
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let scans = || a.task_ctx.client_certs.scans.load(std::sync::atomic::Ordering::Relaxed);
    let before = scans();
    let _ = mycelium_core::ops::kv_set(&a.task_ctx, format!("{}00/00", super::client_cert::CLIENT_CERT_PREFIX).into(), vec![1u8].into());
    let served = within(5, || scans() > before).await;
    stop.store(true, std::sync::atomic::Ordering::Release);
    noise.join().unwrap();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(served, "STARVED: a client certificate waits for as long as other records change");
}

/// A record of the CA that could not be written to the journal is written at a later round, so a restart finds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cas_record_is_journaled_again_when_that_failed() {
    let dir = fresh("journal");
    let certs = dir.join("tls");
    let mut cfg = config(alloc_port(), &certs, vec![]);
    cfg.persistence = Some(persisted(dir.join("data")));
    let (_, a) = started(cfg).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let ledger = &a.task_ctx.identity_ledger;
    let path = dir.join("again.journal");
    // No journal takes it now.
    drop(ledger.close_journal());
    a.carry_ca_revocation(&by_ca(&certs, &node, &record_of(&certs, &node, &key(1), T, 2099), RevocationKind::Stolen, T)).unwrap();
    ledger.open_journal(&path).unwrap();
    let entries = || super::journal::read_journal(&path).map_or(0, |e| e.len());
    super::ca_ended::republish(&a.task_ctx);
    let written = within(10, || entries() == 1).await;
    let settled = within(10, || ledger.ca_ended.all_on_disk_for_test()).await;
    super::ca_ended::republish(&a.task_ctx);
    a.shutdown().await;
    let once = entries();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(written && settled, "LOST: at the next restart");
    assert_eq!(once, 1, "and written once");
}

/// **The CA ends the key a node signs with now**, which the node itself cannot: carried in at another member, whose peers refuse
/// that key from then on, and the node does not start with it again. The member it came through is gone, and a tombstone lies on
/// the record: a member that counted it writes it back.
///
/// Seen failing first: nobody but the node could end one of its keys, and never its current one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ca_ends_the_key_a_node_signs_with_and_the_record_cannot_be_hidden() {
    let dir = fresh("current");
    let (ia, a) = started(config(alloc_port(), &dir, vec![])).await;
    let (_, b) = started(config(alloc_port(), &dir, vec![ia.clone()])).await;
    let mut own = config(alloc_port(), &dir, vec![ia]);
    own.persistence = Some(persisted(dir.join("data")));
    let (ic, c) = started(own.clone()).await;
    let k = c.identity_public_key().unwrap();
    let known = within(20, || [&a, &b].iter().all(|n| n.trusted_identity_keys(&ic).contains(&k))).await;
    let own_refuses = c.task_ctx.tls.get().is_some_and(|t| t.verifying_key_bytes() == k);
    let file = by_ca(&dir, &ic, &c.task_ctx.tls.get().unwrap().node_record(), RevocationKind::Stolen, 1);
    let said = a.carry_ca_revocation(&file).unwrap();
    let mut trusts = [true; 2];
    let _ = within(20, || { trusts = [&a, &b].map(|n| n.trusted_identity_keys(&ic).contains(&k)); trusts == [false; 2] }).await;
    // The others stop talking to C at once, so C hears of it for certain only when the file is carried to it as well.
    c.carry_ca_revocation(&file).unwrap();
    let c_knows = c.task_ctx.key_standing.is_revoked(&ic, &k);
    let _ = c.kv().set("current/write".to_string(), b"v".to_vec());
    let plant = within(20, || { let _ = a.kv().set("current/plant".to_string(), b"v".to_vec()); b.kv().get("current/plant").is_some() }).await;
    let landed = b.kv().get("current/write").is_some();
    c.shutdown().await;
    a.shutdown().await;
    drop(c);
    let _ = b.kv().delete(said.path());
    let hidden = b.kv().get(&said.path()).is_none();
    let wrote = super::ca_ended::republish(&b.task_ctx);
    let back = b.kv().get(&said.path()).is_some_and(|v| v[..] == said.encode()[..]);
    let quiet = super::ca_ended::republish(&b.task_ctx);
    b.shutdown().await;
    // Under the same key, by a CA that has lost its list: the node's own records say it.
    std::fs::remove_file(dir.join("issued.jsonl")).unwrap();
    let again = GossipAgent::new(ic, own).start().await.map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(known && own_refuses, "setup");
    assert_eq!((trusts, c_knows), ([false; 2], true), "STILL TRUSTED: the key the CA ended");
    assert!(plant && !landed, "a write under it arrived ({landed}), the plant {plant}");
    assert!(hidden && wrote == 1 && back && quiet == 0, "HIDDEN: {hidden} {wrote} {back} {quiet}");
    assert!(again.as_ref().is_err_and(|e| e.contains("CA revoked it")), "{again:?}");
}

/// Nobody but a CA this node trusts ends a key this way: another CA's record, one that was changed, one for another fleet's id,
/// and one stored under another node's or key's name count for nothing, and are not carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_fleets_ca_ends_a_key_this_way() {
    let dir = fresh("whose");
    let (certs, other) = (dir.join("tls"), dir.join("other"));
    let (_, a) = started(config(alloc_port(), &certs, vec![])).await;
    crate::mint_ca(&other).unwrap();
    let (node, neighbour): (NodeId, NodeId) = ("127.0.0.1:9100".parse().unwrap(), "127.0.0.1:9101".parse().unwrap());
    let good = crate::SignedCaRevocation::from_pem(&by_ca(&certs, &node, &record_of(&certs, &node, &key(1), T, 2099), RevocationKind::Stolen, T)).unwrap();
    let foreign = crate::SignedCaRevocation::from_pem(&by_ca(&other, &node, &record_of(&other, &node, &key(1), T, 2099), RevocationKind::Stolen, T)).unwrap();
    let changed = |f: &dyn Fn(&mut crate::SignedCaRevocation)| { let mut r = good.clone(); f(&mut r); r };
    let bad = [
        ("another CA's", foreign),
        ("another key", changed(&|r| r.revocation.revoked_key = public(&key(2)))),
        ("another node", changed(&|r| r.revocation.node_id = neighbour.clone())),
        ("an earlier time", changed(&|r| r.revocation.cut_off -= 1)),
        ("another kind", changed(&|r| r.revocation.kind = RevocationKind::Retired)),
        ("half a signature", changed(&|r| r.signature.truncate(80))),
    ];
    let mut counted = Vec::new();
    for (what, r) in &bad {
        put(&a, (r.path(), r.encode()));
        if a.carry_ca_revocation(&r.to_pem()).is_ok() { counted.push(*what); }
    }
    for path in [good.path().replace(":9100/", ":9101/"), good.path().replace(&revocation::hex32(&public(&key(1))), &revocation::hex32(&public(&key(2))))] {
        put(&a, (path, good.encode()));
    }
    let ended = [&node, &neighbour].iter().any(|n| [1, 2].iter().any(|k| end_of(&a, n, &key(*k)).is_some()));
    a.carry_ca_revocation(&good.to_pem()).unwrap();
    let plant = end_of(&a, &node, &key(1)).is_some();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(counted.is_empty() && !ended, "COUNTED: {counted:?} {ended}");
    assert!(plant, "plant: the genuine one");
}
