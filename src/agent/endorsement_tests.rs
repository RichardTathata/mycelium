//! **A node's key counts when the fleet's CA endorsed it, and ranks by when the CA first certified it**: at the fold that
//! gives keys their standing, and on a connection's first frame.
use super::*;
use crate::test_util::{alloc_port, endorsed};
use std::path::{Path, PathBuf};

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-endorse-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn started(dir: &Path, bootstrap: Vec<NodeId>) -> (NodeId, GossipAgent) {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = bootstrap;
    cfg.health_check_interval_secs = 60;
    cfg.reconnect_backoff_secs = 1;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.to_path_buf();
    cfg.tls = Some(tls);
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let a = GossipAgent::new(id.clone(), cfg);
    a.start().await.unwrap();
    (id, a)
}

fn key(seed: u8) -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
}

/// A certificate this fleet's CA signed for `node` over `sk`, first issued at `first` and issued at `issued`.
fn certificate(ca: &Path, node: &NodeId, sk: &ed25519_dalek::SigningKey, first: u64, issued: u64) -> Vec<u8> {
    use ed25519_dalek::pkcs8::EncodePrivateKey;
    let kp = rcgen::KeyPair::try_from(sk.to_pkcs8_der().unwrap().as_bytes()).unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    p.subject_alt_names = vec![
        rcgen::SanType::IpAddress(node.to_socket_addr().ip()),
        rcgen::SanType::URI(rcgen::string::Ia5String::try_from(format!("mycelium://{node}")).unwrap()),
    ];
    p.serial_number = Some(rcgen::SerialNumber::from(issued));
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(2099, 1, 1);
    p.custom_extensions = vec![crate::test_util::first_issue(first)];
    p.signed_by(&kp, &crate::test_util::fleet_issuer(ca)).unwrap().der().to_vec()
}

fn record_path(node: &NodeId, sk: &ed25519_dalek::SigningKey) -> String {
    super::revocation::cert_record_key(node, &sk.verifying_key().to_bytes())
}

async fn within(secs: u64, f: impl Fn() -> bool) -> bool {
    let t = std::time::Instant::now();
    while !f() {
        if t.elapsed() > std::time::Duration::from_secs(secs) {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    true
}

fn refused(a: &GossipAgent) -> u64 {
    a.task_ctx.identity_ledger.cert_refused.load(std::sync::atomic::Ordering::Relaxed)
}

fn put(a: &GossipAgent, path: String, value: Vec<u8>) {
    let _ = mycelium_core::ops::kv_set(&a.task_ctx, path.into(), value.into());
}

/// **A renewed old key does not outrank the key that replaced it.** The node's first key was certified, then replaced, and
/// the CA signed the first key's certificate again later. A thief who holds that key revokes the live one with it.
///
/// Seen failing first, when a key ranked by its certificate's serial: "REVOKED: by the key it replaced".
#[tokio::test]
async fn a_renewed_old_key_cannot_revoke_the_key_that_replaced_it() {
    let dir = fresh("rank");
    let (_, a) = started(&dir, vec![]).await;
    let node = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (old, live) = (key(1), key(2));
    let t = mycelium_core::sim_seam::wall_now_ms() - 1_000_000;
    let renewed = endorsed(&dir, &certificate(&dir, &node, &old, t, t + 2_000));
    let live_record = endorsed(&dir, &certificate(&dir, &node, &live, t + 1_000, t + 1_000));
    put(&a, record_path(&node, &live), live_record.clone());
    put(&a, record_path(&node, &old), renewed.clone());
    let (path, bytes) = crate::test_util::revocation_by(&node, a.task_ctx.tls.get().unwrap().fleet(), (&crate::test_util::secret_pair(&old), &renewed), (live.verifying_key().to_bytes(), &live_record), crate::RevocationKind::Stolen, 1);
    put(&a, path, bytes);
    super::revocation::refresh_through_for_test(&a.task_ctx);
    let trusted = a.task_ctx.trusted_keys(&node);
    let revoked = a.task_ctx.key_standing.is_revoked(&node, &live.verifying_key().to_bytes());
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(trusted.contains(&old.verifying_key().to_bytes()), "plant: the old key is known, by its renewed certificate");
    assert!(!revoked && trusted.contains(&live.verifying_key().to_bytes()), "REVOKED: by the key it replaced");
}

/// **A certificate the CA signed and did not endorse counts for nothing**, and is refused before the cap on a node's keys:
/// sixteen newer ones do not push out the real key.
///
/// Seen failing first: "PUSHED OUT".
#[tokio::test]
async fn unendorsed_certificates_do_not_push_out_a_real_key() {
    let dir = fresh("push");
    let (_, a) = started(&dir, vec![]).await;
    let node = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let real = key(3);
    let t = mycelium_core::sim_seam::wall_now_ms() - 1_000_000;
    put(&a, record_path(&node, &real), endorsed(&dir, &certificate(&dir, &node, &real, t, t)));
    super::revocation::refresh_through_for_test(&a.task_ctx);
    let before = a.task_ctx.trusted_keys(&node);
    for i in 0..16u8 {
        let sk = key(100 + i);
        put(&a, record_path(&node, &sk), certificate(&dir, &node, &sk, t + 1 + i as u64, t + 1 + i as u64));
    }
    let too_long = key(120);
    put(&a, record_path(&node, &too_long), vec![0x30; 200_000]);
    let counted = refused(&a);
    super::revocation::refresh_through_for_test(&a.task_ctx);
    super::revocation::refresh_through_for_test(&a.task_ctx);
    let after = a.task_ctx.trusted_keys(&node);
    let counted = refused(&a) - counted;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let real = real.verifying_key().to_bytes();
    assert_eq!(before, [real], "plant: the real key counts");
    assert!(after.contains(&real), "PUSHED OUT: by certificates nobody endorsed");
    assert_eq!(after, [real], "and none of them is trusted");
    // The identity watcher may have judged the first of them before the count was read.
    assert!((1..=17).contains(&counted), "each is counted once, however often it is judged: {counted}");
}

/// **At first contact a record without the CA's endorsement, or too long to be one, gives its key nothing, and costs the
/// connection nothing.** B relays, in this order, C's bad record, a write C signed, C's real record, and a second write. The
/// first write is refused as from a node not known, and the second is taken at once: no state pull runs in this test.
///
/// Seen failing first with the endorsement unread: the first write landed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_first_contact_only_an_endorsed_record_makes_a_key_count() {
    for case in ["unendorsed", "another key's endorsement", "too long"] {
        let dir = fresh("contact");
        let (ia, a) = started(&dir, vec![]).await;
        let (ib, b) = started(&dir, vec![ia.clone()]).await;
        let met = within(20, || !a.trusted_identity_keys(&ib).is_empty() && b.connected_peers().contains(&ia)).await;
        let c = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let sk = key(9);
        let now = mycelium_core::sim_seam::wall_now_ms();
        let cert = certificate(&dir, &c, &sk, now, now);
        let good = endorsed(&dir, &cert);
        let bad = match case {
            "unendorsed" => cert.clone(),
            "too long" => vec![0x30; 200_000],
            _ => [&cert[..], &endorsed(&dir, &certificate(&dir, &c, &key(10), now, now))[cert.len()..]].concat(),
        };
        let send = |msg| crate::framing::dispatch_gossip_try_send(&b.task_ctx.gossip_txs, msg, ib.id_hash(), crate::framing::ForwardHint::All, &b.task_ctx.kv_state.dropped_frames);
        let record = |value: Vec<u8>| {
            let mut u = crate::framing::make_gossip_update(&c, 1, record_path(&c, &sk).into(), value.into(), false, &b.task_ctx.hlc);
            u.sender = c.id_hash();
            crate::framing::WireMessage::Data(u)
        };
        let write = |k: &str| {
            let u = crate::framing::make_gossip_update(&c, 1, k.into(), bytes::Bytes::from_static(b"v"), false, &b.task_ctx.hlc);
            let sig = crate::tls::sign_bytes(&sk, &crate::framing::kv_signing_message(&crate::framing::canonical_sign_bytes(&u)));
            crate::framing::WireMessage::SignedData { update: u, signer: c.id_hash(), signature: (*sig.first_chunk().unwrap(), *sig.last_chunk().unwrap()) }
        };
        // One frame at a time: each goes by its key's own shard, so the order between two is not the order they were sent in.
        let unsigned = || a.task_ctx.transport_bounds.kv_unsigned_refused.load(std::sync::atomic::Ordering::Relaxed);
        let before = unsigned();
        send(record(bad));
        let turned_away = within(20, || unsigned() > before).await;
        send(write("first"));
        let _ = b.kv().set("fence".to_string(), b"v".to_vec());
        let fenced = within(20, || a.kv().get("fence").is_some()).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let (landed, trusted) = (a.kv().get("first").is_some(), a.trusted_identity_keys(&c));
        send(record(good));
        let known = within(5, || a.trusted_identity_keys(&c) == [sk.verifying_key().to_bytes()]).await;
        send(write("second"));
        let taken = within(5, || a.kv().get("second").is_some()).await;
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(met && fenced && turned_away, "{case}: setup: {met} {fenced} {turned_away}");
        assert!(!landed && trusted.is_empty(), "{case}: COUNTS: a key the CA did not endorse");
        assert!(known && taken, "{case}: and the endorsed record is taken after it: {known} {taken}");
    }
}

/// **A connection whose first frame is no record at all goes on**, and the writes behind it are taken when the sender is
/// known by its real record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bad_first_frame_does_not_cost_the_connection() {
    for len in [0usize, 700, 200_000] {
        let dir = fresh("first-frame");
        let (ia, a) = started(&dir, vec![]).await;
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        (cfg.bind_port, cfg.bootstrap_peers, cfg.health_check_interval_secs) = (port, vec![ia.clone()], 60);
        let mut tls = crate::TlsConfig::default();
        tls.auto_cert_dir = dir.clone();
        cfg.tls = Some(tls);
        let b = GossipAgent::new(id.clone(), cfg);
        b.task_ctx.identity_ledger.first_record_plant.store(Some(std::sync::Arc::new(vec![0x30; len])));
        b.start().await.unwrap();
        // B's own record still comes, as the write B makes of it at its start.
        let known = within(20, || !a.trusted_identity_keys(&id).is_empty()).await;
        let _ = b.kv().set("k".to_string(), b"v".to_vec());
        let lands = within(5, || a.kv().get("k").is_some()).await;
        let connected = b.connected_peers().contains(&ia);
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(known && lands && connected, "{len} bytes: {known} {lands} {connected}");
    }
}

/// **A member cannot date this node's next key.** It writes a record of its own making under this node's prefix, dated far
/// ahead; the CA did not make it, so the rotation does not start from its date.
///
/// Seen failing first: the new key was dated a year ahead, and every peer ignored its certificate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planted_record_does_not_date_the_next_rotation() {
    let dir = fresh("floor");
    let (id, a) = started(&dir, vec![]).await;
    let now = mycelium_core::sim_seam::wall_now_ms();
    let ahead = now + 365 * 86_400_000;
    let foreign = fresh("floor-ca");
    crate::mint_ca(&foreign).unwrap();
    let sk = key(11);
    put(&a, record_path(&id, &sk), endorsed(&foreign, &certificate(&foreign, &id, &sk, ahead, ahead)));
    let new = a.rotate_identity(std::time::Duration::from_millis(10)).await.unwrap();
    let record = a.kv().get(&super::revocation::cert_record_key(&id, &new)).unwrap();
    let first = mycelium_core::tls::NodeRecord::parse(&record).unwrap().first_issued_ms;
    a.shutdown().await;
    for d in [dir, foreign] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(first < now + 60_000, "DATED AHEAD: by a record this node's CA never made");
}

/// **A node that once ran with its clock ahead is believed as soon as the clock is right**, though its own store still holds the
/// record it published then, stamped a day ahead. Started again, it puts the record right over that stamp, and a rotation is
/// dated by the clock too.
///
/// Seen failing first, twice: with the key's date kept, and with the record in the store left standing for its later stamp.
#[cfg(not(feature = "sim"))]
#[tokio::test]
async fn a_node_whose_clock_once_ran_ahead_is_believed_again() {
    use mycelium_core::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
    let dir = fresh("ahead");
    let certs = dir.join("tls");
    let (ib, b) = started(&certs, vec![]).await;
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.reconnect_backoff_secs = 1;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = certs.clone();
    cfg.tls = Some(tls);
    let mut persistence = crate::config::PersistenceConfig::new(dir.join("data"));
    persistence.sync_mode = crate::config::SyncMode::Flush;
    cfg.persistence = Some(persistence);
    let ia = NodeId::new("127.0.0.1", port).unwrap();
    // Alone, its clock a day ahead.
    step(86_400_000);
    let a = GossipAgent::new(ia.clone(), cfg.clone());
    a.start().await.unwrap();
    let k0 = a.identity_public_key().unwrap();
    a.shutdown().await;
    drop(a);
    step(0);
    let path = super::revocation::cert_record_key(&ia, &k0);
    cfg.bootstrap_peers = vec![ib];
    let a = GossipAgent::new(ia.clone(), cfg);
    a.start().await.unwrap();
    let stamp = a.task_ctx.kv_state.store.pin().get(path.as_str()).map(|e| mycelium_core::hlc::physical_ms(e.timestamp));
    let believed = within(20, || b.trusted_identity_keys(&ia).contains(&k0)).await;
    let _ = a.kv().set("ahead/write".to_string(), b"v".to_vec());
    let k1 = a.rotate_identity(std::time::Duration::from_millis(200)).await.unwrap();
    let rotated = within(20, || b.trusted_identity_keys(&ia).contains(&k1)).await;
    let ahead = b.task_ctx.identity_ledger.cert_future.load(std::sync::atomic::Ordering::Relaxed);
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(stamp.is_some_and(|ms| ms > wall_now_ms() + 80_000_000), "setup: the store's stamp was a day ahead: {stamp:?}");
    assert!(believed, "NEVER BELIEVED: until the date its clock once said ({ahead} records dated ahead at the peer)");
    assert!(rotated, "NEVER BELIEVED: the key it rotated to");
}
