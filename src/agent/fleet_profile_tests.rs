//! **A node starts, reports and trusts by a 3.0 CA only**: `start()` and `doctor` refuse a 2.x CA or key in the same
//! words, before anything is written; and no key is trusted because a bare identity record carried it, under a first CA
//! as under any other.
use super::*;
use crate::test_util::alloc_port;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const OLD_CERT: &str = include_str!("../../mycelium-core/tests/fixtures/certs/2x/fleet/ca-cert.pem");
const OLD_KEY: &str = include_str!("../../mycelium-core/tests/fixtures/certs/2x/fleet/ca-key.pem");

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-fleet-start-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn over(dir: &Path) -> (NodeId, GossipConfig) {
    let port = alloc_port();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.to_path_buf();
    cfg.tls = Some(tls);
    (NodeId::new("127.0.0.1", port).unwrap(), cfg)
}

/// Every file under `dir` and what it holds, and every directory.
fn tree(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.push((path.clone(), None));
            all.extend(tree(&path));
        } else {
            all.push((path.clone(), Some(std::fs::read(&path).unwrap())));
        }
    }
    all.sort();
    all
}

/// **Every identity a node refuses to start with is refused before anything is written, and `doctor` says the same**: a
/// 2.x file, a CA with a half missing, and a certificate that is another node's, the CA's own or another key's. Each case
/// compares the whole directory before and after.
///
/// Seen failing first, by case: the 2.x ones started a node; `ca-cert.pem alone` started one over a CA of its own, the
/// fleet's certificate replaced; `another node's` and `the CA's own` certificate started one no peer believes; and the
/// rest were refused after the data directory was made, with nothing from `doctor`.
#[tokio::test]
async fn a_refused_identity_writes_nothing_and_doctor_says_the_same() {
    type Lay = fn(&Path, &NodeId, &mut crate::TlsConfig);
    fn put(path: &Path, bytes: impl AsRef<[u8]>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    /// A CA made elsewhere, its certificate in the node's directory, and `node`'s certificate and key named.
    fn issued(d: &Path, node: &NodeId, tls: &mut crate::TlsConfig) {
        crate::mint_ca(&d.join("ca")).unwrap();
        put(&d.join("tls/ca-cert.pem"), std::fs::read(d.join("ca/ca-cert.pem")).unwrap());
        let (cert, key) = crate::issue_node_cert(&d.join("ca"), node, &d.join("out")).unwrap();
        (tls.cert_pem, tls.key_pem) = (Some(cert), Some(key));
    }
    fn other() -> NodeId { NodeId::new("127.0.0.1", 1).unwrap() }
    let cases: Vec<(&str, Lay, &[&str])> = vec![
        ("a 2.x CA", |d, _, _| { put(&d.join("tls/ca-cert.pem"), OLD_CERT); put(&d.join("tls/ca-key.pem"), OLD_KEY); }, &["ca-cert.pem", "Mycelium 3.0", "§268"]),
        ("a 2.x node key", |d, id, _| {
            crate::mint_ca(&d.join("tls")).unwrap();
            put(&d.join("tls").join(format!("{}.key", id.as_str().replace([':', '.'], "_"))), [7u8; 32]);
        }, &[".key", "Mycelium 3.0", "§268"]),
        ("ca-cert.pem alone", |d, _, _| { crate::mint_ca(&d.join("tls")).unwrap(); std::fs::remove_file(d.join("tls/ca-key.pem")).unwrap(); },
            &["ca-cert.pem", "ca-key.pem", "tls issue --node", "cert_pem"]),
        ("ca-key.pem alone", |d, _, _| { crate::mint_ca(&d.join("tls")).unwrap(); std::fs::remove_file(d.join("tls/ca-cert.pem")).unwrap(); },
            &["ca-key.pem", "copy one back"]),
        ("a 2.x ca-key.pem alone", |d, _, _| put(&d.join("tls/ca-key.pem"), OLD_KEY), &["ca-key.pem", "Mycelium 3.0", "mycelium tls ca", "§268"]),
        ("a creation stopped between its files", |d, _, _| {
            crate::mint_ca(&d.join("tls")).unwrap();
            std::fs::rename(d.join("tls/ca-cert.pem"), d.join("tls/.cert.tmp-1")).unwrap();
        }, &["ca-key.pem", "interrupted", ".cert.tmp-1"]),
        ("another CA's key", |d, _, _| {
            crate::mint_ca(&d.join("tls")).unwrap();
            crate::mint_ca(&d.join("ca")).unwrap();
            std::fs::copy(d.join("ca/ca-key.pem"), d.join("tls/ca-key.pem")).unwrap();
        }, &["ca-key.pem", "ca-cert.pem", "another CA's"]),
        ("another node's certificate", |d, _, t| issued(d, &other(), t), &["127_0_0_1_1.cert.pem", "127.0.0.1:1", "tls issue --node"]),
        ("the CA's own certificate", |d, id, t| { issued(d, id, t); t.cert_pem = Some(d.join("ca/ca-cert.pem")); }, &["ca/ca-cert.pem", "a CA's certificate"]),
        ("another certificate's key", |d, id, t| {
            issued(d, id, t);
            t.key_pem = Some(crate::issue_node_cert(&d.join("ca"), id, &d.join("again")).unwrap().1);
        }, &[".cert.pem", "again", "not the key"]),
        ("another fleet's certificate", |d, id, t| {
            issued(d, id, t);
            crate::mint_ca(&d.join("ca2")).unwrap();
            put(&d.join("tls/ca-cert.pem"), std::fs::read(d.join("ca2/ca-cert.pem")).unwrap());
        }, &[".cert.pem", "was issued by", "tls/ca-cert.pem"]),
        ("cert_pem without key_pem", |d, id, t| { issued(d, id, t); t.key_pem = None; }, &["cert_pem", "key_pem"]),
        ("cert_pem naming no file", |d, id, t| { issued(d, id, t); t.cert_pem = Some(d.join("gone.pem")); }, &["gone.pem"]),
        ("a certificate nobody endorsed", |d, id, t| {
            issued(d, id, t);
            let cert = t.cert_pem.clone().unwrap();
            let text = std::fs::read_to_string(&cert).unwrap();
            put(&cert, &text[..text.find("-----BEGIN MYCELIUM").unwrap()]);
        }, &[".cert.pem", "MYCELIUM KEY ENDORSEMENT", "No peer would believe", "§274"]),
        ("another certificate's endorsement", |d, id, t| {
            issued(d, id, t);
            let (cert, again) = (t.cert_pem.clone().unwrap(), crate::issue_node_cert(&d.join("ca"), id, &d.join("again")).unwrap().0);
            let (text, other) = (std::fs::read_to_string(&cert).unwrap(), std::fs::read_to_string(again).unwrap());
            let at = |t: &str| t.find("-----BEGIN MYCELIUM").unwrap();
            put(&cert, [&text[..at(&text)], &other[at(&other)..]].concat());
        }, &[".cert.pem", "endorsement is not the fleet CA's"]),
        ("a key file with another second half", |d, id, t| {
            issued(d, id, t);
            let key = t.key_pem.clone().unwrap();
            let ed = mycelium_core::tls::key_file::PairKey::parse(&std::fs::read(&key).unwrap()).unwrap().ed25519().clone();
            put(&key, crate::test_util::node_key_file(&ed));
        }, &[".cert.pem", ".key.pem", "another ML-DSA-65 key"]),
        ("an issue list that cannot be read", |d, _, _| { crate::mint_ca(&d.join("tls")).unwrap(); put(&d.join("tls/issued.jsonl"), "notes\n"); },
            &["issued.jsonl", "line 1"]),
        ("key_pem naming no file", |d, id, t| { issued(d, id, t); t.key_pem = Some(d.join("gone.pem")); }, &["gone.pem"]),
        ("cert_pem and no CA certificate", |d, id, t| { issued(d, id, t); std::fs::remove_dir_all(d.join("tls")).unwrap(); }, &["ca-cert.pem", "pre-issued"]),
        ("ca_cert_pem and no key", |d, _, t| { crate::mint_ca(&d.join("ca")).unwrap(); t.ca_cert_pem = Some(d.join("ca/ca-cert.pem")); }, &["ca_cert_pem", "tls issue --node"]),
        ("two certificates in ca_cert_pem", |d, id, t| {
            issued(d, id, t);
            let pem = std::fs::read_to_string(d.join("ca/ca-cert.pem")).unwrap();
            put(&d.join("two.pem"), pem.repeat(2));
            t.ca_cert_pem = Some(d.join("two.pem"));
        }, &["two.pem", "holds 2 certificates"]),
    ];
    let mut wrong = Vec::new();
    for (case, lay, says) in cases {
        let dir = fresh("refused");
        let (id, mut cfg) = over(&dir.join("tls"));
        lay(&dir, &id, cfg.tls.as_mut().unwrap());
        let data = dir.join("data");
        cfg.persistence = Some(crate::config::PersistenceConfig::new(data.clone()));
        let t = cfg.tls.as_ref().unwrap();
        let named = |field: &str, p: &Option<PathBuf>| p.as_ref().map(|p| format!("{field} = {p:?}\n")).unwrap_or_default();
        std::fs::write(dir.join("node.toml"), format!(
            "bind_port = {}\n[tls]\nauto_cert_dir = {:?}\n{}{}{}[persistence]\nbase_path = {data:?}\n",
            cfg.bind_port, dir.join("tls"), named("ca_cert_pem", &t.ca_cert_pem), named("cert_pem", &t.cert_pem), named("key_pem", &t.key_pem),
        )).unwrap();
        let before = tree(&dir);
        let doctor = crate::doctor::run(Some(&dir.join("node.toml"))).refusal.map(|r| r.reason);
        let agent = GossipAgent::new(id, cfg);
        let started = agent.start().await;
        agent.shutdown().await;
        let after = tree(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        match started {
            Ok(_) => wrong.push(format!("{case}: STARTED")),
            Err(e) => {
                let e = e.to_string();
                wrong.extend(says.iter().filter(|s| !e.contains(**s)).map(|s| format!("{case}: does not say {s:?}: {e}")));
                if doctor.as_ref() != Some(&e) { wrong.push(format!("{case}: doctor says {doctor:?}, start() {e:?}")); }
            }
        }
        if after != before {
            let was: Vec<_> = before.iter().map(|f| &f.0).collect();
            let new: Vec<_> = after.iter().map(|f| &f.0).filter(|p| !was.contains(p)).collect();
            wrong.push(format!("{case}: WROTE: new {new:?}, or a file changed"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Seen failing first: B trusted the stranger's key for a node it had never seen, on the word of a record any member can
/// write, and would have accepted that node's writes and votes under it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_seen_first_in_a_bare_identity_record_has_no_trusted_key() {
    let dir = fresh("first-sight");
    let started = |boot: Vec<NodeId>| {
        let (id, mut cfg) = over(&dir.join("tls"));
        cfg.bootstrap_peers = boot;
        cfg.health_check_interval_secs = 1;
        cfg.health_check_max_jitter_ms = 1;
        let a = GossipAgent::new(id.clone(), cfg);
        async move { a.start().await.unwrap(); (id, a) }
    };
    let (ia, a) = started(vec![]).await;
    let (_, b) = started(vec![ia.clone()]).await;
    let wait = |f: &dyn Fn() -> bool| { let t = Instant::now(); while !f() { if t.elapsed() > Duration::from_secs(20) { return false; } std::thread::sleep(Duration::from_millis(20)); } true };
    assert!(wait(&|| !b.task_ctx.trusted_keys(&ia).is_empty()), "plant: B trusts A by A's certificate record");

    // A whole, well-formed record set for a node nobody has seen: its key signs its own history.
    let ghost = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let sk = ed25519_dalek::SigningKey::from_bytes(&[0x33; 32]);
    let key = sk.verifying_key().to_bytes();
    let proof = super::helpers::encode_identity_proof(&key, &mycelium_core::unenveloped::sign_identity_history(&sk, &super::helpers::parse_identity_keys(&key)));
    let put = |path: String, value: Vec<u8>| { let _ = a.kv().set(path, value); };
    put(format!("sys/identity-signed/{ghost}"), super::helpers::encode_sealed_identity(&key, &proof));
    put(format!("sys/identity-proof/{ghost}"), proof);
    put(format!("sys/identity/{ghost}"), key.to_vec());
    assert!(wait(&|| b.kv().get(&format!("sys/identity/{ghost}")).is_some()), "the records reach B");
    super::revocation::refresh_through_for_test(&b.task_ctx);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let trusted = b.trusted_identity_keys(&ghost);
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(trusted.is_empty(), "TRUSTED: a key from a bare identity record");
}

/// Two nodes of one fleet, not started; each dials the other when `both`, else the second dials the first. No state sync
/// runs within a test's length, so what one learns of the other comes with the connection.
fn pair(dir: &Path, both: bool) -> [(NodeId, GossipAgent); 2] {
    let (mut a, mut b) = (over(&dir.join("tls")), over(&dir.join("tls")));
    b.1.bootstrap_peers = vec![a.0.clone()];
    if both {
        a.1.bootstrap_peers = vec![b.0.clone()];
    }
    [a, b].map(|(id, mut cfg)| {
        cfg.health_check_interval_secs = 60;
        cfg.reconnect_backoff_secs = 1;
        (id.clone(), GossipAgent::new(id, cfg))
    })
}

async fn within(secs: u64, f: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    while !f() {
        if t.elapsed() > Duration::from_secs(secs) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    true
}

/// Hold `x`'s judging of certificate records until the answer is set, as a busy host would for a moment.
fn hold_judging(x: &GossipAgent) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let judging = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let go = std::sync::Arc::clone(&judging);
    x.task_ctx.identity_ledger.fold_plant.store(Some(std::sync::Arc::new(Box::new(move || {
        // In place: a task waiting on this worker's queue would otherwise wait with it, the test's own among them.
        tokio::task::block_in_place(|| {
            let t = Instant::now();
            while !go.load(std::sync::atomic::Ordering::SeqCst) && t.elapsed() < Duration::from_secs(40) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }))));
    judging
}

fn refused_as_revoked(x: &GossipAgent) -> u64 {
    x.task_ctx.transport_bounds.kv_revoked_key_refused.load(std::sync::atomic::Ordering::Relaxed)
}

/// **A key this node has judged no certificate for is not a revoked one, and a frame refused for it may come again.** A
/// holds a key for C from C's identity record alone, as it does at first contact and after a rotation, and B passes on a
/// frame C signed. It is refused, and not counted or reported as signed by a revoked key: C never revoked any. Then C's
/// certificate record comes, and the same frame by a second path is taken.
///
/// Seen failing first, each: the frame was counted in `kv_revoked_key_refused`; a reader of knowledge records was told that C
/// had revoked its key; and the second copy was dropped as a duplicate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_not_judged_yet_is_unknown_and_not_revoked() {
    let dir = fresh("unjudged");
    let [(ia, a), (ib, b)] = pair(&dir, false);
    a.start().await.unwrap();
    b.start().await.unwrap();
    let met = within(20, || !a.trusted_identity_keys(&ib).is_empty() && b.connected_peers().contains(&ia)).await;

    let ic = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let sk = ed25519_dalek::SigningKey::from_bytes(&[0x35; 32]);
    let vk = sk.verifying_key().to_bytes();
    let proof = super::helpers::encode_identity_proof(&vk, &mycelium_core::unenveloped::sign_identity_history(&sk, &super::helpers::parse_identity_keys(&vk)));
    let _ = b.kv().set(format!("sys/identity-signed/{ic}"), super::helpers::encode_sealed_identity(&vk, &proof));
    let held = within(20, || a.task_ctx.peer_keys.pin().get(&ic).is_some_and(|k| k.contains(&vk))).await;

    let update = crate::framing::make_gossip_update(&ic, 1, "by-c".into(), bytes::Bytes::from_static(b"v"), false, &b.task_ctx.hlc);
    let nonce = update.nonce;
    let signature = mycelium_core::unenveloped::sign_kv_update(&sk, &update);
    let frame = crate::framing::WireMessage::SignedData { update, signer: ic.id_hash(), signature };
    let send = || crate::framing::dispatch_gossip_try_send(&b.task_ctx.gossip_txs, frame.clone(), ib.id_hash(), crate::framing::ForwardHint::All, &b.task_ctx.kv_state.dropped_frames);
    send();
    let _ = b.kv().set("fence".to_string(), b"v".to_vec());
    let fenced = within(20, || a.kv().get("fence").is_some()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let refused = a.kv().get("by-c").is_none();
    let (counted, marked) = (refused_as_revoked(&a), a.task_ctx.seen.contains(a.task_ctx.seen.signed_entry(nonce, ic.id_hash(), &signature)));
    #[cfg(feature = "compliance")]
    let said = a.knowledge_member_keys().get(&ic).cloned().unwrap_or_default();

    let der = crate::test_util::certified(&dir.join("tls"), &ic, vk);
    let hex: String = vk.iter().map(|b| format!("{b:02x}")).collect();
    let _ = b.kv().set(format!("sys/identity-cert/{ic}/{hex}"), der);
    let judged = within(20, || a.trusted_identity_keys(&ic).contains(&vk)).await;
    send();
    let taken = within(5, || a.kv().get("by-c").is_some()).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && held && fenced && refused && judged, "setup: {met} {held} {fenced} {refused} {judged}");
    assert_eq!(counted, 0, "REVOKED: counted for a key nobody revoked");
    #[cfg(feature = "compliance")]
    assert!(said.revoked.is_empty() && said.retained.is_empty(), "nor told to a reader of knowledge records: {said:?}");
    assert!(!marked && taken, "DROPPED AS SEEN: marked {marked}, taken {taken}");
}

/// The other door for the same mistake: a sealed identity record, sent unsigned, whose signer this node has judged no
/// certificate for. It is refused as an unsigned frame, for a node never seen and for one whose other key is certified (a
/// rotation, its new certificate not here yet), and in neither case as signed by a revoked key.
///
/// Seen failing first for the certified node; with the rule for a node never seen taken out, that half fails too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sealed_identity_under_an_unjudged_key_is_refused_and_not_as_revoked() {
    let dir = fresh("sealed-unjudged");
    let [(ia, a), (_, b)] = pair(&dir, false);
    a.start().await.unwrap();
    b.start().await.unwrap();
    let met = within(20, || !b.trusted_identity_keys(&ia).is_empty() && !a.peers().is_empty()).await;
    let sk = ed25519_dalek::SigningKey::from_bytes(&[0x34; 32]);
    let key = sk.verifying_key().to_bytes();
    let proof = super::helpers::encode_identity_proof(&key, &mycelium_core::unenveloped::sign_identity_history(&sk, &super::helpers::parse_identity_keys(&key)));
    let sealed = super::helpers::encode_sealed_identity(&key, &proof);
    let bounds = &b.task_ctx.transport_bounds;
    let mut seen = Vec::new();
    for owner in [NodeId::new("127.0.0.1", alloc_port()).unwrap(), ia.clone()] {
        let before = (bounds.kv_unsigned_refused.load(std::sync::atomic::Ordering::Relaxed), refused_as_revoked(&b));
        let arrived = within(20, || {
            let mut u = crate::framing::make_gossip_update(&a.node_id, 1, format!("sys/identity-signed/{owner}").into(), sealed.clone().into(), false, &a.task_ctx.hlc);
            u.sender = owner.id_hash();
            crate::framing::dispatch_gossip_try_send(&a.task_ctx.gossip_txs, crate::framing::WireMessage::Data(u), a.node_id.id_hash(), crate::framing::ForwardHint::All, &a.task_ctx.kv_state.dropped_frames);
            bounds.kv_unsigned_refused.load(std::sync::atomic::Ordering::Relaxed) > before.0 || refused_as_revoked(&b) > before.1
        }).await;
        seen.push((owner == ia, arrived, refused_as_revoked(&b) - before.1));
    }
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met, "setup: B trusts A");
    assert_eq!(seen, [(false, true, 0), (true, true, 0)], "(certified under another key, refused, REVOKED)");
}

/// **The hand-over of the certificate record** (`revocation::own_certificate_frame`): B starts while A is down, so the frame
/// B published its record in is lost. When A is up B dials it, and with no state sync in reach A comes to trust B from that
/// connection alone. Fails with the hand-over taken out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_certificate_record_is_handed_over_on_the_connection() {
    let dir = fresh("hand-over");
    let [(_, a), (ib, b)] = pair(&dir, false);
    b.start().await.unwrap();
    let lost = within(20, || b.system_stats().dropped_frames > 0).await;
    a.start().await.unwrap();
    let handed = within(20, || {
        let _ = b.kv().set("dial".to_string(), b"v".to_vec());
        !a.trusted_identity_keys(&ib).is_empty()
    }).await;
    // Counted for a record that came as a frame of its own, and never for one a state pull brought.
    let framed = a.task_ctx.transport_bounds.kv_identity_exempt.load(std::sync::atomic::Ordering::Relaxed);
    let _ = b.kv().set("after".to_string(), b"v".to_vec());
    let lands = within(10, || a.kv().get("after").is_some()).await;
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(lost, "setup: B's first frames reached nobody");
    assert!(handed && framed > 0, "NOT HANDED OVER: no certificate record came with the connection");
    assert!(lands, "and then a signed write lands at once");
}

/// Two hand-overs of one record are two frames: neither has a nonce made from the record, which any member holds and
/// could send first. Seen failing first: the second was the first's nonce again.
#[tokio::test]
async fn a_handed_over_record_goes_under_a_fresh_nonce_and_to_that_peer_alone() {
    let dir = fresh("nonce");
    let (id, cfg) = over(&dir.join("tls"));
    let a = GossipAgent::new(id, cfg);
    a.start().await.unwrap();
    let mut sent = Vec::new();
    for _ in 0..2 {
        let frame = super::revocation::own_certificate_frame(&a.task_ctx).expect("a started node has its record");
        match mycelium_core::codec::decode_wire(&frame).unwrap() {
            crate::framing::WireMessage::Data(u) => sent.push((u.nonce, u.ttl)),
            other => panic!("{other:?}"),
        }
    }
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_ne!(sent[0].0, sent[1].0, "PREDICTABLE: one nonce for the record's life");
    assert!(sent.iter().all(|s| s.1 == 1), "to this peer and no further");
}

/// Both nodes dial at once, over and over: each comes to trust the other, writes land both ways, and nothing is counted as
/// revoked or as another fleet's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_sides_dialling_at_once_come_to_trust_each_other() {
    for round in 0..5 {
        let dir = fresh("both-dial");
        crate::mint_ca(&dir.join("tls")).unwrap();
        let [(ia, a), (ib, b)] = pair(&dir, true);
        let (ra, rb) = tokio::join!(a.start(), b.start());
        ra.unwrap();
        rb.unwrap();
        let trust = within(20, || !a.trusted_identity_keys(&ib).is_empty() && !b.trusted_identity_keys(&ia).is_empty()).await;
        let _ = (a.kv().set("from/a".to_string(), b"v".to_vec()), b.kv().set("from/b".to_string(), b"v".to_vec()));
        let land = within(10, || a.kv().get("from/b").is_some() && b.kv().get("from/a").is_some()).await;
        let counts = (refused_as_revoked(&a), refused_as_revoked(&b));
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(trust && land, "round {round}: {trust} {land}");
        assert_eq!(counts, (0, 0), "round {round}: REVOKED");
    }
}

/// B rotates its key while A is meeting it: A ends with B's new key, B's writes land, and neither key is ever counted as
/// revoked, because neither was.
#[cfg(feature = "compliance")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_rotated_during_first_contact_is_learned_and_not_counted_as_revoked() {
    for wait_ms in [0, 5, 20, 60, 150] {
        let dir = fresh("rotate-first");
        let [(_, a), (ib, b)] = pair(&dir, true);
        a.start().await.unwrap();
        b.start().await.unwrap();
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        let new = b.rotate_identity(Duration::from_millis(50)).await.unwrap();
        for i in 0..20 {
            let _ = b.kv().set(format!("during/{i}"), b"v".to_vec());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let learned = within(20, || a.trusted_identity_keys(&ib).contains(&new)).await;
        let _ = b.kv().set("after".to_string(), b"v".to_vec());
        let lands = within(10, || a.kv().get("after").is_some()).await;
        let counts = (refused_as_revoked(&a), refused_as_revoked(&b));
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(learned && lands, "rotated after {wait_ms} ms: learned {learned}, lands {lands}");
        assert_eq!(counts, (0, 0), "rotated after {wait_ms} ms: REVOKED");
    }
}

/// **What a node writes right behind its certificate record is taken**, however long the peer takes to judge that record.
/// A frame refused as from an unknown signer is not sent again, and its nonce is marked, so it comes only with A's next
/// state pull. A pulls when B joins its peers and then once in 30 s at the defaults these two run with; the writes here are
/// made just after that first pull, which `marker` shows, and while A's judging still waits.
///
/// Seen failing first: refused, and landed with the next pull, 30 s later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_right_behind_the_signers_record_is_taken() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = fresh("right-behind");
    let [a, b] = [0, 1].map(|_| over(&dir.join("tls")));
    let (ia, ib) = (a.0.clone(), b.0.clone());
    let a = GossipAgent::new(a.0, { let mut c = a.1; c.reconnect_backoff_secs = 1; c });
    let b = GossipAgent::new(b.0, { let mut c = b.1; c.reconnect_backoff_secs = 1; c.bootstrap_peers = vec![ia.clone()]; c });
    a.start().await.unwrap();
    let judging = hold_judging(&a);
    b.start().await.unwrap();
    let _ = b.kv().set("marker".to_string(), b"v".to_vec());
    // Where frames are refused, `marker` comes by the pull; where they wait for the judging, it waits with them.
    let pulled = within(8, || a.kv().get("marker").is_some()).await;
    let unjudged = a.trusted_identity_keys(&ib).is_empty();
    let t = Instant::now();
    for i in 0..20 {
        let _ = b.kv().set(format!("first/{i}"), b"v".to_vec());
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    judging.store(true, SeqCst);
    let landed = within(60, || (0..20).all(|i| a.kv().get(&format!("first/{i}")).is_some())).await;
    let took = t.elapsed();
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(unjudged && landed, "setup: {unjudged} {landed} (pulled first: {pulled})");
    assert!(took < Duration::from_secs(5), "LATE: the first writes landed after {took:?}");
}

/// **A frame refused before its signer's key is trusted is no duplicate when it comes again**, also when this node holds some
/// other key for that signer from a bare identity record, which any member can write.
///
/// Seen failing first: refused as a bad signature and marked, so the second copy was dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frame_refused_before_its_signer_is_trusted_is_taken_when_it_comes_again() {
    for held in [None, Some([9u8; 32])] {
        let dir = fresh("again");
        let [(ia, a), (ib, b)] = pair(&dir, false);
        a.start().await.unwrap();
        b.start().await.unwrap();
        let met = within(20, || !a.trusted_identity_keys(&ib).is_empty() && b.peer_writers.pin().contains_key(&ia)).await;
        let ix = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        if let Some(key) = held {
            a.task_ctx.peer_keys.pin().insert(ix.clone(), vec![key]);
        }
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]);
        let vk = sk.verifying_key().to_bytes();
        let u = crate::framing::make_gossip_update_stamped(&ix, 3, "again/x".into(), bytes::Bytes::from_static(b"v"), false, b.task_ctx.hlc.tick());
        let (nonce, signature) = (u.nonce, mycelium_core::unenveloped::sign_kv_update(&sk, &u));
        let write = mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::SignedData { signer: ix.id_hash(), update: u, signature });
        let send = |frame: bytes::Bytes| {
            let _ = b.peer_writers.pin().get(&ia).expect("a writer").tx.try_send_counted("test", frame);
        };
        send(write.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        let marked = a.task_ctx.seen.contains(a.task_ctx.seen.signed_entry(nonce, ix.id_hash(), &signature));
        let record = crate::test_util::certified(&dir.join("tls"), &ix, vk);
        let mut r = crate::framing::make_gossip_update_stamped(&ix, 1, super::revocation::cert_record_key(&ix, &vk).into(), record.into(), false, b.task_ctx.hlc.tick());
        r.sender = ix.id_hash();
        send(mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Data(r)));
        let trusted = within(10, || a.trusted_identity_keys(&ix).contains(&vk)).await;
        send(write);
        let taken = within(5, || a.kv().get("again/x").is_some()).await;
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(met && trusted, "setup: {met} {trusted}");
        assert!(!marked && taken, "DROPPED: holding {held:?} for the signer: marked {marked}, the second copy taken {taken}");
    }
}

/// **What follows a node's certificate record finds its key trusted, also on a second connection.** A node opens two to a peer
/// at once, its data connection and its control lane, and each begins with the record: while the first copy is judged, the
/// second's reader waits for the outcome before it reads on. Here B brings X's record, and D brings it again and a signal
/// behind it.
///
/// Seen failing first: the signal was handed over with X's key not trusted yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_copy_of_a_record_waits_for_the_first_ones_judging() {
    let dir = fresh("two-connections");
    let [a, b, d] = [0; 3].map(|_| over(&dir.join("tls")));
    let (ia, ib, id) = (a.0.clone(), b.0.clone(), d.0.clone());
    let a = GossipAgent::new(a.0, a.1);
    let [b, d] = [b, d].map(|(i, mut c)| {
        c.bootstrap_peers = vec![ia.clone()];
        GossipAgent::new(i, c)
    });
    a.start().await.unwrap();
    b.start().await.unwrap();
    d.start().await.unwrap();
    let met = within(20, || [&ib, &id].iter().all(|n| !a.trusted_identity_keys(n).is_empty()) && [&b, &d].iter().all(|n| n.peer_writers.pin().contains_key(&ia))).await;
    let mut signals = a.mesh().signal_rx("test.behind");
    let ix = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let vk = ed25519_dalek::SigningKey::from_bytes(&[0x47; 32]).verifying_key().to_bytes();
    let record = crate::test_util::certified(&dir.join("tls"), &ix, vk);
    let path = super::revocation::cert_record_key(&ix, &vk);
    let stamp = b.task_ctx.hlc.tick();
    let send = |from: &GossipAgent| {
        let mut u = crate::framing::make_gossip_update_stamped(&ix, 1, path.as_str().into(), record.clone().into(), false, stamp);
        u.sender = ix.id_hash();
        let frame = mycelium_core::codec::wire_to_bytes(&crate::framing::WireMessage::Data(u));
        let _ = from.peer_writers.pin().get(&ia).expect("a writer").tx.try_send_counted("test", frame);
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let go = hold_judging(&a);
    send(&b);
    let applied = within(10, || a.kv().get(&path).is_some()).await;
    send(&d);
    let _ = d.mesh().emit("test.behind", crate::SignalScope::Individual(ia.clone()), bytes::Bytes::from_static(b"s"));
    let release = std::sync::Arc::clone(&go);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        release.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let came = tokio::time::timeout(Duration::from_secs(10), signals.recv()).await.is_ok_and(|s| s.is_some());
    let trusted = a.trusted_identity_keys(&ix).contains(&vk);
    for n in [a, b, d] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && applied && came, "setup: {met} {applied} {came}");
    assert!(trusted, "TOO EARLY: the signal behind the record was read before its key was judged");
}

/// How often `x` judges certificate records from now on: one count for each pass, whoever runs it.
fn count_judgings(x: &GossipAgent) -> std::sync::Arc<std::sync::atomic::AtomicU64> {
    let n = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let count = std::sync::Arc::clone(&n);
    x.task_ctx.identity_ledger.fold_plant.store(Some(std::sync::Arc::new(Box::new(move || { count.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }))));
    n
}

/// **A member cannot make a node judge over and over by sending one record again.** The record is genuine and its key stays
/// untrusted, because the store holds a later delete marker for it, or because it is dated ahead of this node's clock; each
/// copy has a nonce of its own.
///
/// Seen failing first: every copy started a judging of the whole fleet on the connection's reader.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_sent_again_and_again_is_judged_once() {
    for case in ["deleted", "dated ahead"] {
        let dir = fresh("replayed");
        let [(ia, a), (ib, b)] = pair(&dir, false);
        a.start().await.unwrap();
        b.start().await.unwrap();
        let met = within(20, || !a.trusted_identity_keys(&ib).is_empty() && b.connected_peers().contains(&ia)).await;
        let ic = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let vk = ed25519_dalek::SigningKey::from_bytes(&[0x36; 32]).verifying_key().to_bytes();
        let ahead = if case == "deleted" { 0 } else { mycelium_core::sim_seam::wall_now_ms() + 3_600_000 };
        let record = mycelium_core::tls::issue_node_cert_for_key(&dir.join("tls"), &ic, &crate::test_util::pair_with(vk), None, ahead).unwrap();
        let path = super::revocation::cert_record_key(&ic, &vk);
        let old_stamp = b.task_ctx.hlc.tick();
        if case == "deleted" {
            let _ = b.kv().set(path.clone(), b"x".to_vec());
            assert!(within(20, || a.kv().get(&path).is_some()).await);
            let _ = b.kv().delete(path.clone());
            assert!(within(20, || a.kv().get(&path).is_none()).await);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let judged = count_judgings(&a);
        let taken = || a.task_ctx.transport_bounds.kv_identity_exempt.load(std::sync::atomic::Ordering::Relaxed);
        let before = taken();
        for _ in 0..200 {
            let mut u = crate::framing::make_gossip_update_stamped(&ic, 1, path.as_str().into(), record.clone().into(), false, old_stamp);
            u.sender = ic.id_hash();
            crate::framing::dispatch_gossip_try_send(&b.task_ctx.gossip_txs, crate::framing::WireMessage::Data(u), ib.id_hash(), crate::framing::ForwardHint::All, &b.task_ctx.kv_state.dropped_frames);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let read = within(20, || taken() - before >= 150).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let judged = judged.load(std::sync::atomic::Ordering::Relaxed);
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert!(met && read, "{case}: setup: {met} {read}");
        // One for the record, and the identity watcher's own for the store's one change.
        assert!(judged <= 4, "{case}: JUDGED {judged} times for one record");
    }
}

/// **A node that joins is known where its first writes are heard.** X meets R, and cannot dial C, so C hears X's writes from
/// R alone. X published its record when it knew nobody, so what R has of it is the first frame of X's connection. R passes X's record on ahead of them.
///
/// Seen failing first: R kept the record to itself, C refused the writes, and they came with a state pull up to 30 s later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_record_is_passed_on_ahead_of_the_writes_behind_it() {
    let dir = fresh("passed-on");
    let mk = |boot: Vec<NodeId>, tick: u64| {
        let (id, mut cfg) = over(&dir.join("tls"));
        cfg.bootstrap_peers = boot;
        cfg.reconnect_backoff_secs = 1;
        cfg.health_check_interval_secs = tick;
        // No jitter, or a first tick at random within half a minute brings a pull inside the test's time.
        cfg.health_check_max_jitter_ms = 1;
        cfg.peer_eviction_intervals = 30;
        (id.clone(), GossipAgent::new(id, cfg))
    };
    let (ir, r) = mk(vec![], 1);
    r.start().await.unwrap();
    // Every tick pulls from a member: C's is a minute, or a pull would bring what was not passed on.
    let (ic, c) = mk(vec![ir.clone()], 60);
    c.start().await.unwrap();
    let met = within(30, || !r.trusted_identity_keys(&ic).is_empty() && !c.trusted_identity_keys(&ir).is_empty()
        && r.connected_peers().contains(&ic) && c.connected_peers().contains(&ir)).await;
    // C pulls from R when R joins its peers.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (ix, x) = mk(vec![], 1);
    let to_c = mycelium_core::writer::test_dial_key(&x.kv_state.dropped_frames, &ic.to_string());
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().insert(to_c.clone(), 600_000);
    x.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    x.task_ctx.peers.pin().insert(ir.clone(), mycelium_core::sim_seam::mono_instant());
    let known = within(30, || !r.trusted_identity_keys(&ix).is_empty() && x.connected_peers().contains(&ir)).await;
    let t = Instant::now();
    for i in 0..5 {
        let _ = x.kv().set(format!("first/{i}"), b"v".to_vec());
    }
    let has = |g: &GossipAgent| (0..5).all(|i| g.kv().get(&format!("first/{i}")).is_some());
    let at_r = within(10, || has(&r)).await;
    let at_c = within(60, || has(&c)).await;
    let took = t.elapsed();
    let trusted = !c.trusted_identity_keys(&ix).is_empty();
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&to_c);
    for n in [x, c, r] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && known && at_r && at_c, "setup: {met} {known} {at_r} {at_c}");
    assert!(took < Duration::from_secs(4) && trusted, "LATE: X's first writes reached C after {took:?}");
}

/// **A record passed on and lost comes with the next state pull, and so do the writes refused without it.** A connection that
/// failed a moment ago drops what it is given until it may dial again, and passing a record on has no second try. Here C
/// loses the one R passed on; X cannot reach C itself.
#[cfg(feature = "test-frame-filter")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_passed_on_record_that_is_lost_comes_with_the_next_pull() {
    use mycelium_core::store::FrameView;
    let dir = fresh("passed-on-lost");
    let mk = |boot: Vec<NodeId>| {
        let (id, mut cfg) = over(&dir.join("tls"));
        cfg.bootstrap_peers = boot;
        cfg.reconnect_backoff_secs = 1;
        cfg.health_check_interval_secs = 1;
        cfg.peer_eviction_intervals = 5;
        (id.clone(), GossipAgent::new(id, cfg))
    };
    let (ir, r) = mk(vec![]);
    r.start().await.unwrap();
    let (ic, c) = mk(vec![ir.clone()]);
    c.start().await.unwrap();
    let met = within(30, || r.connected_peers().contains(&ic) && c.connected_peers().contains(&ir) && !c.trusted_identity_keys(&ir).is_empty()).await;
    let (ix, x) = mk(vec![ir.clone()]);
    let lost = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (count, of_x) = (std::sync::Arc::clone(&lost), format!("{}{ix}/", crate::signal::kv_ns::IDENTITY_CERT));
    c.task_ctx.kv_state.frame_filter.pin().insert(1, std::sync::Arc::new(move |v: &FrameView<'_>| {
        let hit = matches!(v, FrameView::Kv { key, .. } if key.starts_with(&of_x));
        count.fetch_add(u64::from(hit), std::sync::atomic::Ordering::Relaxed);
        hit
    }));
    let to_c = mycelium_core::writer::test_dial_key(&x.kv_state.dropped_frames, &ic.to_string());
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().insert(to_c.clone(), 600_000);
    x.start().await.unwrap();
    let dropped = within(20, || !r.trusted_identity_keys(&ix).is_empty() && lost.load(std::sync::atomic::Ordering::Relaxed) > 0).await;
    let _ = x.kv().set("first".to_string(), b"v".to_vec());
    let at_r = within(10, || r.kv().get("first").is_some()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let unknown = c.trusted_identity_keys(&ix).is_empty();
    c.task_ctx.kv_state.frame_filter.pin().remove(&1);
    let healed = within(30, || c.kv().get("first").is_some() && !c.trusted_identity_keys(&ix).is_empty()).await;
    mycelium_core::writer::TEST_CONNECT_PAUSE_FROM_MS.pin().remove(&to_c);
    for n in [x, c, r] {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met && dropped && at_r && unknown, "setup: {met} {dropped} {at_r} {unknown}");
    assert!(healed, "LOST: neither X's key nor its write reached C with a pull");
}

/// Serve `kind` at `p`: each call that passes the receive boundary is counted and answered with `answer`.
#[cfg(feature = "gateway")]
fn serve_counted(p: &GossipAgent, kind: &'static str, answer: &'static [u8]) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let ran = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (counted, ctx, mut rx) = (std::sync::Arc::clone(&ran), std::sync::Arc::clone(&p.task_ctx), p.service().rpc_rx(kind));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            answer_as_sent(&ctx, &req, answer);
        }
    });
    ran
}

/// A call by `g` for alice, as every door that dispatches makes it: what came back, or the error's name.
#[cfg(feature = "gateway")]
async fn call_for_alice(g: &GossipAgent, to: &NodeId, kind: &'static str, within: Duration) -> String {
    let alice = super::gateway_caller::ResolvedPrincipal { principal: "oidc:idp/alice".into(), scopes: vec![], subject_token: None };
    match super::gateway_caller::gateway_rpc_call(&g.task_ctx, Some(&alice), to.clone(), kind.into(), bytes::Bytes::from_static(b"go"), within).await {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => format!("{e:?}"),
    }
}

/// **A gateway's first call to a provider that has just joined is served** (#753), with SWIM and without. The provider joins through a third node,
/// and the gateway calls the moment it knows it for one it may send to: the call can cross the third node before the
/// provider has pulled the gateway's certificate record, and the third node has to have listed the provider by then, or nobody knows a way to it.
///
/// Seen failing first: refused `unknown_signer` in about half the rounds; and lost, where the third node listed the provider at SWIM's next period only.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_gateways_first_call_to_a_provider_that_has_just_joined_is_served() {
    for swim in [true, false] {
        let dir = fresh("first-call");
        let mk = |boot: Vec<NodeId>| {
            let (id, mut cfg) = over(&dir.join("tls"));
            cfg.bootstrap_peers = boot;
            cfg.reconnect_backoff_secs = 1;
            cfg.swim_failure_detector = swim;
            (id.clone(), GossipAgent::new(id, cfg))
        };
        let (ir, r) = mk(vec![]);
        let (_, g) = mk(vec![ir.clone()]);
        r.start().await.unwrap();
        g.start().await.unwrap();
        let met = within(20, || r.connected_peers().contains(g.node_id()) && g.connected_peers().contains(&ir)).await;
        let mut answers = Vec::new();
        let mut joined = Vec::new();
        for _ in 0..6 {
            let (ip, p) = mk(vec![ir.clone()]);
            let ran = serve_counted(&p, "first.call", b"served");
            p.start().await.unwrap();
            let known = within(20, || super::gateway_caller::gateway_sends_to(&g.task_ctx, &ip)).await;
            let answer = call_for_alice(&g, &ip, "first.call", Duration::from_secs(20)).await;
            answers.push((known, answer, ran.load(std::sync::atomic::Ordering::SeqCst)));
            joined.push(p);
        }
        for n in joined.into_iter().chain([g, r]) {
            n.shutdown().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(met, "setup");
        assert_eq!(answers, vec![(true, "served".to_string(), 1); 6], "SWIM {swim}");
    }
}

/// **What sending a call again may do, and what it may not** (#753). A provider that comes to trust the gateway's key a
/// moment later serves the call, once. One that never does, as for a key the gateway revoked, refuses it still, soon, and
/// runs nothing. And a handler that **ran** the call and answers with the refusal's own bytes does not get it twice: the
/// same signed envelope is sent again, which a provider admits once, and the gateway answers that it does not know.
///
/// Seen failing first: the first was refused.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_refused_for_an_unknown_signer_is_sent_again_and_never_run_twice() {
    use std::sync::atomic::Ordering::SeqCst;
    let dir = fresh("sent-again");
    let [(ig, g), (ip, p)] = pair(&dir, false);
    let (ran, forged) = (serve_counted(&p, "late.key", b"served"), serve_counted(&p, "forged.refusal", UNKNOWN_SIGNER));
    g.start().await.unwrap();
    p.start().await.unwrap();
    let met = within(20, || super::gateway_caller::gateway_sends_to(&g.task_ctx, &ip) && !p.trusted_identity_keys(&ig).is_empty()
        && g.connected_peers().contains(&ip)).await;
    let not_learned = format!("{ip} {ig}");
    let hook = &super::gateway_caller::TEST_KEYS_NOT_LEARNED;

    hook.pin().insert(not_learned.clone());
    let learns = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        hook.pin().remove(&not_learned);
    };
    let (late, ()) = tokio::join!(call_for_alice(&g, &ip, "late.key", Duration::from_secs(20)), learns);
    let ran_late = ran.load(SeqCst);

    let as_forged = call_for_alice(&g, &ip, "forged.refusal", Duration::from_secs(3)).await;
    let ran_forged = forged.load(SeqCst);

    hook.pin().insert(not_learned.clone());
    let t = Instant::now();
    let never = call_for_alice(&g, &ip, "late.key", Duration::from_secs(20)).await;
    let took = t.elapsed();
    let ran_never = ran.load(SeqCst) - ran_late;
    hook.pin().remove(&not_learned);
    g.shutdown().await;
    p.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met, "setup");
    assert_eq!((late.as_str(), ran_late), ("served", 1), "a key learned a moment later");
    assert_eq!((as_forged.as_str(), ran_forged), ("Rpc(Timeout)", 1), "RUN TWICE, or reported as not run");
    assert!(never.contains("unknown_signer") && ran_never == 0 && took < Duration::from_secs(5), "{never} after {took:?}, ran {ran_never}");
}

/// A receiver beside `kind`'s own that answers the refusal's bytes to the first `n` copies of a call, whatever became of
/// the call, and nothing to the others.
#[cfg(feature = "gateway")]
fn refuse_first(p: &GossipAgent, kind: &'static str, n: usize) {
    let (ctx, mut rx) = (std::sync::Arc::clone(&p.task_ctx), p.mesh().signal_rx(kind));
    tokio::spawn(async move {
        let mut seen = 0;
        while let Some(copy) = rx.recv().await {
            seen += 1;
            if seen <= n {
                answer_as_sent(&ctx, &crate::RpcRequest::from(copy), UNKNOWN_SIGNER);
            }
        }
    });
}

/// What a node answers: its refusal as one, and anything else as a result.
#[cfg(feature = "gateway")]
fn answer_as_sent(ctx: &super::TaskCtx, req: &crate::RpcRequest, what: &'static [u8]) {
    if what == UNKNOWN_SIGNER { super::rpc::rpc_refuse_ctx(ctx, req, what) } else { super::rpc::rpc_respond_ctx(ctx, req, what) }
}

/// `rpc_rx`'s refusal of a call whose signer is not known.
#[cfg(feature = "gateway")]
const UNKNOWN_SIGNER: &[u8] = br#"{"error":"caller context refused: caller context signer is not a trusted key for the gateway","reason":"unknown_signer"}"#;

/// **What a call that is sent again costs its caller** (#753). A refusal that is false, beside a handler that runs the call,
/// does not lose the handler's answer: the gateway listens for the answer to every copy it sent. A key the provider learns two
/// seconds later is still in time. And a copy that is never answered holds the caller to the call's own timeout, not to
/// one of its own.
///
/// Seen failing first: the caller waited out its timeout and never got the answer; the late key was too late.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_sent_again_takes_the_first_real_answer_within_its_own_timeout() {
    let dir = fresh("first-answer");
    let [(ig, g), (ip, p)] = pair(&dir, false);
    let (ran, late) = (std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)), serve_counted(&p, "late.key", b"served"));
    {
        let (ran, ctx, mut rx) = (std::sync::Arc::clone(&ran), std::sync::Arc::clone(&p.task_ctx), p.service().rpc_rx("slow.answer"));
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                ran.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(300)).await;
                super::rpc::rpc_respond_ctx(&ctx, &req, bytes::Bytes::from_static(b"served"));
            }
        });
    }
    refuse_first(&p, "slow.answer", 1);
    refuse_first(&p, "four.refusals", 4);
    g.start().await.unwrap();
    p.start().await.unwrap();
    let met = within(20, || super::gateway_caller::gateway_sends_to(&g.task_ctx, &ip) && !p.trusted_identity_keys(&ig).is_empty()
        && g.connected_peers().contains(&ip)).await;
    let answered = call_for_alice(&g, &ip, "slow.answer", Duration::from_secs(20)).await;

    let t = Instant::now();
    let silent = call_for_alice(&g, &ip, "four.refusals", Duration::from_secs(2)).await;
    let took = t.elapsed();

    let (not_learned, hook) = (format!("{ip} {ig}"), &super::gateway_caller::TEST_KEYS_NOT_LEARNED);
    hook.pin().insert(not_learned.clone());
    let learns = async {
        tokio::time::sleep(Duration::from_secs(2)).await;
        hook.pin().remove(&not_learned);
    };
    let (learned, ()) = tokio::join!(call_for_alice(&g, &ip, "late.key", Duration::from_secs(20)), learns);
    let (ran, late) = (ran.load(std::sync::atomic::Ordering::SeqCst), late.load(std::sync::atomic::Ordering::SeqCst));
    let still_registered = g.task_ctx.rpc_pending.lock().unwrap().len();
    g.shutdown().await;
    p.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met, "setup");
    assert_eq!(still_registered, 0, "every copy's claim on a reply ends with the call");
    let mut wrong = Vec::new();
    for (what, got, want) in [("a false refusal", (answered.as_str(), ran), ("served", 1)), ("a key learned after 2 s", (learned.as_str(), late), ("served", 1))] {
        if got != want {
            wrong.push(format!("{what}: {got:?}"));
        }
    }
    if silent != "Rpc(Timeout)" || took > Duration::from_millis(2_900) {
        wrong.push(format!("a copy never answered: {silent} after {took:?}"));
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// **A copy refused twice is one refusal** (#753). Two receivers of the kind refuse the first copy, the second of them once
/// the second copy runs. The gateway goes on waiting for the copy that runs, and sends no third.
#[cfg(feature = "gateway")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_refusal_of_an_earlier_copy_says_nothing_of_the_newest() {
    let dir = fresh("refused-twice");
    let [(_, g), (ip, p)] = pair(&dir, false);
    let copies = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let (copies, ctx, mut rx) = (std::sync::Arc::clone(&copies), std::sync::Arc::clone(&p.task_ctx), p.mesh().signal_rx("refused.twice"));
        tokio::spawn(async move {
            let answer = |req: &crate::RpcRequest, what: &'static [u8]| answer_as_sent(&ctx, req, what);
            let first = crate::RpcRequest::from(rx.recv().await.expect("the first copy"));
            answer(&first, UNKNOWN_SIGNER);
            let second = crate::RpcRequest::from(rx.recv().await.expect("the second copy"));
            copies.store(2, std::sync::atomic::Ordering::SeqCst);
            answer(&first, UNKNOWN_SIGNER);
            // Past the wait after which a third copy would be sent.
            if tokio::time::timeout(Duration::from_millis(1_000), rx.recv()).await.is_ok() {
                copies.store(3, std::sync::atomic::Ordering::SeqCst);
            }
            answer(&second, b"served");
        });
    }
    g.start().await.unwrap();
    p.start().await.unwrap();
    let met = within(20, || super::gateway_caller::gateway_sends_to(&g.task_ctx, &ip) && g.connected_peers().contains(&ip)).await;
    let answer = call_for_alice(&g, &ip, "refused.twice", Duration::from_secs(20)).await;
    let copies = copies.load(std::sync::atomic::Ordering::SeqCst);
    g.shutdown().await;
    p.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(met, "setup");
    assert_eq!((answer.as_str(), copies), ("served", 2));
}
