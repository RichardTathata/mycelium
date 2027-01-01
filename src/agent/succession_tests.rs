//! Identity-and-lifecycle I2, PR 1: the reload path on live agents, and the certificate caches re-judged when
//! the roots change (the roots generation, R4). The record-driven phases, `succession/`, the kept anchors and
//! the re-issue are I2's later PRs (the plan's §8 row for this PR states the split).
use super::*;
use crate::test_util::alloc_port;
use rustls::pki_types::{pem::PemObject, CertificateDer};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn fresh_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-i2-agent-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn der(p: &Path) -> Vec<u8> {
    CertificateDer::from_pem_file(p).unwrap().as_ref().to_vec()
}

fn handshake(client: Arc<rustls::ClientConfig>, server: Arc<rustls::ServerConfig>) -> Result<(), String> {
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap().to_owned();
    let mut c = rustls::ClientConnection::new(client, name).unwrap();
    let mut s = rustls::ServerConnection::new(server).unwrap();
    for _ in 0..16 {
        let mut buf = Vec::new();
        while c.wants_write() { c.write_tls(&mut buf).unwrap(); }
        if !buf.is_empty() {
            s.read_tls(&mut buf.as_slice()).unwrap();
            s.process_new_packets().map_err(|e| format!("server refused: {e}"))?;
        }
        let mut buf = Vec::new();
        while s.wants_write() { s.write_tls(&mut buf).unwrap(); }
        if !buf.is_empty() {
            c.read_tls(&mut buf.as_slice()).unwrap();
            c.process_new_packets().map_err(|e| format!("client refused: {e}"))?;
        }
        if !c.is_handshaking() && !s.is_handshaking() { return Ok(()); }
    }
    Err("did not finish".into())
}

/// A fleet's first CA and its successor: directories and certificates' DER.
fn ca_and_successor(base: &Path) -> ((PathBuf, Vec<u8>), (PathBuf, Vec<u8>)) {
    let (d1, d2) = (base.join("ca1"), base.join("ca2"));
    let first = der(&crate::tls::mint_ca(&d1).unwrap());
    let next = der(&crate::tls::mint_ca_at(&d2, Some(crate::fleet_profile(&first).unwrap().fleet), 1).unwrap());
    ((d1, first), (d2, next))
}

/// A node's configuration on the secure posture: a certificate issued off-node under `ca_dir`, trusting `trust`.
fn node_cfg(base: &Path, name: &str, ca_dir: &Path, trust: &Path, boot: Vec<NodeId>) -> (NodeId, GossipConfig) {
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let (cert, key) = crate::tls::issue_node_cert(ca_dir, &id, &base.join(format!("{name}-issued"))).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = boot;
    cfg.health_check_max_jitter_ms = 1;
    cfg.health_check_interval_secs = 2;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = base.join(format!("{name}-node"));
    tls.cert_pem = Some(cert);
    tls.key_pem = Some(key);
    tls.ca_cert_pem = Some(trust.to_path_buf());
    cfg.tls = Some(tls);
    (id, cfg)
}

/// A `NodeTls` alone (no agent), on the secure posture.
fn node_tls(base: &Path, name: &str, ca_dir: &Path, trust: &Path) -> (NodeId, Arc<crate::tls::NodeTls>) {
    let (id, cfg) = node_cfg(base, name, ca_dir, trust, vec![]);
    let tls = crate::tls::load_or_generate(cfg.tls.as_ref().unwrap(), &id, Arc::default(), Arc::default()).unwrap();
    (id, Arc::new(tls))
}

async fn until(what: &str, secs: u64, f: impl Fn() -> bool) -> Duration {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    t.elapsed()
}

/// **Exit 18, the caches (R4; #768's M3): a verdict judged under the old roots does not survive a change of
/// roots** — in the revocation fold's `cert_facts` and in I1's client-certificate cache. Each judgment pauses
/// (a plant) between judging and caching, and the node narrows in the pause, from both roots to the successor's
/// alone, and the cache is cleared there too, as a clear-on-`activate` design would. The certificate judged was
/// issued under the old CA: the next judgment refuses it. Seen failing first with the generation check removed
/// from the cache's lookup: the old-roots verdict, inserted after the clear, was served.
#[tokio::test]
async fn an_old_roots_verdict_cached_across_a_change_of_roots_is_re_judged() {
    let base = fresh_dir("cache");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, a) = node_tls(&base, "a", &ca1, &ca1.join("ca-cert.pem"));
    a.activate(a.reroot_material(a.node_record(), vec![der1.clone(), der2.clone()]).unwrap()).unwrap();
    let a2 = crate::test_util::certified_again(&ca2, &ia, &a);
    let (_, x) = node_tls(&base, "x", &ca1, &ca1.join("ca-cert.pem"));
    let old_node_cert = x.node_record();
    let (client, _) = crate::tls::issue_client_cert(&ca1, "fleet", "forecaster", &base.join("client")).unwrap();
    let old_client_cert = der(&client);

    let ledger = revocation::IdentityLedger::default();
    let narrow = |t: &crate::tls::NodeTls| t.activate(t.reroot_material(a2.clone(), vec![der2.clone()]).unwrap()).unwrap();
    assert!(revocation::cert_verdict_for_test(&ledger, &a, &old_node_cert, || {
        narrow(&a);
        revocation::clear_cert_cache_for_test(&ledger);
    }), "judged while both roots were trusted");
    assert!(!revocation::cert_verdict_for_test(&ledger, &a, &old_node_cert, || {}), "the fold re-judges it under the successor alone");

    a.activate(a.reroot_material(a2.clone(), vec![der1.clone(), der2.clone()]).unwrap()).unwrap();
    let clients = client_cert::ClientCertLedger::default();
    assert!(client_cert::client_verdict_for_test(&clients, &a, &old_client_cert, || {
        narrow(&a);
        client_cert::clear_cert_cache_for_test(&clients);
    }), "a client certificate judged while both roots were trusted");
    assert!(!client_cert::client_verdict_for_test(&clients, &a, &old_client_cert, || {}), "and re-judged under the successor alone");
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 18, the loop.** One thread changes the roots back and forth while another judges an old-CA certificate
/// through both caches; once the node is left narrowed, neither cache answers with an old-roots verdict.
#[test]
fn judging_concurrently_with_activate_leaves_no_old_roots_verdict() {
    let base = fresh_dir("loop");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, a) = node_tls(&base, "a", &ca1, &ca1.join("ca-cert.pem"));
    let a2 = crate::test_util::certified_again(&ca2, &ia, &a);
    let (_, x) = node_tls(&base, "x", &ca1, &ca1.join("ca-cert.pem"));
    let old = x.node_record();
    let (client, _) = crate::tls::issue_client_cert(&ca1, "fleet", "forecaster", &base.join("client")).unwrap();
    let old_client = der(&client);
    let ledger = Arc::new(revocation::IdentityLedger::default());
    let clients = Arc::new(client_cert::ClientCertLedger::default());
    let wide = a.reroot_material(a2.clone(), vec![der1.clone(), der2.clone()]).unwrap();
    a.activate(wide).unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let judge = {
        let (a, ledger, clients, stop, old, old_client) = (Arc::clone(&a), Arc::clone(&ledger), Arc::clone(&clients), Arc::clone(&stop), old.clone(), old_client.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = revocation::cert_verdict_for_test(&ledger, &a, &old, || {});
                let _ = client_cert::client_verdict_for_test(&clients, &a, &old_client, || {});
            }
        })
    };
    for i in 0..200 {
        let roots = if i % 2 == 0 { vec![der2.clone()] } else { vec![der1.clone(), der2.clone()] };
        a.activate(a.reroot_material(a2.clone(), roots).unwrap()).unwrap();
    }
    a.activate(a.reroot_material(a2.clone(), vec![der2.clone()]).unwrap()).unwrap();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    judge.join().unwrap();
    assert!(!revocation::cert_verdict_for_test(&ledger, &a, &old, || {}), "no old-roots verdict in cert_facts");
    assert!(!client_cert::client_verdict_for_test(&clients, &a, &old_client, || {}), "no old-roots verdict in the client cache");
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 11, the bulk fetch.** The bulk fetch's TLS client is built once, at `start()`, over
/// `fleet_server_verifier()`. Built before a change of roots, it still judges by the roots the node trusts at each
/// fetch: a peer's gateway presenting a successor certificate is refused before the node widens and accepted
/// after, with the same client. Seen failing first with `fleet_server_verifier()` handing out the check of the
/// moment rather than the delegating one: the client built at start kept refusing.
#[cfg(feature = "gateway")]
#[test]
fn the_bulk_fetch_client_built_at_start_follows_a_change_of_roots() {
    let base = fresh_dir("bulk");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (_, a) = node_tls(&base, "a", &ca1, &ca1.join("ca-cert.pem"));
    let (ib, b) = node_tls(&base, "b", &ca1, &ca1.join("ca-cert.pem"));
    let client = Arc::new(bulk::bulk_tls_client_config(Some(a.fleet_server_verifier()), None).unwrap());
    let b2 = crate::test_util::certified_again(&ca2, &ib, &b);
    b.activate(b.reroot_material(b2, vec![der1.clone(), der2.clone()]).unwrap()).unwrap();
    let before = handshake(Arc::clone(&client), b.gateway_server_config());
    assert!(before.is_err(), "A trusts CA1 alone: B's successor certificate is refused: {before:?}");
    a.activate(a.reroot_material(a.node_record(), vec![der1, der2]).unwrap()).unwrap();
    assert_eq!(handshake(client, b.gateway_server_config()), Ok(()), "the same client, after A widens");
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 1, the reload path on live agents, no restart.** Two live nodes on `cert_pem` with no `ca-key.pem`
/// widen, cut over and narrow through `activate`, with a KV write crossing the mesh in each phase. At each phase
/// a handshake is shown each way on the live configs. After narrowing, a fresh node trusting **only** the
/// successor receives A's write — A presented its successor certificate on a socket — and a node that trusts
/// both roots but holds an old-root certificate is refused by A both ways, and its write never reaches A.
/// What drives the phases here is the test; the successor-signed record that drives them in a fleet is I2's
/// next PR.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_cert_pem_nodes_widen_cut_over_and_narrow_without_a_restart() {
    let base = fresh_dir("live");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (r1, r2) = (ca1.join("ca-cert.pem"), ca2.join("ca-cert.pem"));
    let (ia, ca) = node_cfg(&base, "a", &ca1, &r1, vec![]);
    let (ib, cb) = node_cfg(&base, "b", &ca1, &r1, vec![ia.clone()]);
    let a = Arc::new(GossipAgent::new(ia.clone(), ca.clone()));
    a.start().await.unwrap();
    let b = Arc::new(GossipAgent::new(ib.clone(), cb.clone()));
    b.start().await.unwrap();
    for c in [&ca, &cb] {
        assert!(!c.tls.as_ref().unwrap().auto_cert_dir.join("ca-key.pem").exists(), "the secure posture: no CA key");
    }
    let (ta, tb) = (Arc::clone(a.task_ctx.tls.get().unwrap()), Arc::clone(b.task_ctx.tls.get().unwrap()));
    let write = |from: &GossipAgent, key: &str| { let _ = from.kv().set(key.to_string(), bytes::Bytes::from_static(b"1")); };
    write(&b, "i2/before");
    until("B's write reaches A on CA1", 30, || a.kv().get("i2/before").is_some()).await;

    // Widen: both trust CA1 and CA2, keeping their CA1 certificates — through the agent's one owner (PR 2a), which
    // re-folds and, at the cutover, publishes the certificate each now presents.
    for n in [&a, &b] {
        let t = n.task_ctx.tls.get().unwrap();
        n.change_roots(t.node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    }
    assert_eq!(handshake(tb.client_config(), ta.server_config()), Ok(()), "widened: B → A");
    assert_eq!(handshake(ta.client_config(), tb.server_config()), Ok(()), "widened: A → B");
    write(&b, "i2/widened");
    until("a write crosses while widened", 15, || a.kv().get("i2/widened").is_some()).await;

    // Cut over: each presents its current key re-issued under CA2.
    let a2 = crate::test_util::certified_again(&ca2, &ia, &ta);
    let b2 = crate::test_util::certified_again(&ca2, &ib, &tb);
    b.change_roots(b2.clone(), vec![der1.clone(), der2.clone()]).await.unwrap();
    a.change_roots(a2.clone(), vec![der1.clone(), der2.clone()]).await.unwrap();
    assert_eq!(handshake(tb.client_config(), ta.server_config()), Ok(()), "cut over: B → A");
    assert_eq!(handshake(ta.client_config(), tb.server_config()), Ok(()), "cut over: A → B");
    write(&b, "i2/cut-over");
    until("a write crosses once cut over", 15, || a.kv().get("i2/cut-over").is_some()).await;

    // Narrow: CA2 alone.
    // Each holds the other's successor record (published at the cutover) before narrowing: an anchor whose only kept
    // certificate is the old CA's would be dropped at the narrow (R4), and that node's writes refused until judged.
    let (ka_path, kb_path) = (revocation::cert_record_key(&ia, &ta.verifying_key_bytes()), revocation::cert_record_key(&ib, &tb.verifying_key_bytes()));
    until("the successor records cross", 15, || a.kv().get(&kb_path).as_deref() == Some(b2.as_slice()) && b.kv().get(&ka_path).as_deref() == Some(a2.as_slice())).await;
    b.change_roots(b2, vec![der2.clone()]).await.unwrap();
    a.change_roots(a2, vec![der2.clone()]).await.unwrap();
    assert_eq!(handshake(tb.client_config(), ta.server_config()), Ok(()), "narrowed: B → A");
    assert_eq!(handshake(ta.client_config(), tb.server_config()), Ok(()), "narrowed: A → B");
    write(&b, "i2/narrowed");
    until("a write crosses once narrowed", 15, || a.kv().get("i2/narrowed").is_some()).await;

    // A fresh node trusting only CA2 receives A's write: A presented its successor certificate on a socket.
    let (ig, cg) = node_cfg(&base, "g", &ca2, &r2, vec![ia.clone()]);
    let g = Arc::new(GossipAgent::new(ig, cg));
    g.start().await.unwrap();
    write(&a, "i2/from-a");
    until("A's write reaches a CA2-only node", 30, || g.kv().get("i2/from-a").is_some()).await;

    // F trusts both roots but holds a CA1 certificate: refused by narrowed A on both sides (spike M2).
    let (if_, cf) = node_cfg(&base, "f", &ca1, &r1, vec![ia.clone()]);
    let f = Arc::new(GossipAgent::new(if_, cf));
    f.start().await.unwrap();
    let tf = Arc::clone(f.task_ctx.tls.get().unwrap());
    tf.activate(tf.reroot_material(tf.node_record(), vec![der1, der2]).unwrap()).unwrap();
    let f_to_a = handshake(tf.client_config(), ta.server_config());
    assert!(f_to_a.as_ref().is_err_and(|e| e.starts_with("server refused")), "A's accept side: {f_to_a:?}");
    let a_to_f = handshake(ta.client_config(), tf.server_config());
    assert!(a_to_f.as_ref().is_err_and(|e| e.starts_with("client refused")), "A's dial side: {a_to_f:?}");
    write(&f, "i2/from-f");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(a.kv().get("i2/from-f").is_none(), "F's write never reaches A");

    for n in [&a, &b, &g, &f] { n.shutdown().await; }
    let _ = std::fs::remove_dir_all(&base);
}

// ── I2, PR 2a: standing under changed roots ─────────────────────────────────────────────────────────────────────────
// What drives each change of roots is the test, through `GossipAgent::change_roots`; the record that drives it in a fleet is PR 2b.

/// A node's certificate file, from its record.
fn pem(record: &[u8]) -> String {
    mycelium_core::tls::node_record::to_pem(record).unwrap()
}

/// An Ed25519 public key.
fn public(seed: u8) -> [u8; 32] {
    ed25519_dalek::SigningKey::from_bytes(&[seed; 32]).verifying_key().to_bytes()
}

/// A node `id`'s certificate under `ca_dir`, for an existing or a fresh key: (its key, the record).
fn member_cert(base: &Path, ca_dir: &Path, id: &NodeId, key: Option<[u8; 32]>) -> ([u8; 32], Vec<u8>) {
    match key {
        Some(k) => (k, crate::test_util::certified(ca_dir, id, k)),
        None => {
            let (cert, _) = crate::tls::issue_node_cert(ca_dir, id, &base.join(format!("member-{}", id.as_str().replace([':', '.'], "_")))).unwrap();
            let d = mycelium_core::tls::node_record::from_pem(&std::fs::read_to_string(&cert).unwrap()).unwrap();
            (mycelium_core::tls::NodeRecord::parse(&d).unwrap().identity.key, d)
        }
    }
}

fn put(ctx: &TaskCtx, path: &str, bytes: &[u8]) {
    let _ = mycelium_core::ops::kv_set(ctx, Arc::from(path), bytes::Bytes::copy_from_slice(bytes));
}

/// Fold until a fold that started after this call has run to the end: a background fold (the identity watcher's) may
/// be running, and `refresh` then returns at once and that fold re-runs for this call. Bounded, so a regression of the
/// livelock this waited in until 2026-11-21 (it accepted only a fold it ran itself, and each retry made the watcher's
/// fold re-run) fails here in seconds instead of hanging CI. Synchronous on the test's thread, so a `tokio` timeout
/// around the test could not interrupt it: the bound is here.
fn refold(ctx: &TaskCtx) {
    let ticket = revocation::fold_ticket(ctx);
    let t = Instant::now();
    while !revocation::refresh_answers(ctx, ticket) {
        assert!(t.elapsed() < Duration::from_secs(30), "refold: no fold answered in 30 s (a livelock between a waiter and a running fold?)");
        std::thread::yield_now();
    }
}

/// [`IdentityLedger::anchors_durable_for`](revocation::IdentityLedger::anchors_durable_for), bounded: it waits for every
/// append in flight, so an append that never settled would otherwise hang the test.
async fn durable_for(ledger: &revocation::IdentityLedger, certs: &[(NodeId, [u8; 32])]) -> bool {
    tokio::time::timeout(Duration::from_secs(30), ledger.anchors_durable_for(certs)).await.expect("anchors_durable_for answered within 30 s")
}

/// [`durable_for`] over every certificate the ledger keeps.
async fn all_durable(ledger: &revocation::IdentityLedger) -> bool {
    durable_for(ledger, &ledger.kept_certs()).await
}

/// The kept-anchor journal's counters, for a durability assertion's message, so a failure names its mechanism. The
/// journal's writer answers a rewrite or an append within 5 s (`journal::ACK_TIMEOUT`) or the caller reads it as lost:
/// on a stalled disk a compaction then counts `compaction.failed` and an append `anchor_append_failed`, and
/// `change_roots` answers `Ok` with a kept anchor not journaled (#926; CI run 49096523411). A failure with both at 0
/// is not that.
fn anchor_journal_counters(ledger: &revocation::IdentityLedger) -> String {
    use std::sync::atomic::Ordering::Relaxed;
    format!(
        "compaction.failed {}, compaction.removed {}, anchor_append_failed {}, anchor_journal_refused {} (a failed compaction or append on a disk that is not stalled is a defect; one whose acknowledgement missed the journal's 5 s is a stalled disk, #926)",
        ledger.compaction.failed.load(Relaxed),
        ledger.compaction.removed.load(Relaxed),
        ledger.anchor_append_failed.load(Relaxed),
        ledger.anchor_journal_refused.load(Relaxed),
    )
}

async fn started(id: &NodeId, cfg: &GossipConfig) -> Arc<GossipAgent> {
    let a = Arc::new(GossipAgent::new(id.clone(), cfg.clone()));
    a.start().await.unwrap();
    a
}

/// **Exit 15 (R1): no legacy, before a succession or after.** A node L that no certificate record names (keys in
/// `peer_keys` only) has no trusted key under a first CA, widened, or narrowed; a narrowed node that has not judged N's
/// successor record trusts no key of N either — not its old-CA key, not a key in `peer_keys` with no certificate —
/// through all three places the rule lives: `trusted_keys`, `is_distrusted`, and `retain_trusted`'s fast path. Its own
/// current key it keeps trusting. Once N's successor record is judged, N is trusted again (the transient refusal,
/// stated). The same holds on a node **started** on the successor's files with no `succession/` — the operator's recovery,
/// or a node installed after the succession (#768's H2) — and without `[persistence]`. Seen failing first with
/// `legacy_closed` reading false everywhere, and, before 3.0, with a generation-0 CA: L's key was trusted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_narrowing_a_node_without_a_judged_successor_record_has_no_trusted_key() {
    let base = fresh_dir("r1");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = &a.task_ctx;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let l = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    let (stray, kl) = ([0x51u8; 32], member_cert(&base, &ca1, &l, None).0);
    put(ctx, &revocation::cert_record_key(&n, &kn), &n1);
    ctx.peer_keys.pin().insert(n.clone(), vec![kn, stray]);
    ctx.peer_keys.pin().insert(l.clone(), vec![kl]);
    refold(ctx);
    assert_eq!(ctx.trusted_keys(&n), vec![kn], "N anchored by its CA1 record");
    assert!(ctx.trusted_keys(&l).is_empty(), "TRUSTED: a key no certificate record names, under a first CA");

    a.change_roots(a.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    assert_eq!((ctx.trusted_keys(&n), ctx.trusted_keys(&l)), (vec![kn], vec![]), "widened: unchanged");

    let ka = ctx.tls.get().unwrap().verifying_key_bytes();
    let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
    a.change_roots(a2, vec![der2.clone()]).await.unwrap();
    assert!(ctx.key_standing.legacy_closed(), "narrowed: closed as before");
    assert!(ctx.trusted_keys(&n).is_empty(), "N's successor record not judged: no key, not even its old-CA one");
    assert!(ctx.trusted_keys(&l).is_empty(), "L: no legacy class");
    assert!(ctx.key_standing.is_distrusted(&l, &kl) && ctx.key_standing.is_distrusted(&n, &stray));
    let mut offered = vec![kn, stray];
    ctx.retain_trusted(&n, &mut offered);
    assert!(offered.is_empty(), "retain_trusted refuses both");
    assert!(ctx.trusted_keys(&ia).contains(&ka), "its own current key, for itself");

    let (_, n2) = member_cert(&base, &ca2, &n, Some(kn));
    put(ctx, &revocation::cert_record_key(&n, &kn), &n2);
    refold(ctx);
    assert_eq!(ctx.trusted_keys(&n), vec![kn], "N's successor record judged: trusted again");

    // A node started on the successor's files: closed from the first moment, with no succession/.
    let (ib, mut cfg_b) = node_cfg(&base, "b", &ca2, &ca2.join("ca-cert.pem"), vec![]);
    cfg_b.persistence = None;
    let b = started(&ib, &cfg_b).await;
    assert!(!cfg_b.tls.as_ref().unwrap().auto_cert_dir.join("succession").exists());
    assert!(b.task_ctx.key_standing.legacy_closed(), "closed from the root alone");
    b.task_ctx.peer_keys.pin().insert(l.clone(), vec![kl]);
    put(&b.task_ctx, &revocation::cert_record_key(&n, &kn), &n1);
    refold(&b.task_ctx);
    assert!(b.task_ctx.trusted_keys(&l).is_empty() && b.task_ctx.trusted_keys(&n).is_empty(), "L legacy and N old-CA only: nothing");
    for x in [&a, &b] { x.shutdown().await; }
    let _ = std::fs::remove_dir_all(&base);
}

/// **A change of roots publishes its own certificate record in one step against `republish_own`** (the intermittent
/// failure of `after_narrowing_a_node_without_a_judged_successor_record_has_no_trusted_key`, 2026-12-16). The record at
/// `sys/identity-cert/{self}/{key}` keeps its path when the certificate presented for the same key changes, and
/// `change_roots` wrote the new certificate to the store **before** registering it as this node's own: the identity
/// watcher, woken by that write, ran `republish_own` in between, found the store's new bytes different from the old own
/// record, and wrote the old certificate back — over the fleet, with a newer stamp — so the re-fold `change_roots` waits
/// for judged the old-CA certificate, dropped it at narrowing, and the node did not trust its own key. Here a thread
/// runs `republish_own` without pause while the node changes the certificate it presents twenty times and then
/// narrows: no republish may find this node's own record overwritten, since nothing but the node wrote it. Seen
/// failing first on the unfixed code (the write, then the registration), with republishes counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_roots_publishes_its_record_in_one_step_against_republish() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    let base = fresh_dir("own-record");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ka = a.task_ctx.tls.get().unwrap().verifying_key_bytes();
    a.change_roots(a.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let republisher = {
        let (ctx, stop) = (Arc::clone(&a.task_ctx), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut rewritten = 0usize;
            while !stop.load(SeqCst) {
                rewritten += revocation::republish_own(&ctx, &ctx.identity_ledger);
                std::thread::yield_now();
            }
            rewritten
        })
    };
    for i in 0..20 {
        let cert = crate::test_util::certified_again(if i % 2 == 0 { &ca2 } else { &ca1 }, &ia, a.task_ctx.tls.get().unwrap());
        a.change_roots(cert, vec![der1.clone(), der2.clone()]).await.unwrap();
    }
    let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
    a.change_roots(a2.clone(), vec![der2.clone()]).await.unwrap();
    let own_key_trusted = a.task_ctx.trusted_keys(&ia).contains(&ka);
    stop.store(true, SeqCst);
    let rewritten = republisher.join().unwrap();
    assert_eq!(rewritten, 0, "republish_own wrote a record back while this node alone wrote its records: a stale own record over the one just published");
    assert!(own_key_trusted, "narrowed: the re-fold judged the successor record this node published");
    assert_eq!(a.kv().get(&revocation::cert_record_key(&ia, &ka)).as_deref(), Some(a2.as_slice()));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#796's review, must-address 7: removing every anchor of a node fails closed, with legacy open** (opened by hand here:
/// no 3.0 CA leaves it open, and this rule does not lean on that). A node N whose only anchor was a certificate of the dropped root
/// keeps its (empty) entry and trusts nothing — it is not handed back to `peer_keys` — while a node never anchored stays
/// legacy, as today. Seen failing first with `anchored: None` for a node whose anchors are all gone: N answered from
/// `peer_keys`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_every_anchor_of_a_node_fails_closed_with_legacy_open() {
    let base = fresh_dir("m7");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = &a.task_ctx;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let l = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    put(ctx, &revocation::cert_record_key(&n, &kn), &n1);
    ctx.peer_keys.pin().insert(n.clone(), vec![kn]);
    ctx.peer_keys.pin().insert(l.clone(), vec![[0x61u8; 32]]);
    refold(ctx);
    assert_eq!(ctx.trusted_keys(&n), vec![kn]);
    a.change_roots(ctx.tls.get().unwrap().node_record(), vec![der1, der2.clone()]).await.unwrap();
    let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
    a.change_roots(a2, vec![der2]).await.unwrap();
    ctx.key_standing.set_legacy_closed(false);
    assert!(revocation::has_anchor_entry_for_test(&ctx.identity_ledger, &n), "the entry stays when empty");
    assert!(ctx.trusted_keys(&n).is_empty(), "N had standing and lost it: nothing, never peer_keys");
    assert_eq!(ctx.trusted_keys(&l), vec![[0x61u8; 32]], "a node never anchored is legacy, as today");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 18 (R4): kept anchors.** While widened, A judges N's old-CA record and then its successor record at the same
/// path, and keeps a certificate from each issuer. At narrowing the old-CA one is dropped (counted) and N stays anchored.
/// Then N's record is overwritten in A's store: N stays anchored — an anchor leaves only when its kept certificate
/// fails the roots, never because its record left the store — and, under `[persistence]`, A restarted on the
/// successor's files with the record still hidden keeps N anchored from the journal, the old-CA certificate restored and
/// dropped again by the first fold. Seen failing first with rev 0.9's prune from the store (a kept certificate dropped
/// when no store record offers it): the old-CA certificate was gone as soon as the successor record overwrote its record.
/// On one thread (#926): its subject is not concurrency, and there a test build waits a minute for the journal
/// (`local_wait::bound_outside_one_thread_tests`), so a stalled disk cannot fail it.
#[tokio::test(flavor = "current_thread")]
async fn a_kept_anchor_survives_its_record_hidden_and_an_old_ca_one_is_dropped_at_narrowing() {
    let base = fresh_dir("r4");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some({
        let mut persistence = crate::config::PersistenceConfig::new(base.join("persist"));
        persistence.sync_mode = crate::config::SyncMode::Flush;
        persistence.snapshot_wal_threshold = 1_000;
        persistence.snapshot_interval_secs = 3_600;
        persistence
    });
    let a = started(&ia, &cfg).await;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    let path = revocation::cert_record_key(&n, &kn);
    put(&a.task_ctx, &path, &n1);
    refold(&a.task_ctx);
    a.change_roots(a.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    let (_, n2) = member_cert(&base, &ca2, &n, Some(kn));
    put(&a.task_ctx, &path, &n2);
    refold(&a.task_ctx);
    assert_eq!(revocation::kept_for_test(&a.task_ctx.identity_ledger, &n, &kn).len(), 2, "widened: one certificate per issuer");
    let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
    let dropped_before = a.task_ctx.identity_ledger.anchors_dropped.load(std::sync::atomic::Ordering::Relaxed);
    a.change_roots(a2.clone(), vec![der2.clone()]).await.unwrap();
    assert_eq!(revocation::kept_for_test(&a.task_ctx.identity_ledger, &n, &kn).len(), 1, "the old-CA certificate dropped");
    assert!(a.task_ctx.identity_ledger.anchors_dropped.load(std::sync::atomic::Ordering::Relaxed) > dropped_before, "and counted");
    assert_eq!(a.task_ctx.trusted_keys(&n), vec![kn]);
    put(&a.task_ctx, &path, b"hidden");
    refold(&a.task_ctx);
    assert_eq!(a.task_ctx.trusted_keys(&n), vec![kn], "the record left the store; the kept certificate did not");
    assert!(all_durable(&a.task_ctx.identity_ledger).await, "every kept certificate journaled: {}", anchor_journal_counters(&a.task_ctx.identity_ledger));
    a.shutdown().await;

    // Restart on the successor's files (the end state the operator reaches), the record still hidden in the store.
    let cert_file = base.join("a2.cert.pem");
    std::fs::write(&cert_file, pem(&a2)).unwrap();
    let mut cfg2 = cfg.clone();
    let tls2 = cfg2.tls.as_mut().unwrap();
    tls2.cert_pem = Some(cert_file);
    tls2.ca_cert_pem = Some(ca2.join("ca-cert.pem"));
    let a = started(&ia, &cfg2).await;
    refold(&a.task_ctx);
    assert_eq!(a.kv().get(&path).as_deref(), Some(&b"hidden"[..]), "still hidden after the restart");
    assert_eq!(a.task_ctx.trusted_keys(&n), vec![kn], "anchored from the journal");
    assert_eq!(revocation::kept_for_test(&a.task_ctx.identity_ledger, &n, &kn).len(), 1, "the journaled old-CA certificate re-judged and dropped");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 18, the race on `anchors_seen` (#768's M3).** A fold judges N's old-CA record while A is widened; between its
/// judging and its merge (a plant), A narrows to the successor alone. The fold merges nothing and reports it did not
/// complete, so no old-CA certificate is kept; the next fold runs under the new roots. Seen failing first with the
/// generation check removed from the merge: the old-CA certificate was kept after the fold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_whose_merge_meets_a_change_of_roots_merges_nothing() {
    let base = fresh_dir("m3");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = Arc::clone(&a.task_ctx);
    let t = Arc::clone(ctx.tls.get().unwrap());
    a.change_roots(t.node_record(), vec![der1, der2.clone()]).await.unwrap();
    // The node's own tasks stop, so no background fold (the identity watcher's) judges N's record before this test's
    // fold does: the store, the ledger and the roots stay as they are.
    a.shutdown().await;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    put(&ctx, &revocation::cert_record_key(&n, &kn), &n1);
    let a2 = crate::test_util::certified_again(&ca2, &ia, &t);
    let narrow = Arc::clone(&t);
    revocation::MERGE_PLANT.with(|p| *p.borrow_mut() = Some(Box::new(move || {
        narrow.activate(narrow.reroot_material(a2.clone(), vec![der2.clone()]).unwrap()).unwrap();
    })));
    assert!(!revocation::fold_node_for_test(&ctx, &n), "the roots moved under the fold: it did not complete");
    assert!(revocation::kept_for_test(&ctx.identity_ledger, &n, &kn).is_empty(), "nothing merged: no old-CA anchor");
    assert!(revocation::fold_node_for_test(&ctx, &n), "the next fold runs under the new roots");
    assert!(revocation::kept_for_test(&ctx.identity_ledger, &n, &kn).is_empty(), "and refuses the old-CA record");
    let _ = std::fs::remove_dir_all(&base);
}

/// **Exit 19 (I1's client marks) and #768's M4.** A client principal C re-issued under the successor over its key keeps
/// `Current` after narrowing, and one never re-issued, D, reads `Unknown` and is withdrawn from the external-issuer feed
/// (its possession proof verifies nothing). Under `[persistence]`, a restart on the successor's files with both store
/// records hidden re-judges each mark's journaled certificate (`RaisedWithCert`): C `Current`, D `Unknown`. A 2.x
/// `Raised` entry (no certificate) decodes and stands for nothing. Seen failing first with the mark
/// left un-judged (`mark_stands` always true): D stayed `Current` after narrowing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_marks_are_re_judged_at_a_change_of_roots() {
    use client_cert::{client_key_standing, ClientKeyStanding::*};
    let base = fresh_dir("m4");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some({
        let mut persistence = crate::config::PersistenceConfig::new(base.join("persist"));
        persistence.sync_mode = crate::config::SyncMode::Flush;
        persistence.snapshot_wal_threshold = 1_000;
        persistence.snapshot_interval_secs = 3_600;
        persistence
    });
    // A 2.x journal entry for E: a mark with no certificate.
    let (e_cert, _) = crate::tls::issue_client_cert(&ca1, "fleet", "elder", &base.join("e")).unwrap();
    let e1 = der(&e_cert);
    let ke = crate::tls::ed25519_key_from_cert_der(&e1).unwrap();
    let e_issued = mycelium_core::tls::client_identity(&e1).unwrap().issued_ms.unwrap();
    let journal = base.join("persist").join("identity").join("client-certs.journal");
    std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
    {
        let j = super::journal::Journal::open(&journal, "identity/client-certs").unwrap();
        j.append(client_cert::raised_entry_for_test("token:fleet/elder", e_issued, ke)).await.unwrap();
    }
    let a = started(&ia, &cfg).await;
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/elder", &ke), Unknown, "a mark with no certificate stands for nothing under a 3.0 CA");
    let c_path_of = |p: &str, k: &[u8; 32]| client_cert::client_cert_key(p, k);
    // Records arrive as any member's write would (A is not their publisher, so it does not republish them), and the fold
    // raises the marks.
    let publish = |d: &[u8]| {
        let id = mycelium_core::tls::client_identity(d).unwrap();
        put(&a.task_ctx, &client_cert::client_cert_key(&id.principal(), &id.key), d);
        // Folds this principal now, whatever a background refresh is doing.
        let _ = client_key_standing(&a.task_ctx, &id.principal(), &id.key);
    };
    let (c_cert, _) = crate::tls::issue_client_cert(&ca1, "fleet", "svc", &base.join("c")).unwrap();
    let (d_cert, _) = crate::tls::issue_client_cert(&ca1, "fleet", "other", &base.join("d")).unwrap();
    let (c1, d1) = (der(&c_cert), der(&d_cert));
    let (kc, kd) = (crate::tls::ed25519_key_from_cert_der(&c1).unwrap(), crate::tls::ed25519_key_from_cert_der(&d1).unwrap());
    publish(&c1);
    publish(&d1);
    assert_eq!((client_key_standing(&a.task_ctx, "token:fleet/svc", &kc), client_key_standing(&a.task_ctx, "token:fleet/other", &kd)), (Current, Current));
    let t = Arc::clone(a.task_ctx.tls.get().unwrap());
    a.change_roots(t.node_record(), vec![der1, der2.clone()]).await.unwrap();
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/elder", &ke), Unknown, "nor after a change of roots");
    let c_mark = a.task_ctx.client_certs.mark("token:fleet/svc").unwrap();
    let c2 = crate::tls::issue_client_cert_for_key(&ca2, "fleet", "svc", kc, Some(c_mark.issued), c_mark.serial).unwrap();
    publish(&c2);
    let again = a.task_ctx.client_certs.mark("token:fleet/svc").unwrap();
    assert!(again > c_mark && again.issued == c_mark.issued, "the certificate made again raises the mark, and not the key's first issue");
    let a2 = crate::test_util::certified_again(&ca2, &ia, &t);
    a.change_roots(a2.clone(), vec![der2.clone()]).await.unwrap();
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/svc", &kc), Current, "re-issued: keeps its standing");
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/other", &kd), Unknown, "not re-issued: Unknown, never Current");
    assert!(client_cert::current_mark(&a.task_ctx, "token:fleet/other").is_none(), "no current key for the grant doors and the replay window");
    for (p, k) in [("token:fleet/svc", kc), ("token:fleet/other", kd)] {
        put(&a.task_ctx, &c_path_of(p, &k), b"hidden");
    }
    a.shutdown().await;

    let cert_file = base.join("a2.cert.pem");
    std::fs::write(&cert_file, pem(&a2)).unwrap();
    let mut cfg2 = cfg.clone();
    let tls2 = cfg2.tls.as_mut().unwrap();
    tls2.cert_pem = Some(cert_file);
    tls2.ca_cert_pem = Some(ca2.join("ca-cert.pem"));
    let a = started(&ia, &cfg2).await;
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/svc", &kc), Current, "RaisedWithCert re-judged under the successor: passes");
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/other", &kd), Unknown, "RaisedWithCert re-judged: fails");
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/elder", &ke), Unknown, "nor on a node started on the successor's roots");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#796's review, must-address 8: one owner over rotation and the change of roots.** A rotation in its propagation
/// wait holds the identity's owner; a change of roots asked for in that wait runs only after the rotation has cut over,
/// so the rotation is never refused after its new key was saved and published. (The change of roots, built for the key
/// before the rotation, is then refused by name — the key it was issued for is no longer this node's.) Seen failing
/// first with the owner not taken by `change_roots`: the change ran in the wait and the rotation's `activate` was refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rotation_and_a_change_of_roots_have_one_owner() {
    let base = fresh_dir("m8");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = base.join("node");
    cfg.tls = Some(tls);
    let a = started(&id, &cfg).await;
    let t = Arc::clone(a.task_ctx.tls.get().unwrap());
    let (old_key, old_cert, own_root) = (t.verifying_key_bytes(), t.node_record(), t.roots_der()[0].clone());
    let other = base.join("other");
    let other_root = der(&crate::tls::mint_ca(&other).unwrap());
    let rotating = { let a = Arc::clone(&a); tokio::spawn(async move { a.rotate_identity(Duration::from_millis(800)).await }) };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let changed = a.change_roots(old_cert, vec![own_root, other_root]).await;
    let rotated = rotating.await.unwrap();
    let new_key = rotated.expect("the rotation cut over: nothing changed the roots in its wait");
    assert_ne!(new_key, old_key);
    assert_eq!(t.verifying_key_bytes(), new_key);
    let refused = changed.expect_err("the change of roots ran after the rotation, for a key no longer this node's").to_string();
    assert!(refused.contains("not for this node's current key"), "{refused}");
    assert_eq!(t.roots_der().len(), 1, "and changed nothing");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#796's review, must-address 6: an established session with an old-root peer does not outlive a narrow.** A and F
/// are connected on CA1; F trusts both roots throughout, and keeps its CA1 certificate. A narrows to the successor
/// alone. A's outbound session to F is re-judged before its next write and dropped, so A's write after the narrow
/// never reaches F — before, it crossed the old session, F still trusting A's records — and A's inbound session from F
/// is closed on F's next frame and counted. Seen failing first with the writer's re-judgment removed: A's write reached
/// F after the narrow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_established_session_to_an_old_root_peer_is_dropped_at_narrowing() {
    let base = fresh_dir("m6");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let r1 = ca1.join("ca-cert.pem");
    let (ia, ca) = node_cfg(&base, "a", &ca1, &r1, vec![]);
    let (if_, cf) = node_cfg(&base, "f", &ca1, &r1, vec![ia.clone()]);
    let a = started(&ia, &ca).await;
    let f = started(&if_, &cf).await;
    f.change_roots(f.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    let write = |from: &GossipAgent, key: &str| { let _ = from.kv().set(key.to_string(), bytes::Bytes::from_static(b"1")); };
    write(&f, "m6/f-first");
    until("F's write reaches A", 30, || a.kv().get("m6/f-first").is_some()).await;
    write(&a, "m6/a-first");
    until("A's write reaches F", 30, || f.kv().get("m6/a-first").is_some()).await;
    let ta = Arc::clone(a.task_ctx.tls.get().unwrap());
    a.change_roots(ta.node_record(), vec![der1, der2.clone()]).await.unwrap();
    let a2 = crate::test_util::certified_again(&ca2, &ia, &ta);
    a.change_roots(a2, vec![der2.clone()]).await.unwrap();
    // F still holds A's CA1 record and trusts CA1: a write from A that reached F would be accepted there.
    write(&a, "m6/a-after");
    write(&f, "m6/f-after");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(f.kv().get("m6/a-after").is_none(), "A's write after the narrow did not cross the old session");
    let closed = ta.sessions_closed_by_roots();
    assert!(closed[0] + closed[1] >= 1, "A closed F's inbound session, counted: {closed:?}");
    assert!(closed[2] + closed[3] >= 1, "and its outbound one, counted apart: {closed:?}");
    assert_eq!(closed[1] + closed[3], 0, "F holds no successor certificate: an old-root peer, not a session that predates the change");
    for x in [&a, &f] { x.shutdown().await; }
    let _ = std::fs::remove_dir_all(&base);
}

/// **#805's review F3: an expiring kept anchor is judged in-process as at a restart.** N's certificate record expires
/// while A runs, with no change of roots: once it has expired, a fold drops it, so A trusts nothing for N — as a node
/// restarted then would. Seen failing first with the kept certificates re-judged only at a change of roots: N stayed
/// anchored after its certificate expired.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_kept_anchor_is_dropped_while_the_node_runs() {
    let base = fresh_dir("f3-anchor");
    let ((ca1, _), _) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = &a.task_ctx;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let kn = public(0x71);
    let until_ms = mycelium_core::sim_seam::wall_now_ms() + 3_000;
    let n1 = crate::tls::with_not_after_for_test(until_ms, || crate::test_util::certified(&ca1, &n, kn));
    assert!(mycelium_core::tls::cert_not_after_ms(&n1).is_some_and(|t| t <= until_ms + 1_000), "a short-lived certificate");
    put(ctx, &revocation::cert_record_key(&n, &kn), &n1);
    refold(ctx);
    assert_eq!(ctx.trusted_keys(&n), vec![kn], "anchored while valid");
    put(ctx, &revocation::cert_record_key(&n, &kn), b"hidden");
    while mycelium_core::sim_seam::wall_now_ms() < until_ms + 1_100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    refold(ctx);
    assert!(ctx.trusted_keys(&n).is_empty(), "expired: dropped in-process, so N has no trusted key");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#805's review F3, the client marks.** A client's certificate expires while the node runs: its key reads `Unknown`
/// once it has expired, though the verdict was cached. Seen failing first with the cache's expiry ignored: the key
/// stayed `Current`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_client_certificate_loses_standing_while_the_node_runs() {
    use client_cert::{client_key_standing, ClientKeyStanding::*};
    let base = fresh_dir("f3-client");
    let ((ca1, _), _) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let kc = [0x72u8; 32];
    let until_ms = mycelium_core::sim_seam::wall_now_ms() + 3_000;
    let c1 = crate::tls::with_not_after_for_test(until_ms, || crate::tls::issue_client_cert_for_key(&ca1, "fleet", "brief", kc, None, 0).unwrap());
    put(&a.task_ctx, &client_cert::client_cert_key("token:fleet/brief", &kc), &c1);
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/brief", &kc), Current);
    while mycelium_core::sim_seam::wall_now_ms() < until_ms + 1_100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(client_key_standing(&a.task_ctx, "token:fleet/brief", &kc), Unknown, "expired: no current key");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#805's review F5: `retain_trusted`'s fast path reads `legacy_closed`.** With nothing judged at all (an empty
/// standing) and legacy closed, a legacy node's key is dropped by `retain_trusted`, and the knowledge layer's member keys
/// (`knowledge_keys::member_keys_of`, the caller it reaches) read it as revoked. Seen failing first with the fast path
/// reverted to `is_empty()` alone: the key was kept and read as retained.
#[tokio::test]
async fn retain_trusted_with_an_empty_standing_and_legacy_closed_keeps_nothing() {
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    let a = GossipAgent::new(id, cfg);
    let ctx = &a.task_ctx;
    let l = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let kl = [0x73u8; 32];
    ctx.peer_keys.pin().insert(l.clone(), vec![kl]);
    assert!(ctx.key_standing.is_empty(), "nothing judged");
    let mut keys = vec![kl];
    ctx.retain_trusted(&l, &mut keys);
    assert_eq!(keys, vec![kl], "legacy open: kept, as today");
    ctx.key_standing.set_legacy_closed(true);
    let mut keys = vec![kl];
    ctx.retain_trusted(&l, &mut keys);
    assert!(keys.is_empty(), "legacy closed: dropped, on the fast path too");
    #[cfg(feature = "compliance")]
    {
        let members = super::knowledge_keys::member_keys_of(ctx);
        assert!(members.get(&l).is_none_or(|m| m.retained.is_empty() && m.revoked.is_empty()), "the knowledge layer does not offer it, and does not call it revoked");
    }
}

/// **#805's confirm round N2: a failed anchor append is retried through a fold.** Under `[persistence]`, the append of
/// N's kept certificate fails; the next fold, once the backoff has passed, offers it again, and it is journaled — the
/// merge offers every kept certificate, not only new ones. Seen failing first with the merge offering only certificates
/// it did not hold before: the certificate was never journaled.
/// On one thread (#926): its subject is not concurrency, and there a test build waits a minute for the journal
/// (`local_wait::bound_outside_one_thread_tests`), so a stalled disk cannot fail it.
#[tokio::test(flavor = "current_thread")]
async fn a_failed_anchor_append_is_retried_by_a_later_fold() {
    let base = fresh_dir("n2");
    let ((ca1, _), _) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some({
        let mut persistence = crate::config::PersistenceConfig::new(base.join("persist"));
        persistence.sync_mode = crate::config::SyncMode::Flush;
        persistence.snapshot_wal_threshold = 1_000;
        persistence.snapshot_interval_secs = 3_600;
        persistence
    });
    let a = started(&ia, &cfg).await;
    let ledger = &a.task_ctx.identity_ledger;
    assert!(all_durable(ledger).await, "start settled: {}", anchor_journal_counters(ledger));
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    ledger.hook_appends_for_test(None, Some(ledger.anchor_mark()));
    put(&a.task_ctx, &revocation::cert_record_key(&n, &kn), &n1);
    refold(&a.task_ctx);
    let mine = vec![(n.clone(), <[u8; 32]>::from(<sha2::Sha256 as sha2::Digest>::digest(&n1)))];
    assert!(!durable_for(ledger, &mine).await, "the first append failed");
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    refold(&a.task_ctx);
    assert!(durable_for(ledger, &mine).await, "retried by the later fold, durable");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#805's last item: the retry bookkeeping holds only kept certificates.** Under `[persistence]`, the append of N's
/// short-lived certificate fails, which leaves a backoff entry for it; once the certificate has expired and a fold drops
/// it, the entry is gone with it. Seen failing first with the pruning removed: the entry outlived the certificate.
/// On one thread (#926): its subject is not concurrency, and there a test build waits a minute for the journal
/// (`local_wait::bound_outside_one_thread_tests`), so a stalled disk cannot fail it.
#[tokio::test(flavor = "current_thread")]
async fn a_dropped_anchor_takes_its_retry_bookkeeping_with_it() {
    let base = fresh_dir("prune");
    let ((ca1, _), _) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some({
        let mut persistence = crate::config::PersistenceConfig::new(base.join("persist"));
        persistence.sync_mode = crate::config::SyncMode::Flush;
        persistence.snapshot_wal_threshold = 1_000;
        persistence.snapshot_interval_secs = 3_600;
        persistence
    });
    let a = started(&ia, &cfg).await;
    let ledger = &a.task_ctx.identity_ledger;
    assert!(all_durable(ledger).await, "start settled: {}", anchor_journal_counters(ledger));
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let kn = public(0x74);
    let until_ms = mycelium_core::sim_seam::wall_now_ms() + 3_000;
    let n1 = crate::tls::with_not_after_for_test(until_ms, || crate::test_util::certified(&ca1, &n, kn));
    ledger.hook_appends_for_test(None, Some(ledger.anchor_mark()));
    put(&a.task_ctx, &revocation::cert_record_key(&n, &kn), &n1);
    refold(&a.task_ctx);
    let mine = vec![(n.clone(), <[u8; 32]>::from(<sha2::Sha256 as sha2::Digest>::digest(&n1)))];
    assert!(!durable_for(ledger, &mine).await, "the append failed");
    assert!(ledger.anchor_bookkeeping_for_test(&n, &n1), "a backoff entry while the certificate is kept");
    put(&a.task_ctx, &revocation::cert_record_key(&n, &kn), b"hidden");
    ledger.hook_appends_for_test(None, Some(u64::MAX - 1));
    while mycelium_core::sim_seam::wall_now_ms() < until_ms + 1_100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    refold(&a.task_ctx);
    assert!(a.task_ctx.trusted_keys(&n).is_empty(), "expired and dropped");
    assert!(!ledger.anchor_bookkeeping_for_test(&n, &n1), "its bookkeeping went with it");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

fn persisted(base: &Path) -> crate::config::PersistenceConfig {
    let mut persistence = crate::config::PersistenceConfig::new(base.join("persist"));
    persistence.sync_mode = crate::config::SyncMode::Flush;
    persistence.snapshot_wal_threshold = 1_000;
    persistence.snapshot_interval_secs = 3_600;
    persistence
}

/// **The decision of 2026-11-17, on a live node: a long-lived, often-rotated peer does not exhaust the kept-anchor
/// budget.** N rotates forty times under one CA, each new key's certificate record folded as it arrives. A node keeps
/// its sixteen newest keys, so twenty-four of the forty anchors it journaled are dropped again — and before the
/// compaction the thirty-third was refused for good ("32 per node life"). Now the journal is compacted when the budget
/// is met: nothing is refused, every certificate the node keeps is journaled, and a restart reads back exactly the
/// sixteen newest keys as N's anchors, with every record hidden from the store. Seen failing first with the budget
/// refusing whenever the journal is full: anchors were refused, `anchors_durable_for(kept_certs())` answered `false`,
/// and the restarted node anchored N on older keys.
/// **Kept on two workers** (#926): its subject includes the identity watcher's fold running on another worker beside
/// the test's own folds — the livelock of 2026-11-21 hung this test — and the budget's spawned compaction running beside
/// them. On one thread neither runs concurrently. A stalled disk failed it two ways, both now fixed: with appends held in
/// flight while N rotated past them, the budget refused anchors although N kept sixteen (`journal_anchor` now refuses
/// nothing while a dropped anchor's append is in flight); and a compaction whose answer was lost counted nothing
/// removed (the dropped anchors are now counted on disk). Passing under a planted 6 s stall before the identity
/// journal's first, twentieth or thirty-third append, and before its rewrite; each failed before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_often_rotated_peer_does_not_exhaust_the_kept_anchor_budget() {
    let base = fresh_dir("compact");
    let ((ca1, _), _) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some(persisted(&base));
    let a = started(&ia, &cfg).await;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let ledger = Arc::clone(&a.task_ctx.identity_ledger);
    let mut keys = Vec::new();
    let mut paths = Vec::new();
    for i in 0..40 {
        let (k, cert) = member_cert(&base.join(format!("rot{i}")), &ca1, &n, None);
        let path = revocation::cert_record_key(&n, &k);
        put(&a.task_ctx, &path, &cert);
        refold(&a.task_ctx);
        keys.push(k);
        paths.push(path);
        // Distinct issuance milliseconds, so "newest" is the order of rotation.
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    // The budget's compaction runs off the fold's thread; the fold after it journals what it made room for.
    let t = Instant::now();
    loop {
        refold(&a.task_ctx);
        if all_durable(&ledger).await || t.elapsed() > Duration::from_secs(15) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(all_durable(&ledger).await, "every kept certificate is durable: {}", anchor_journal_counters(&ledger));
    assert_eq!(ledger.anchor_journal_refused.load(std::sync::atomic::Ordering::Relaxed), 0, "no anchor refused by the budget: {}", anchor_journal_counters(&ledger));
    // Read from the file, not from `compaction.removed`: that counts only a rewrite whose answer came back within the
    // journal's 5 s, and a stalled disk loses the answer of one that finished (#926). Without the compaction the file
    // would hold all forty. An append whose answer was lost is on disk and not counted as journaled — by design the node
    // may believe a record un-journaled that is on disk, never the reverse — so the budget never counted it and no
    // compaction is owed for it; a restart reads it back. Each such append is allowed for, and none on a disk that
    // answers in time (the bound is then 32, the budget).
    let on_disk = ledger.anchor_certs_on_disk_for_test(&n);
    let lost = ledger.anchor_append_failed.load(std::sync::atomic::Ordering::Relaxed) as usize;
    assert!(on_disk <= 40 - 8 + lost, "dropped anchors left the journal: {on_disk} of N's 40 certificates on disk; {}", anchor_journal_counters(&ledger));
    let newest: std::collections::HashSet<[u8; 32]> = keys[24..].iter().copied().collect();
    assert_eq!(a.task_ctx.trusted_keys(&n).into_iter().collect::<std::collections::HashSet<_>>(), newest);
    for p in &paths {
        put(&a.task_ctx, p, b"hidden");
    }
    a.shutdown().await;

    let a = started(&ia, &cfg).await;
    refold(&a.task_ctx);
    assert_eq!(a.task_ctx.trusted_keys(&n).into_iter().collect::<std::collections::HashSet<_>>(), newest, "the sixteen newest keys, from the compacted journal");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **A change of roots compacts before it answers** (the decision of 2026-11-17; the must-address item #805's confirm
/// round left for PR 2b): with the journal's budget for N full of anchors this node has dropped, the certificate a
/// change of roots keeps is journaled before `change_roots` returns — `anchors_durable_for(kept_certs())` is `true`
/// again, which is what a Narrowed phase waits on. The budget's own background compaction is held off, so only the
/// change of roots can have made room. Seen failing first with the compaction removed from `change_roots`: the kept
/// certificate was not journaled when it returned.
///
/// **On one thread, so its verdict does not depend on the disk** (#926; CI run 49096523411). Under a multi-thread
/// runtime the journal's 5 s timeout fires while the compaction's rewrite waits for the disk, and a stalled disk read as
/// `compaction.failed` and a kept anchor not journaled. On one thread a test build waits a minute
/// (`local_wait::bound_outside_one_thread_tests`). The fold needs no second worker:
/// `refresh_answers` runs it on the caller. Still seen failing with the compaction skipped in `change_roots`; passing
/// under a planted 6 s stall in the writer's rewrite, which failed it on two workers.
#[tokio::test(flavor = "current_thread")]
async fn a_change_of_roots_compacts_the_anchor_journal_before_it_answers() {
    let base = fresh_dir("compact-roots");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    cfg.persistence = Some(persisted(&base));
    let a = started(&ia, &cfg).await;
    let ledger = Arc::clone(&a.task_ctx.identity_ledger);
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    // Thirty-two old-CA anchors of N journaled: sixteen keys' worth kept, the budget full.
    let mut newest = None;
    for i in 0..32 {
        let (k, cert) = member_cert(&base.join(format!("rot{i}")), &ca1, &n, None);
        put(&a.task_ctx, &revocation::cert_record_key(&n, &k), &cert);
        refold(&a.task_ctx);
        newest = Some(k);
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    assert!(all_durable(&ledger).await, "the thirty-two anchors are journaled: {}", anchor_journal_counters(&ledger));
    assert_eq!(ledger.anchors_journaled_count_for_test(&n), 32, "the budget for N is full, sixteen of its records dead");
    ledger.block_spawned_compaction_for_test();
    // Widen, and N's newest key is re-issued under the successor.
    let kn = newest.unwrap();
    a.change_roots(a.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
    let (_, n2) = member_cert(&base, &ca2, &n, Some(kn));
    put(&a.task_ctx, &revocation::cert_record_key(&n, &kn), &n2);
    refold(&a.task_ctx);
    assert!(!ledger.anchor_journaled_for_test(&n, &n2), "the budget is full and nothing has compacted");
    // Narrow.
    let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
    a.change_roots(a2, vec![der2.clone()]).await.unwrap();
    assert!(ledger.anchor_journaled_for_test(&n, &n2), "journaled before the change of roots returned: {}", anchor_journal_counters(&ledger));
    assert!(all_durable(&ledger).await, "every kept certificate is durable again: {}", anchor_journal_counters(&ledger));
    assert_eq!(a.task_ctx.trusted_keys(&n), vec![kn]);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#812's review F1: a compaction does not hand a fail-closed peer back to legacy at the next restart** (the
/// decision of 2026-11-16, `deprecations.md` §117: a peer whose kept certificates no longer verify is trusted for
/// nothing, "never falling back to legacy"). Legacy is opened by hand: no 3.0 CA leaves it open. N is anchored under CA1; the
/// node widens, narrows to CA2, and N's record is hidden: N has an entry and no anchor, and no trusted key. The
/// journal is then compacted — or not, the control — and the node restarted on CA2's files with N's key in
/// `peer_keys`. Either way N still has its entry and no trusted key. The reviewer's test, adopted. Seen failing first
/// with every dead record removable: after the compaction and the restart N had no entry and its old key was trusted.
/// On one thread (#926): its subject is not concurrency, and there a test build waits a minute for the journal
/// (`local_wait::bound_outside_one_thread_tests`), so a stalled disk cannot fail it.
#[tokio::test(flavor = "current_thread")]
async fn a_compaction_then_a_restart_leaves_a_fail_closed_peer_fail_closed() {
    for compact in [false, true] {
        let base = fresh_dir(if compact { "f1-compacted" } else { "f1-control" });
        let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
        let (ia, mut cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
        cfg.persistence = Some(persisted(&base));
        let a = started(&ia, &cfg).await;
        let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let (kn, n1) = member_cert(&base, &ca1, &n, None);
        let path = revocation::cert_record_key(&n, &kn);
        put(&a.task_ctx, &path, &n1);
        a.task_ctx.peer_keys.pin().insert(n.clone(), vec![kn]);
        refold(&a.task_ctx);
        assert_eq!(a.task_ctx.trusted_keys(&n), vec![kn]);
        assert!(all_durable(&a.task_ctx.identity_ledger).await, "every kept certificate journaled: {}", anchor_journal_counters(&a.task_ctx.identity_ledger));
        // A second peer, anchored under CA1 only: its record is dead after the narrow, so the compaction has work.
        let m = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let (km, m1) = member_cert(&base, &ca1, &m, None);
        put(&a.task_ctx, &revocation::cert_record_key(&m, &km), &m1);
        let (km2, m2) = member_cert(&base.join("m2"), &ca1, &m, None);
        put(&a.task_ctx, &revocation::cert_record_key(&m, &km2), &m2);
        refold(&a.task_ctx);
        a.change_roots(a.task_ctx.tls.get().unwrap().node_record(), vec![der1.clone(), der2.clone()]).await.unwrap();
        let a2 = crate::test_util::certified_again(&ca2, &ia, a.task_ctx.tls.get().unwrap());
        a.change_roots(a2.clone(), vec![der2.clone()]).await.unwrap();
        a.task_ctx.key_standing.set_legacy_closed(false);
        assert!(revocation::has_anchor_entry_for_test(&a.task_ctx.identity_ledger, &n));
        assert!(a.task_ctx.trusted_keys(&n).is_empty(), "in-process: fails closed");
        put(&a.task_ctx, &path, b"hidden");
        refold(&a.task_ctx);
        if compact {
            let removed = a.task_ctx.identity_ledger.compact_anchor_journal().await;
            assert!(removed >= 1, "the compaction had dead records to remove ({removed})");
        }
        a.shutdown().await;

        let cert_file = base.join("a2.cert.pem");
        std::fs::write(&cert_file, pem(&a2)).unwrap();
        let mut cfg2 = cfg.clone();
        let tls2 = cfg2.tls.as_mut().unwrap();
        tls2.cert_pem = Some(cert_file);
        tls2.ca_cert_pem = Some(ca2.join("ca-cert.pem"));
        let a = started(&ia, &cfg2).await;
        a.task_ctx.key_standing.set_legacy_closed(false);
        a.task_ctx.peer_keys.pin().insert(n.clone(), vec![kn]);
        refold(&a.task_ctx);
        assert!(revocation::has_anchor_entry_for_test(&a.task_ctx.identity_ledger, &n), "compact={compact}: N's entry is rebuilt at the restart");
        assert!(a.task_ctx.trusted_keys(&n).is_empty(), "compact={compact}: N still fails closed, never legacy");
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// **A fold's ticket is answered only by a fold that started after it, under roots no older than the waiter's**
/// (#822's review, A). Six waiters take 150 tickets each while a thread folds without pause and another re-activates
/// the roots every 15 ms (each activation cuts the folds running across it), the fold slowed by a varying plant.
/// Every ticket is answered within 20 s, by a fold that started after it was taken, and the standing it leaves was
/// judged under a roots generation no older than the one when it was taken. Seen failing first with the fold reading
/// the ticket after its run instead of at its start ("answered with no fold started after the ticket"), and with the
/// old waiter (a waiter not answered in 20 s).
///
/// The 20 s per ticket is also measured from outside the waiters. A waiter's own clock is read only between its calls to
/// `refresh_answers`, so a waiter held inside one (the #835/#836 family, fixed by #848: a waiter kept folding for the
/// continuous folder) used to surface only as the 120 s total, with nothing to say which waiter stalled or where. Now a
/// waiter that answers no ticket for 20 s fails the test, and the message gives every waiter's ticket count. The outer
/// bound is the same 20 s per-ticket contract the waiters already assert, not a new one; the 120 s total stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tickets_are_answered_under_a_busy_fold_and_changing_roots() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    let base = fresh_dir("tickets");
    let ((ca1, der1), _) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = Arc::clone(&a.task_ctx);
    let t = Arc::clone(ctx.tls.get().unwrap());
    for i in 0..8 {
        let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let (k, c) = member_cert(&base.join(format!("m{i}")), &ca1, &n, None);
        put(&ctx, &revocation::cert_record_key(&n, &k), &c);
    }
    let starts = Arc::new(AtomicU64::new(0));
    let s = Arc::clone(&starts);
    ctx.identity_ledger.fold_plant.store(Some(Arc::new(Box::new(move || {
        let n = s.fetch_add(1, SeqCst);
        std::thread::sleep(Duration::from_micros((n * 7919) % 1500));
    }))));
    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    {
        let (c, st) = (Arc::clone(&ctx), Arc::clone(&stop));
        threads.push(std::thread::spawn(move || {
            while !st.load(SeqCst) {
                revocation::refresh(&c);
                std::thread::yield_now();
            }
        }));
    }
    let changes = Arc::new(AtomicU64::new(0));
    {
        let (tt, st, d, g) = (Arc::clone(&t), Arc::clone(&stop), der1.clone(), Arc::clone(&changes));
        threads.push(std::thread::spawn(move || {
            while !st.load(SeqCst) {
                tt.activate(tt.reroot_material(tt.node_record(), vec![d.clone()]).unwrap()).unwrap();
                g.fetch_add(1, SeqCst);
                std::thread::sleep(Duration::from_millis(15));
            }
        }));
    }
    let (tx, rx) = std::sync::mpsc::channel::<Result<u64, String>>();
    let progress: Arc<Vec<AtomicU64>> = Arc::new((0..6).map(|_| AtomicU64::new(0)).collect());
    for w in 0..6 {
        let (c, sts, tt, tx, pr) = (Arc::clone(&ctx), Arc::clone(&starts), Arc::clone(&t), tx.clone(), Arc::clone(&progress));
        std::thread::spawn(move || {
            let mut worst = 0u128;
            for i in 0..150 {
                let starts_before = sts.load(SeqCst);
                let generation = tt.roots_generation();
                let ticket = revocation::fold_ticket(&c);
                let t0 = Instant::now();
                while !revocation::refresh_answers(&c, ticket) {
                    if t0.elapsed() > Duration::from_secs(20) {
                        let _ = tx.send(Err(format!("waiter {w}, ticket {i}: not answered in 20 s")));
                        return;
                    }
                    std::thread::yield_now();
                }
                worst = worst.max(t0.elapsed().as_micros());
                pr[w].fetch_add(1, SeqCst);
                if sts.load(SeqCst) <= starts_before {
                    let _ = tx.send(Err(format!("waiter {w}, ticket {i}: answered with no fold started after the ticket")));
                    return;
                }
                match c.key_standing.judged_under() {
                    Some(j) if j >= generation => {}
                    other => {
                        let _ = tx.send(Err(format!("waiter {w}, ticket {i}: judged under {other:?}, older than {generation} at the ticket")));
                        return;
                    }
                }
            }
            let _ = tx.send(Ok(worst as u64));
        });
    }
    drop(tx);
    // Each waiter answers a ticket within 20 s of its last one, read from outside the waiter, and all finish within
    // 120 s; a failure gives every waiter's ticket count.
    let tickets = |p: &[AtomicU64]| p.iter().enumerate().map(|(i, n)| format!("w{i} {}", n.load(SeqCst))).collect::<Vec<_>>().join(", ");
    let total = Instant::now();
    let mut outcome = Ok(0);
    let mut finished = 0;
    let mut seen: Vec<(u64, Instant)> = (0..6).map(|_| (0, Instant::now())).collect();
    while finished < 6 && outcome.is_ok() {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(Ok(w)) => {
                finished += 1;
                outcome = outcome.map(|m: u64| m.max(w));
            }
            Ok(Err(e)) => outcome = Err(format!("{e} (tickets per waiter: {})", tickets(&progress))),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                outcome = Err(format!("a waiter's thread ended without an answer (tickets per waiter: {})", tickets(&progress)))
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if outcome.is_err() {
            break;
        }
        for (w, (last, at)) in seen.iter_mut().enumerate() {
            let now = progress[w].load(SeqCst);
            if now != *last || now == 150 {
                (*last, *at) = (now, Instant::now());
            } else if at.elapsed() > Duration::from_secs(20) {
                outcome = Err(format!(
                    "waiter {w}: no ticket answered in 20 s, at {now} of 150 ({} folds, {} changes of roots; tickets per waiter: {})",
                    starts.load(SeqCst),
                    changes.load(SeqCst),
                    tickets(&progress)
                ));
                break;
            }
        }
        if outcome.is_ok() && finished < 6 && total.elapsed() > Duration::from_secs(120) {
            outcome = Err(format!("the waiters did not finish in 120 s (tickets per waiter: {})", tickets(&progress)));
        }
    }
    stop.store(true, SeqCst);
    for h in threads {
        h.join().unwrap();
    }
    ctx.identity_ledger.fold_plant.store(None);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
    let worst = outcome.unwrap_or_else(|e| panic!("{e}"));
    eprintln!("tickets: {} folds, {} changes of roots, worst wait {worst} µs", starts.load(SeqCst), changes.load(SeqCst));
}

/// **A fold cut short by a change of roots answers no ticket** (#822's review, A). A ticket is taken; the first fold
/// meets a narrowing of the roots inside its merge (the `MERGE_PLANT`), so it merges nothing and runs again. At the
/// second fold's start the ticket is not answered; after it, it is. Seen failing first with every fold answering,
/// whole or not: the cut fold answered the ticket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_cut_short_by_a_change_of_roots_answers_no_ticket() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    let base = fresh_dir("cut-fold");
    let ((ca1, der1), (ca2, der2)) = ca_and_successor(&base);
    let (ia, cfg) = node_cfg(&base, "a", &ca1, &ca1.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = Arc::clone(&a.task_ctx);
    let t = Arc::clone(ctx.tls.get().unwrap());
    a.change_roots(t.node_record(), vec![der1, der2.clone()]).await.unwrap();
    // No watcher from here: every fold is this test's, on this thread, where the merge plant runs.
    a.shutdown().await;
    let n = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (kn, n1) = member_cert(&base, &ca1, &n, None);
    put(&ctx, &revocation::cert_record_key(&n, &kn), &n1);
    let a2 = crate::test_util::certified_again(&ca2, &ia, &t);
    let ticket = revocation::fold_ticket(&ctx);
    let narrow = Arc::clone(&t);
    revocation::MERGE_PLANT.with(|p| {
        *p.borrow_mut() = Some(Box::new(move || {
            narrow.activate(narrow.reroot_material(a2.clone(), vec![der2.clone()]).unwrap()).unwrap();
        }))
    });
    let folds = Arc::new(AtomicU64::new(0));
    let early = Arc::new(AtomicBool::new(false));
    let (f, e, c) = (Arc::clone(&folds), Arc::clone(&early), Arc::downgrade(&ctx));
    ctx.identity_ledger.fold_plant.store(Some(Arc::new(Box::new(move || {
        if f.fetch_add(1, SeqCst) == 1 && let Some(c) = c.upgrade() {
            // At the second fold's start the first, cut by the change of roots, must not have answered.
            e.store(revocation::refresh_answers(&c, ticket), SeqCst);
        }
    }))));
    revocation::refresh(&ctx);
    ctx.identity_ledger.fold_plant.store(None);
    assert!(folds.load(SeqCst) >= 2, "the cut fold ran again ({} folds)", folds.load(SeqCst));
    assert!(!early.load(SeqCst), "a fold cut short by a change of roots answered the ticket");
    assert!(revocation::refresh_answers(&ctx, ticket), "the whole fold after it did");
    let _ = std::fs::remove_dir_all(&base);
}

/// A node with no watcher, over the first CA of two, and `n` members whose records it holds: every fold is the test's.
async fn quiet_node_with_members(base: &Path, n: usize) -> (Arc<TaskCtx>, Arc<crate::tls::NodeTls>, NodeId, [(PathBuf, Vec<u8>); 2], Vec<(NodeId, [u8; 32], Vec<u8>)>) {
    let (one, two) = ca_and_successor(base);
    let (ia, cfg) = node_cfg(base, "a", &one.0, &one.0.join("ca-cert.pem"), vec![]);
    let a = started(&ia, &cfg).await;
    let ctx = Arc::clone(&a.task_ctx);
    let tls = Arc::clone(ctx.tls.get().unwrap());
    a.shutdown().await;
    let members = (0..n).map(|i| {
        // Nobody dials them. A fold visits them before the node itself, by the order of the ids.
        let id = NodeId::new(&format!("10.0.0.{}", i + 1), 7000).unwrap();
        let (key, record) = member_cert(&base.join(format!("m{i}")), &one.0, &id, None);
        put(&ctx, &revocation::cert_record_key(&id, &key), &record);
        (id, key, record)
    }).collect();
    (ctx, tls, ia, [one, two], members)
}

/// `record` with one bit of the CA's signature changed: the certificate is genuine and its endorsement is not.
fn misendorsed(record: &[u8], byte: usize) -> Vec<u8> {
    let mut junk = record.to_vec();
    let at = junk.len() - 1 - byte;
    junk[at] ^= 1;
    junk
}

/// **A change of roots checks no endorsement again** (#1200's CI: with each one checked again under every generation, a fold took
/// as long as the test leaves between two changes of roots, and almost every fold was cut). Three members' records, and one whose
/// endorsement is not genuine: each endorsement is checked once, while the roots widen, narrow and widen again, and the
/// refused one stays refused. What depends on the roots is judged each time: narrowing takes the members' standing away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_roots_checks_no_endorsement_again() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = fresh_dir("endorsed-once");
    let (ctx, t, ia, [(_, der1), (ca2, der2)], members) = quiet_node_with_members(&base, 4).await;
    let (junk, key, record) = &members[3];
    put(&ctx, &revocation::cert_record_key(junk, key), &misendorsed(record, 0));
    let trusted = || members.iter().map(|(n, ..)| ctx.trusted_keys(n).len()).collect::<Vec<_>>();
    let roots = |record: Vec<u8>, ders: Vec<Vec<u8>>| {
        t.activate(t.reroot_material(record, ders).unwrap()).unwrap();
        refold(&ctx);
    };
    refold(&ctx);
    let checked = || ctx.identity_ledger.endorsements_checked.load(SeqCst);
    let first = checked();
    assert!(first >= 4, "each was checked ({first})");
    assert_eq!(trusted(), [1, 1, 1, 0]);
    let own = t.node_record();
    let own2 = crate::test_util::certified_again(&ca2, &ia, &t);
    roots(own.clone(), vec![der1.clone(), der2.clone()]);
    assert_eq!((trusted(), checked()), (vec![1, 1, 1, 0], first), "widened");
    roots(own2, vec![der2.clone()]);
    assert_eq!((trusted(), checked()), (vec![0, 0, 0, 0], first), "narrowed: the chain is judged again and fails");
    roots(own, vec![der1, der2]);
    assert_eq!((trusted(), checked()), (vec![1, 1, 1, 0], first), "widened again");
    let _ = std::fs::remove_dir_all(&base);
}

/// **A key that ended stays ended when the CA behind its revocation is trusted no more.** Neither certificate in the record proves
/// anything then, so it would not count if it came now; what this node has counted stands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_stays_ended_after_the_ca_behind_its_revocation_is_gone() {
    let base = fresh_dir("ended-stays");
    let (ctx, t, ia, [(ca1, _), (ca2, der2)], _) = quiet_node_with_members(&base, 0).await;
    let n = NodeId::new("10.0.0.9", 7000).unwrap();
    let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let ended = key(1).verifying_key().to_bytes();
    let old = crate::test_util::certified(&ca1, &n, ended);
    std::thread::sleep(Duration::from_millis(5));
    let next = crate::test_util::certified(&ca1, &n, key(2).verifying_key().to_bytes());
    let (path, bytes) = crate::test_util::revocation_by(&n, t.fleet(), (&crate::test_util::secret_pair(&key(2)), &next), (ended, &old), crate::RevocationKind::Stolen, 1);
    put(&ctx, &path, &bytes);
    refold(&ctx);
    let before = ctx.key_standing.end_of(&n, &ended).is_some();
    let own2 = crate::test_util::certified_again(&ca2, &ia, &t);
    t.activate(t.reroot_material(own2, vec![der2]).unwrap()).unwrap();
    refold(&ctx);
    let after = ctx.key_standing.end_of(&n, &ended).is_some();
    let _ = std::fs::remove_dir_all(&base);
    assert!(before, "setup: counted");
    assert!(after, "BACK: the ended key, with the CA that certified both");
}

/// **A kept key is judged again though its record is gone from the store.** A member's certificate record is deleted there, which takes
/// no trust away; then its CA is trusted no more, and that does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_key_without_a_record_is_judged_again_when_the_roots_change() {
    let base = fresh_dir("kept-alone");
    let (ctx, t, ia, [_, (ca2, der2)], members) = quiet_node_with_members(&base, 1).await;
    let (n, key, _) = &members[0];
    refold(&ctx);
    let _ = mycelium_core::ops::kv_delete(&ctx, Arc::from(revocation::cert_record_key(n, key).as_str()));
    refold(&ctx);
    let kept = ctx.trusted_keys(n).len();
    let own2 = crate::test_util::certified_again(&ca2, &ia, &t);
    t.activate(t.reroot_material(own2, vec![der2]).unwrap()).unwrap();
    refold(&ctx);
    let after = ctx.trusted_keys(n).len();
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(kept, 1, "a deletion takes no trust away");
    assert_eq!(after, 0, "TRUSTED: a key whose CA is trusted no more, because its record is gone");
}

/// **Nor a revocation.** What a node's key signed is known for good, whether it holds or not; the certificates beside it are judged
/// again and their endorsements are not. A record that no CA here signed is tried again only when the CA keys changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_of_roots_checks_no_revocation_again() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = fresh_dir("revoked-once");
    let (ctx, t, _, [(ca1, der1), (_, der2)], _) = quiet_node_with_members(&base, 0).await;
    let n = NodeId::new("10.0.0.9", 7000).unwrap();
    let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let record = |seed: u8| crate::test_util::certified(&ca1, &n, key(seed).verifying_key().to_bytes());
    let old = record(1);
    std::thread::sleep(Duration::from_millis(5));
    let next = record(2);
    let ended = key(1).verifying_key().to_bytes();
    let by_next = |kind| crate::test_util::revocation_by(&n, t.fleet(), (&crate::test_util::secret_pair(&key(2)), &next), (ended, &old), kind, 1);
    let (path, genuine) = by_next(crate::RevocationKind::Stolen);
    put(&ctx, &path, &genuine);
    let (path, not_signed) = by_next(crate::RevocationKind::Retired);
    let mut not_signed = crate::SignedRevocation::decode(&not_signed).unwrap();
    not_signed.revocation.stamp += 1;
    put(&ctx, &path, &not_signed.encode());
    let pem = mycelium_core::tls::node_record::to_pem(&old).unwrap();
    let mut by_no_ca = crate::revoke_node_key(&ca1, &n, crate::RevokedKey::Certificate(&pem), crate::RevocationKind::Stolen, 1, None).unwrap();
    by_no_ca.revocation.reason = Some("changed".into());
    put(&ctx, &by_no_ca.path(), &by_no_ca.encode());

    let ledger = &ctx.identity_ledger;
    let seen = || (ledger.revocations_checked.load(SeqCst), ledger.endorsements_checked.load(SeqCst), ctx.key_standing.end_of(&n, &ended).is_some());
    refold(&ctx);
    let (_, endorsements, _) = seen();
    let mut found = vec![seen()];
    for ders in [vec![der1.clone(), der2.clone()], vec![der1.clone()], vec![der1, der2]] {
        t.activate(t.reroot_material(t.node_record(), ders).unwrap()).unwrap();
        refold(&ctx);
        refold(&ctx);
        found.push(seen());
    }
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(found, [3, 4, 5, 6].map(|checks| (checks, endorsements, true)), "(revocations checked, endorsements checked, the key ended): the CA's once for each change of its keys, the node's own two never again");
}

/// **A revocation under a certificate of the next CA counts once that CA is trusted**: what was found of its certificates under the
/// roots before does not stand under those after. The certificate has ended by then: while one is valid the fold also takes it in as
/// the key's own, and so hides which of the two the revocation counts by.
#[tokio::test]
async fn a_revocation_certified_by_the_next_ca_counts_once_that_ca_is_trusted() {
    let base = fresh_dir("revoked-by-next");
    let (ctx, t, _, [(ca1, der1), (ca2, der2)], _) = quiet_node_with_members(&base, 0).await;
    let n = NodeId::new("10.0.0.9", 7000).unwrap();
    let key = |seed: u8| ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
    let ended = key(1).verifying_key().to_bytes();
    let old = crate::test_util::certified(&ca1, &n, ended);
    std::thread::sleep(Duration::from_millis(5));
    let hour = 3_600_000;
    let next = mycelium_core::tls::with_not_after_for_test(mycelium_core::sim_seam::wall_now_ms() + hour, || crate::test_util::certified(&ca2, &n, key(2).verifying_key().to_bytes()));
    let (path, bytes) = crate::test_util::revocation_by(&n, t.fleet(), (&crate::test_util::secret_pair(&key(2)), &next), (ended, &old), crate::RevocationKind::Stolen, 1);
    put(&ctx, &path, &bytes);
    mycelium_core::sim_seam::step_wall_clock_for_test(2 * hour as i64);
    refold(&ctx);
    let before = ctx.key_standing.end_of(&n, &ended).is_some();
    t.activate(t.reroot_material(t.node_record(), vec![der1, der2]).unwrap()).unwrap();
    refold(&ctx);
    let after = ctx.key_standing.end_of(&n, &ended).is_some();
    mycelium_core::sim_seam::step_wall_clock_for_test(0);
    let _ = std::fs::remove_dir_all(&base);
    assert!(!before, "no CA trusted yet certified the key that signed it");
    assert!(after, "NOT COUNTED: the verdict from before the change of roots still stands");
}

/// **A fold cut short keeps the endorsements it checked.** The roots change inside the first node's merge, after its record was
/// checked: the fold that follows checks the two others and not that one again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fold_cut_short_keeps_the_endorsements_it_checked() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = fresh_dir("endorsed-cut");
    let (ctx, t, _, [(_, der1), _], members) = quiet_node_with_members(&base, 3).await;
    let before = ctx.identity_ledger.endorsements_checked.load(SeqCst);
    let changed = Arc::clone(&t);
    revocation::MERGE_PLANT.with(|p| {
        *p.borrow_mut() = Some(Box::new(move || changed.activate(changed.reroot_material(changed.node_record(), vec![der1]).unwrap()).unwrap()))
    });
    let generation = t.roots_generation();
    refold(&ctx);
    assert_eq!(t.roots_generation(), generation + 1, "the roots changed during the fold");
    assert!(members.iter().all(|(n, ..)| ctx.trusted_keys(n).len() == 1), "every member stands");
    // The node's own record, checked as it started, is not one of the three.
    assert_eq!(ctx.identity_ledger.endorsements_checked.load(SeqCst) - before, 3, "each member's endorsement is checked once");
    let _ = std::fs::remove_dir_all(&base);
}

/// **What is known of the endorsements goes with the records**, and junk pushes nothing out. Forty records with a changed
/// endorsement lie beside a member's genuine one, and one alone under a node that does not exist. While they are there nothing is
/// checked twice, and once they are gone the memory holds the genuine record and no trace of the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_known_of_junk_goes_with_it_and_pushes_nothing_out() {
    use std::sync::atomic::Ordering::SeqCst;
    let base = fresh_dir("endorsed-junk");
    let (ctx, _, _, [(ca1, _), _], members) = quiet_node_with_members(&base, 1).await;
    let (n, key, record) = &members[0];
    let ghost = NodeId::new("127.0.0.1", alloc_port()).unwrap();
    let (ghost_key, ghost_record) = member_cert(&base.join("ghost"), &ca1, &ghost, None);
    let mut junk: Vec<(String, Vec<u8>)> = (0..40).map(|i| {
        let path = revocation::cert_record_key(n, key);
        let (dir, last) = path.rsplit_once('/').unwrap();
        (format!("{dir}/junk{i}/{last}"), misendorsed(record, i))
    }).collect();
    junk.push((revocation::cert_record_key(&ghost, &ghost_key), misendorsed(&ghost_record, 0)));
    junk.iter().for_each(|(path, bytes)| put(&ctx, path, bytes));
    refold(&ctx);
    let held = |n: &NodeId| ctx.identity_ledger.endorsed.held(n);
    assert_eq!((held(n), held(&ghost)), (41, 1));
    let checked = ctx.identity_ledger.endorsements_checked.load(SeqCst);
    // The cache in front is shared and is emptied when it is full: junk can do that.
    revocation::clear_cert_cache_for_test(&ctx.identity_ledger);
    refold(&ctx);
    assert_eq!(ctx.identity_ledger.endorsements_checked.load(SeqCst), checked, "none is checked twice");
    for (path, _) in &junk {
        let _ = mycelium_core::ops::kv_delete(&ctx, Arc::from(path.as_str()));
    }
    refold(&ctx);
    assert_eq!((held(n), held(&ghost)), (1, 0), "the junk is forgotten with its records");
    revocation::clear_cert_cache_for_test(&ctx.identity_ledger);
    refold(&ctx);
    assert_eq!((ctx.trusted_keys(n).len(), ctx.identity_ledger.endorsements_checked.load(SeqCst)), (1, checked), "the genuine one is still known");
    let _ = std::fs::remove_dir_all(&base);
}

/// **A pass with a wrong clock refuses nobody for good** (#1204's review). A verdict is kept for as long as the clock is on the
/// same side of the certificate's two dates as when it was reached, in the fold's cache and in the client certificates': a clock
/// 80 years ahead refuses a genuine certificate as ended, one 20 years behind as not yet valid, and each time the certificate
/// counts again once the clock is right. Seen failing first: the refusal was kept until the certificate's own end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pass_with_a_wrong_clock_refuses_nobody_for_good() {
    use mycelium_core::sim_seam::step_wall_clock_for_test as step;
    const YEAR: i64 = 365 * 86_400_000;
    let base = fresh_dir("wrong-clock");
    let (ctx, t, _, [(ca1, _), _], members) = quiet_node_with_members(&base, 2).await;
    let (client, _) = crate::tls::issue_client_cert(&ca1, "fleet", "forecaster", &base.join("client")).unwrap();
    let client = der(&client);
    let trusted = || members.iter().map(|(n, ..)| ctx.trusted_keys(n).len()).collect::<Vec<_>>();
    let (nodes, clients) = (revocation::IdentityLedger::default(), client_cert::ClientCertLedger::default());
    let mut seen = Vec::new();
    for (clock, years) in [("right", 0), ("80 years ahead", 80), ("right again", 0), ("20 years behind", -20), ("right once more", 0)] {
        step(years * YEAR);
        refold(&ctx);
        let node = revocation::cert_verdict_for_test(&nodes, &t, &members[0].2, || {});
        let client = client_cert::client_verdict_for_test(&clients, &t, &client, || {});
        // What a node keeps of a peer it knew survives a clock that went back; one that went ahead ends every certificate.
        seen.push((clock, node, client, trusted()));
    }
    step(0);
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(seen, [
        ("right", true, true, vec![1, 1]),
        ("80 years ahead", false, false, vec![0, 0]),
        ("right again", true, true, vec![1, 1]),
        ("20 years behind", false, false, vec![1, 1]),
        ("right once more", true, true, vec![1, 1]),
    ]);
}

/// **A copy of a commitment that is not one is read once while the roots are the same**, by its whole value; under other roots it is read
/// again, since it can be one then. One that differs in its last byte is another value.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bad_copy_of_a_commitment_is_checked_once_under_the_same_roots() {
    use super::ca_commit::{self, CA_COMMIT_PREFIX};
    let base = fresh_dir("bad-copy");
    let (ctx, t, ia, [_, (ca2, der2)], _) = quiet_node_with_members(&base, 0).await;
    // The second CA's commitment: not one that a node which trusts the first alone can take.
    let (file, _) = crate::tls::commit_successor(&ca2, &base.join("ca3")).unwrap();
    let genuine = std::fs::read(file).unwrap();
    let state = &ctx.ca_commitment;
    let (checked, unverified) = (|| state.checked.load(std::sync::atomic::Ordering::Relaxed), || state.unverified.load(std::sync::atomic::Ordering::Relaxed));
    let at = |n: u32| format!("{CA_COMMIT_PREFIX}10.0.0.{n}:7000/x");
    for n in 1..=3 {
        put(&ctx, &at(n), &genuine);
    }
    for n in 10..60 {
        put(&ctx, &at(n), format!("junk {n}").as_bytes());
    }
    let begun = checked();
    ca_commit::scan(&ctx);
    let first = checked() - begun;
    for _ in 0..3 {
        ca_commit::scan(&ctx);
    }
    let later = checked() - begun - first;
    put(&ctx, &at(4), &[&genuine[..], b"\n"].concat());
    ca_commit::scan(&ctx);
    let other = checked() - begun - first - later;
    let counted = unverified();
    let own2 = crate::test_util::certified_again(&ca2, &ia, &t);
    t.activate(t.reroot_material(own2, vec![der2]).unwrap()).unwrap();
    ca_commit::scan(&ctx);
    let under_others = checked() - begun - first - later - other;
    let taken = unverified() == counted;
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!((first, later, other, under_others), (51, 0, 1, 52), "(values checked at the first scan, at three more, for one that differs, under other roots)");
    assert!(taken, "MISSED: the genuine one, when its CA is trusted");
}
