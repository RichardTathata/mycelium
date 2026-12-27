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
fn record_of(ca: &Path, node: &NodeId, sk: &SigningKey, issued: u64, until: i32) -> Vec<u8> {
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
    p.custom_extensions = vec![crate::test_util::first_issue(issued)];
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

/// **A pile of junk delays a genuine record and never hides it**, also when no key that signed one is known here: a fold checks so
/// many records for the first time and remembers what it found, so the next one goes on where it stopped.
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

/// **What a node ended before the theft stays ended** when the CA ends the key it did that with: an earlier key does not come
/// back to life with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ending_a_key_brings_back_none_that_it_ended_before() {
    let dir = fresh("before");
    let (_, a) = started(config(alloc_port(), &dir, vec![])).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let (old, next) = (record_of(&dir, &node, &key(1), T, 2099), record_of(&dir, &node, &key(2), T + 1_000, 2099));
    let cut_off = pack(T + 2_000, 0);
    put(&a, revocation_by(&node, fleet_of(&dir), (&secret_pair(&key(2)), &next), (public(&key(1)), &old), RevocationKind::Retired, cut_off));
    a.carry_ca_revocation(&by_ca(&dir, &node, &next, RevocationKind::Stolen, T + 5_000)).unwrap();
    // The thief ends another key that was there before the theft, and says so after it.
    let live = record_of(&dir, &node, &key(3), T + 500, 2099);
    put(&a, (revocation::cert_record_key(&node, &public(&key(3))), live.clone()));
    put(&a, revocation_by(&node, fleet_of(&dir), (&secret_pair(&key(2)), &next), (public(&key(3)), &live), RevocationKind::Stolen, pack(T + 9_000, 0)));
    let ends = [1, 2, 3].map(|k| end_of(&a, &node, &key(k)));
    // A node with no room for another stolen key is trusted by its newest key alone, and the ended one is not that.
    a.task_ctx.identity_ledger.saturated.pin().insert(node.clone());
    revocation::refresh_through_for_test(&a.task_ctx);
    let newest = a.task_ctx.trusted_keys(&node);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(ends[2], None, "ENDED: by a thief, after the theft");
    assert_eq!(newest, [public(&key(3))], "a full node's newest key");
    assert_eq!(ends[1].map(|e| e.stolen), Some(Some(pack(T + 5_000, 0))));
    assert_eq!(ends[0].map(|e| e.cut_off), Some(cut_off), "BACK: the key that was replaced before the theft");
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
