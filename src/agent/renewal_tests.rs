//! **A certificate is made again before it ends, and nothing is lost when it does**: at the owner, which publishes and presents
//! the new one, and at every peer, which keeps the one that ends last.
use super::*;
use crate::test_util::alloc_port;
use mycelium_core::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
use mycelium_core::tls::{self, node_record, NodeRecord};
use std::path::{Path, PathBuf};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-renew-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(port: u16, tls: crate::TlsConfig, bootstrap: Vec<NodeId>, data: Option<PathBuf>) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.bootstrap_peers = bootstrap;
    cfg.reconnect_backoff_secs = 1;
    cfg.tls = Some(tls);
    cfg.persistence = data.map(|d| {
        let mut p = crate::config::PersistenceConfig::new(d);
        p.sync_mode = crate::config::SyncMode::Flush;
        p
    });
    cfg
}

/// A node that signs for itself with the CA in `dir`.
fn beside(dir: &Path) -> crate::TlsConfig {
    let mut tls = crate::TlsConfig::default();
    tls.auto_cert_dir = dir.to_path_buf();
    tls
}

/// A node whose certificate was issued elsewhere: `<dir>/node.cert.pem` and its key, beside the CA's certificate alone.
fn issued(ca: &Path, dir: &Path, node: &NodeId, ends: u64) -> crate::TlsConfig {
    std::fs::create_dir_all(dir).unwrap();
    let (cert, key) = tls::with_not_after_for_test(ends, || crate::issue_node_cert(ca, node, &dir.join("made"))).unwrap();
    std::fs::rename(cert, dir.join("node.cert.pem")).unwrap();
    std::fs::rename(key, dir.join("node.key.pem")).unwrap();
    std::fs::copy(ca.join("ca-cert.pem"), dir.join("ca-cert.pem")).unwrap();
    let mut tls = beside(dir);
    tls.cert_pem = Some(dir.join("node.cert.pem"));
    tls.key_pem = Some(dir.join("node.key.pem"));
    tls
}

/// The CA certifies the key in `dir`'s certificate again, until `ends`, and the operator copies the file over.
fn renew(ca: &Path, dir: &Path, node: &NodeId, ends: u64) {
    let file = dir.join("node.cert.pem");
    let old = node_record::from_pem(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let r = NodeRecord::parse(&old).unwrap();
    let new = tls::with_not_after_for_test(ends, || tls::issue_node_cert_for_key(ca, node, &r.pair().unwrap(), Some(r.first_issued_ms), r.identity.issued_ms.unwrap())).unwrap();
    std::fs::write(&file, node_record::to_pem(&new).unwrap()).unwrap();
}

async fn started(cfg: GossipConfig) -> (NodeId, GossipAgent) {
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let a = GossipAgent::new(id.clone(), cfg);
    a.start().await.unwrap();
    (id, a)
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

/// Whether `at` trusts the key `of` runs with, judged now.
fn trusts(at: &GossipAgent, of: &GossipAgent) -> bool {
    revocation::refresh_through_for_test(&at.task_ctx);
    at.task_ctx.trusted_keys(&of.node_id).contains(&of.identity_public_key().unwrap())
}

/// **A node whose certificate was renewed is trusted past the end of the old one.** It ran under a certificate that ends in an
/// hour, was given one that ends in a year, and was started again. Then the hour passes.
///
/// Seen failing first: the node went on publishing the old certificate it found in its store, and its peer, which had never seen
/// the new one, trusted it for nothing once the old one had ended.
#[tokio::test]
async fn a_renewed_node_is_trusted_when_its_old_certificate_ends() {
    let dir = fresh("ends");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    let (ib, b) = started(config(alloc_port(), beside(&ca), vec![], None)).await;
    let port = alloc_port();
    let node = NodeId::new("127.0.0.1", port).unwrap();
    let now = wall_now_ms();
    let cfg = config(port, issued(&ca, &own, &node, now + HOUR), vec![ib], Some(dir.join("data")));
    let (_, n) = started(cfg.clone()).await;
    let before = within(20, || trusts(&b, &n)).await;
    n.shutdown().await;
    drop(n);
    renew(&ca, &own, &node, now + 365 * DAY);
    let (_, n) = started(cfg).await;
    let path = revocation::cert_record_key(&node, &n.identity_public_key().unwrap());
    let renewed = n.task_ctx.tls.get().unwrap().node_record();
    let arrived = within(10, || b.kv().get(&path).as_deref() == Some(&renewed[..])).await;
    let still = trusts(&b, &n);
    step(2 * HOUR as i64);
    let after = trusts(&b, &n);
    step(0);
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(before && still, "setup: {before} {still}");
    assert!(after, "LOST: the peer trusts the renewed node for nothing once the old certificate has ended");
    assert!(arrived, "and the new one is published at the start");
}

/// The session `from` holds to `to`: its writer, and how many connections that has made. `None` while it has none.
fn session(from: &GossipAgent, to: &NodeId) -> Option<(usize, u64)> {
    let writers = from.peer_writers.pin();
    let e = writers.get(to).filter(|e| e.connected.load(std::sync::atomic::Ordering::Acquire))?;
    Some((Arc::as_ptr(&e.link) as usize, e.link.connections_made()))
}

/// **A running node takes a renewed certificate without a restart**: it presents it, publishes it, and is trusted past the end of
/// the old one, with the key it had. Neither of the two sessions with its peer ends: the writers are the same, and made no second
/// connection. A file cut short, and one of another key, change nothing.
///
/// Seen failing first: nothing but a start read the file.
#[tokio::test]
async fn a_running_node_takes_a_renewed_certificate_and_no_other() {
    let dir = fresh("live");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    let (ib, b) = started(config(alloc_port(), beside(&ca), vec![], None)).await;
    let port = alloc_port();
    let node = NodeId::new("127.0.0.1", port).unwrap();
    let now = wall_now_ms();
    let (_, n) = started(config(port, issued(&ca, &own, &node, now + HOUR), vec![ib.clone()], None)).await;
    let known = within(20, || trusts(&b, &n)).await;
    let sessions = || Some((session(&n, &ib)?, session(&b, &node)?));
    let both = within(20, || sessions().is_some()).await;
    let before = sessions();
    let (key, tls) = (n.identity_public_key().unwrap(), Arc::clone(n.task_ctx.tls.get().unwrap()));
    let was = tls.node_record();
    let file = own.join("node.cert.pem");
    let whole = std::fs::read_to_string(&file).unwrap();
    // Cut short in the copying, and somebody else's.
    std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
    let cut = renewal::take_renewed(&n.task_ctx);
    crate::issue_node_cert(&ca, &node, &dir.join("another")).unwrap();
    let name = node.as_str().replace([':', '.'], "_");
    std::fs::copy(dir.join(format!("another/{name}.cert.pem")), &file).unwrap();
    let alone = renewal::take_renewed(&n.task_ctx);
    let (key_file, own_key) = (own.join("node.key.pem"), std::fs::read(own.join("node.key.pem")).unwrap());
    std::fs::copy(dir.join(format!("another/{name}.key.pem")), &key_file).unwrap();
    let foreign = renewal::take_renewed(&n.task_ctx);
    renewal::round(&n.task_ctx);
    std::fs::write(&key_file, own_key).unwrap();
    let unchanged = tls.node_record() == was && tls.verifying_key_bytes() == key;
    std::fs::write(&file, &whole).unwrap();
    let same = renewal::take_renewed(&n.task_ctx);
    renew(&ca, &own, &node, now + 365 * DAY);
    renewal::round(&n.task_ctx);
    let taken = tls.node_record();
    let shown = NodeRecord::parse(&taken).map(|r| r.cert.to_vec()).ok() == Some(tls.node_cert_der());
    let path = revocation::cert_record_key(&node, &key);
    let arrived = within(10, || b.kv().get(&path).as_deref() == Some(&taken[..])).await;
    let again = renewal::take_renewed(&n.task_ctx);
    // One that ends sooner, for the same key.
    renew(&ca, &own, &node, now + 30 * DAY);
    let sooner = renewal::take_renewed(&n.task_ctx);
    let kept = tls.node_record() == taken;
    step(2 * HOUR as i64);
    let after = trusts(&b, &n);
    let write = n.kv().set("renewed/write".to_string(), b"v".to_vec());
    let _ = write;
    // While both clocks say so: set back, they would refuse what was stamped two hours ahead.
    let wrote = within(10, || b.kv().get("renewed/write").is_some()).await;
    step(0);
    let now_held = sessions();
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(known && both, "setup: {known} {both}");
    assert!(cut.is_err() && alone.is_err() && foreign.as_ref().is_err_and(|e| e.to_string().contains("restart the node")), "{cut:?} {alone:?} {foreign:?}");
    assert!(unchanged, "CHANGED by a file it refused");
    assert_eq!(same.unwrap(), None);
    assert!(taken != was && shown, "NOT TAKEN: the renewed certificate");
    assert_eq!(tls.verifying_key_bytes(), key);
    assert!(arrived && after, "published {arrived}, trusted past the old end {after}");
    assert!(wrote && now_held == before, "and its sessions go on: {wrote} {before:?} {now_held:?}");
    assert_eq!(again.unwrap(), None, "taken once");
    assert!(sooner.unwrap().is_none() && kept, "TAKEN: one that ends sooner");
}

/// **A node that signs for itself keeps its certificate over restarts**, and makes the next one when 60 days are left: at a start
/// and while it runs, for the same key, with the same first issue. After a new key it does not go back to the old file.
///
/// Seen failing first: every start made another.
#[tokio::test]
async fn a_node_that_signs_for_itself_keeps_its_certificate_until_it_nears_its_end() {
    let dir = fresh("own");
    let cfg = config(alloc_port(), beside(&dir), vec![], None);
    let now = wall_now_ms();
    let record = |n: &GossipAgent| n.task_ctx.tls.get().unwrap().node_record();
    let first = |r: &[u8]| NodeRecord::parse(r).unwrap().first_issued_ms;
    let ends = |r: &[u8]| tls::record_ends_ms(r).unwrap() / 1_000;
    let start = async |ends: u64| {
        let n = GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg.clone());
        // What a start does with the files, first with an end of the test's choosing.
        tls::with_not_after_for_test(ends, || tls::load_or_generate(cfg.tls.as_ref().unwrap(), n.node_id(), Default::default(), Default::default())).unwrap();
        n.start().await.unwrap();
        n
    };
    let n = start(now + 100 * DAY).await;
    let made = record(&n);
    n.shutdown().await;
    let n = start(now + 200 * DAY).await;
    let kept = record(&n);
    renewal::round(&n.task_ctx);
    let still = record(&n);
    // Fifty days are left while it runs.
    step(50 * DAY as i64);
    tls::with_not_after_for_test(now + 300 * DAY, || renewal::round(&n.task_ctx));
    let live = record(&n);
    n.shutdown().await;
    let n = start(now + 400 * DAY).await;
    let after = record(&n);
    n.shutdown().await;
    // The list of the CA is lost: the certificate still says when its key was first certified.
    std::fs::remove_file(dir.join("issued.jsonl")).unwrap();
    let n = start(now + 400 * DAY).await;
    let unlisted = record(&n);
    let key = n.rotate_identity(std::time::Duration::from_millis(10)).await.unwrap();
    let rotated = record(&n);
    n.shutdown().await;
    let n = start(now + 500 * DAY).await;
    let last = record(&n);
    n.shutdown().await;
    step(0);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((ends(&made), &kept, &still), ((now + 100 * DAY) / 1_000, &made, &made), "MADE AGAIN: with 100 days to go");
    assert_eq!((ends(&live), first(&live)), ((now + 300 * DAY) / 1_000, first(&made)), "NOT RENEWED: with 50 days to go");
    assert_eq!(unlisted, live, "DATED ANEW: once the list was lost");
    assert_eq!(after, live, "and the start after it finds the renewed one");
    assert!(NodeRecord::parse(&rotated).unwrap().identity.key == key && last == rotated, "the new key's, kept as well");
}

/// **At a peer the certificate that ends last stands**, whichever arrives last: an old copy written back over the renewed one takes
/// nothing away, before the old end or after it. A certificate that would raise the key's rank does not take the place of one that
/// does not.
#[tokio::test]
async fn an_old_certificate_put_back_changes_nothing() {
    let dir = fresh("back");
    let (_, b) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let node: NodeId = "127.0.0.1:9100".parse().unwrap();
    let now = wall_now_ms();
    let pair = crate::test_util::secret_pair(&ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
    let key: [u8; 32] = pair.public().as_bytes()[..32].try_into().unwrap();
    let made = |first: u64, floor: u64, ends: u64| tls::with_not_after_for_test(ends, || tls::issue_node_cert_for_key(&dir, &node, pair.public(), Some(first), floor)).unwrap();
    let first = now - DAY;
    let (old, new, raised) = (made(first, now - HOUR, now + HOUR), made(first, now - HOUR, now + 90 * DAY), made(now, now - HOUR, now + 300 * DAY));
    let path = revocation::cert_record_key(&node, &key);
    let mut seen = Vec::new();
    for r in [&old, &new, &old, &raised, &old] {
        let _ = mycelium_core::ops::kv_set(&b.task_ctx, path.clone().into(), r.clone().into());
        revocation::refresh_through_for_test(&b.task_ctx);
        seen.push(b.task_ctx.trusted_keys(&node).contains(&key));
    }
    let kept: Vec<_> = b.task_ctx.identity_ledger.kept_certs().into_iter().filter(|(n, _)| *n == node).map(|(_, d)| d).collect();
    step(2 * HOUR as i64);
    revocation::refresh_through_for_test(&b.task_ctx);
    let after = b.task_ctx.trusted_keys(&node).contains(&key);
    step(0);
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(seen, [true; 5], "setup");
    assert_eq!(kept, [tls::sha256(&new)], "the renewed one, and neither the old one nor the one that raises the rank");
    assert!(after, "LOST: with the old certificate, which was put back over the renewed one");
}

/// A service's renewed certificate, published at the gateway as the first was, keeps its key current past the old one's end.
#[tokio::test]
async fn a_renewed_client_certificate_keeps_its_key_current() {
    use client_cert::ClientKeyStanding::{Current, Unknown};
    let dir = fresh("client");
    let (_, a) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let now = wall_now_ms();
    let (file, _) = tls::with_not_after_for_test(now + HOUR, || crate::issue_client_cert(&dir, "fleet", "svc", &dir.join("out"))).unwrap();
    let old = std::fs::read_to_string(file).unwrap();
    let new = tls::with_not_after_for_test(now + 90 * DAY, || tls::renew_certificate(&dir, &old, &|_, _| None)).unwrap();
    let der = |pem: &str| node_record::from_pem(pem).unwrap();
    let key = crate::client_identity(&der(&old)).unwrap().key;
    client_cert::publish(&a.task_ctx, &der(&old)).unwrap();
    let mut standing = Vec::new();
    for publish in [false, true] {
        if publish {
            client_cert::publish(&a.task_ctx, &der(&new.pem)).unwrap();
        }
        step(2 * HOUR as i64);
        standing.push(client_cert::client_key_standing(&a.task_ctx, "token:fleet/svc", &key));
        step(0);
    }
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(standing, [Unknown, Current], "after the old one's end, without the renewed one and with it");
}

/// **A node says that its certificate is about to end**, from 60 days before: on `/health` and `/stats`, and `doctor` before a start.
#[cfg(feature = "gateway")]
#[tokio::test]
async fn an_end_that_nears_is_said_before_it_comes() {
    let dir = fresh("said");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    crate::mint_ca(&ca).unwrap();
    let (port, http) = (alloc_port(), alloc_port());
    let now = wall_now_ms();
    let mut cfg = config(port, issued(&ca, &own, &NodeId::new("127.0.0.1", port).unwrap(), now + 61 * DAY + HOUR), vec![], None);
    cfg.http_port = Some(http);
    let (_, n) = started(cfg).await;
    let toml = dir.join("node.toml");
    std::fs::write(&toml, format!(
        "bind_port = {port}\n[tls]\nauto_cert_dir = \"{0}\"\ncert_pem = \"{0}/node.cert.pem\"\nkey_pem = \"{0}/node.key.pem\"\n", own.display()
    )).unwrap();
    let get = async |path: &str| reqwest::get(format!("http://127.0.0.1:{http}{path}")).await.unwrap().json::<serde_json::Value>().await.unwrap();
    let mut said = Vec::new();
    for days in [0, 2, 62] {
        let report = {
            step((days * DAY) as i64);
            let d = crate::doctor::run(Some(&toml));
            (d.certificate.as_ref().map(|c| (c.state, c.days_left)), d.render().contains("certificate: "))
        };
        renewal::round(&n.task_ctx);
        let (health, stats) = (get("/health").await, get("/stats").await);
        assert_eq!(health["status"], "ok");
        assert_eq!(stats["identity_cert_days_left"], health["certificate"]["days_left"]);
        said.push((health["certificate"]["state"].as_str().unwrap().to_string(), health["certificate"]["days_left"].as_i64().unwrap(), report));
    }
    step(0);
    n.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let want = [("ok", 61, false), ("ending", 59, true), ("ended", -1, true)];
    assert_eq!(said, want.map(|(state, days, line)| (state.to_string(), days, (Some((state, days)), line))));
}

/// **The end is said when it comes, and once a day after**: near it, at once when it has passed though the last warning was an hour
/// ago, and again where the last one lies ahead of the clock, which was set back. As an error from 14 days before. Each names the file and
/// the command.
///
/// Seen failing first: the two warnings shared one day, so the second could come a day late, and none came after a clock set back.
#[tokio::test]
async fn an_end_is_warned_of_when_it_comes_and_then_daily() {
    let dir = fresh("warned");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    crate::mint_ca(&ca).unwrap();
    let port = alloc_port();
    let cfg = config(port, issued(&ca, &own, &NodeId::new("127.0.0.1", port).unwrap(), wall_now_ms() + 100 * DAY), vec![], None);
    let (_, n) = started(cfg).await;
    let log = crate::test_util::Warnings::capture();
    let mut said = Vec::new();
    for (days, hours) in [(1, 0), (50, 0), (50, 23), (51, 1), (85, 23), (86, 1), (86, 5), (99, 23), (100, 1), (100, 5), (101, 2), (150, 0), (120, 0), (120, 1)] {
        step((days * DAY + hours * HOUR) as i64);
        log.take();
        renewal::round(&n.task_ctx);
        let lines: Vec<String> = log.take().into_iter().filter(|l| l.contains("certificate ends") || l.contains("CERTIFICATE END")).collect();
        assert!(lines.iter().all(|l| l.contains("node.cert.pem") && l.contains("`mycelium tls renew --ca-dir")), "{lines:?}");
        said.push(((days, hours), lines.iter().map(|l| (l.starts_with("ERROR"), l.contains("ENDED"))).collect::<Vec<_>>()));
    }
    step(0);
    n.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let (near, soon, ended, nothing) = (vec![(false, false)], vec![(true, false)], vec![(true, true)], vec![]);
    assert_eq!(said, [
        ((1, 0), nothing.clone()), ((50, 0), near.clone()), ((50, 23), nothing.clone()), ((51, 1), near.clone()), ((85, 23), near),
        ((86, 1), soon.clone()), ((86, 5), nothing.clone()), ((99, 23), soon),
        ((100, 1), ended.clone()), ((100, 5), nothing.clone()), ((101, 2), ended.clone()), ((150, 0), ended.clone()), ((120, 0), ended), ((120, 1), nothing),
    ]);
}

/// **A node does not start under a certificate that has ended, and starts once the file is renewed**: the refusal names the end and gives the
/// command, before a port is bound or a store opened, and the same agent starts when the operator has put the renewed file in place.
///
/// Seen failing first: it started, and one line in the log said that nobody believed it.
#[tokio::test]
async fn a_start_under_an_ended_certificate_is_refused_until_it_is_renewed() {
    let dir = fresh("late-start");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    crate::mint_ca(&ca).unwrap();
    let port = alloc_port();
    let node = NodeId::new("127.0.0.1", port).unwrap();
    let now = wall_now_ms();
    let data = dir.join("data");
    let a = GossipAgent::new(node.clone(), config(port, issued(&ca, &own, &node, now + HOUR), vec![], Some(data.clone())));
    step(2 * HOUR as i64);
    let refused = a.start().await.map_err(|e| e.to_string());
    let opened = data.exists();
    renew(&ca, &own, &node, now + 365 * DAY);
    let started = a.start().await;
    step(0);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let why = refused.expect_err("STARTED under a certificate that has ended");
    assert!(why.contains(" ended ") && why.contains("mycelium tls renew"), "{why}");
    assert!(!opened, "refused before the store is opened");
    started.expect("with the renewed file");
}

/// **What a node publishes does not end before what it presents.** A node that signs for itself lost its files, so the CA certified its key
/// as if for the first time; the store still has the certificate from before, which ranks higher and ends sooner. The node publishes
/// that one while it is good, and its own when the other nears its end. So its peers go on trusting it.
///
/// Seen failing first: the old one stayed published, and when it ended the peer trusted the node for nothing, while the node said
/// that all was well.
#[tokio::test]
async fn a_certificate_about_to_end_gives_way_to_the_one_in_use() {
    let dir = fresh("published");
    let (ib, b) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let (id, n) = started(config(alloc_port(), beside(&dir), vec![ib], None)).await;
    let known = within(20, || trusts(&b, &n)).await;
    let tls = Arc::clone(n.task_ctx.tls.get().unwrap());
    let presented = tls.node_record();
    let r = NodeRecord::parse(&presented).unwrap();
    let before = tls::with_not_after_for_test(wall_now_ms() + 61 * DAY, || tls::issue_node_cert_for_key(&dir, &id, &r.pair().unwrap(), Some(r.first_issued_ms - DAY), 0)).unwrap();
    let path = revocation::cert_record_key(&id, &tls.verifying_key_bytes());
    let _ = n.kv().set(path.clone(), before.clone());
    revocation::publish_own_certificate(&n.task_ctx, &tls);
    let ranks = within(10, || b.kv().get(&path).as_deref() == Some(&before[..])).await;
    renewal::round(&n.task_ctx);
    let still = n.kv().get(&path).as_deref() == Some(&before[..]);
    step(2 * DAY as i64);
    renewal::round(&n.task_ctx);
    let given_way = within(10, || b.kv().get(&path).as_deref() == Some(&presented[..])).await;
    step(62 * DAY as i64);
    let trusted = trusts(&b, &n);
    step(0);
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(known && ranks && still, "setup: {known} {ranks} {still}");
    assert!(given_way, "KEPT: the published certificate, 59 days before its end");
    assert!(trusted, "LOST: the peer trusts the node for nothing, which has a good certificate");
}

/// **A node started after the old end connects to the renewed one**, and to one that was not renewed it does not. On real time: the
/// dates of a handshake's certificate are read by the system clock.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_the_old_end_a_new_connection_needs_the_renewed_certificate() {
    let dir = fresh("connect");
    let ca = dir.join("ca");
    crate::mint_ca(&ca).unwrap();
    let ends = wall_now_ms() + 3_000;
    let mut nodes = Vec::new();
    for renewed in [true, false] {
        let own = dir.join(format!("n-{renewed}"));
        let port = alloc_port();
        let node = NodeId::new("127.0.0.1", port).unwrap();
        let (id, n) = started(config(port, issued(&ca, &own, &node, ends), vec![], None)).await;
        if renewed {
            renew(&ca, &own, &node, ends + 365 * DAY);
            renewal::take_renewed(&n.task_ctx).unwrap().expect("taken");
        }
        nodes.push((id, n));
    }
    // A certificate's times are whole seconds.
    while wall_now_ms() < ends + 1_000 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let (_, late) = started(config(alloc_port(), beside(&ca), nodes.iter().map(|(id, _)| id.clone()).collect(), None)).await;
    let reached = within(20, || late.trusted_identity_keys(&nodes[0].0).contains(&nodes[0].1.identity_public_key().unwrap())).await;
    let _ = nodes[0].1.kv().set("late/renewed".to_string(), b"v".to_vec());
    let _ = nodes[1].1.kv().set("late/ended".to_string(), b"v".to_vec());
    let wrote = within(20, || late.kv().get("late/renewed").is_some()).await;
    let named = late.task_ctx.key_standing.handshakes_refused_at(mycelium_core::bounds::HandshakeRefusal::Ended);
    let ended = late.kv().get("late/ended").is_some() || late.trusted_identity_keys(&nodes[1].0).contains(&nodes[1].1.identity_public_key().unwrap());
    late.shutdown().await;
    for (_, n) in nodes {
        n.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(reached && wrote, "REFUSED: the renewed node: {reached} {wrote}");
    assert!(!ended, "plant: a node whose certificate ended was believed");
    assert!(named > 0, "UNNAMED: the refusal says nothing of an end");
}

/// **What a member signed while its certificate was good goes on counting when the certificate has ended**, up to that end: a knowledge
/// record of a member that left and never renewed, and one under a key the member replaced since. At the reader that saw it, and at one that
/// started after the end and has the certificates from the store. A record dated later does not count, and nothing the key signs now does.
///
/// Seen failing first: the record of the member that left read `UnknownMember` once its certificate had ended.
/// And the removed member's read `Current` at the later reader, which had its key from the certificate alone.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_members_records_outlive_its_certificate() {
    use crate::knowledge::issuer::{verify_issuer, Authenticity, TrustedExternalIssuers, UnverifiableReason};
    use crate::knowledge::{IssuerId, KnowledgeRecord, RecordKind};
    let dir = fresh("outlive");
    let ca = dir.join("ca");
    let (ib, b) = started(config(alloc_port(), beside(&ca), vec![], None)).await;
    let (pl, pr) = (alloc_port(), alloc_port());
    let (left, replaced) = (NodeId::new("127.0.0.1", pl).unwrap(), NodeId::new("127.0.0.1", pr).unwrap());
    let now = wall_now_ms();
    let record = |node: &NodeId, at_ms: u64| {
        KnowledgeRecord::new(IssuerId::for_node(node), RecordKind::Observation, at_ms, "release/a", b"ok".to_vec(), vec![]).unwrap()
    };
    let signed = |a: &GossipAgent, node: &NodeId| {
        [now, now + 30 * 60_000, now + 90 * 60_000].map(|at| { let r = record(node, at); let s = a.sign_knowledge_record(&r).unwrap(); (r, s) })
    };
    let (_, l) = started(config(pl, issued(&ca, &dir.join("l"), &left, now + HOUR), vec![ib.clone()], None)).await;
    let of_left = signed(&l, &left);
    let data = Some(dir.join("data"));
    let (_, r) = started(config(pr, issued(&ca, &dir.join("r"), &replaced, now + HOUR), vec![ib.clone()], data.clone())).await;
    let of_replaced = signed(&r, &replaced);
    let replaced_key = r.identity_public_key().unwrap();
    let seen = within(20, || trusts(&b, &l) && trusts(&b, &r)).await;
    l.shutdown().await;
    r.shutdown().await;
    drop(r);
    // Another key for the one, which retires the first at its start.
    std::fs::remove_dir_all(dir.join("r")).unwrap();
    let (_, r) = started(config(pr, issued(&ca, &dir.join("r"), &replaced, now + 365 * DAY), vec![ib.clone()], data)).await;
    let retired = within(20, || trusts(&b, &r)).await;
    let read = |at: &GossipAgent| {
        revocation::refresh_through_for_test(&at.task_ctx);
        let keys = at.knowledge_member_keys();
        let of = |(r, s): &(KnowledgeRecord, mycelium_core::sig::Signature)| verify_issuer(r, s, at.fleet_id(), &keys, &TrustedExternalIssuers::new());
        [&of_left, &of_replaced].map(|three| [of(&three[0]), of(&three[1]), of(&three[2])])
    };
    let before = read(&b);
    step(2 * HOUR as i64);
    let after = read(&b);
    let live = b.task_ctx.trusted_keys(&left);
    // A reader to come learns of the members' keys by their certificates alone: any member can take the bare identity records away.
    for (node, kind) in [&left, &replaced].into_iter().flat_map(|n| ["identity", "identity-signed", "identity-proof"].map(|k| (n, k))) {
        let _ = b.kv().delete(format!("sys/{kind}/{node}"));
    }
    let mut cfg = config(alloc_port(), beside(&ca), vec![ib], None);
    cfg.membership_authorities = vec![crate::test_util::authority_line(51)];
    let (_, late) = started(cfg).await;
    let synced = within(20, || [&left, &replaced].iter().all(|n| !revocation::certificates_of(&late.task_ctx, n).is_empty())).await;
    let at_late = read(&late);
    // The one member is removed since, by a record that names no key, and the other calls its first key stolen: both after the end. This reader never
    // trusted either key, so the removal finds none of the member's to take with it.
    late.carry_standing_record(&crate::test_util::removal_by(51, late.fleet_id().unwrap(), &left, vec![]).to_text()).unwrap();
    r.revoke_identity_key(replaced_key, now).unwrap();
    let revoked = |got: &[[Authenticity; 3]; 2]| got.iter().flatten().all(|a| matches!(a, Authenticity::Revoked { .. }));
    let taken_back = within(20, || revoked(&read(&late))).await;
    let then = read(&late);
    step(0);
    for a in [&late, &r, &b] {
        a.shutdown().await;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(seen && retired && synced, "setup: {seen} {retired} {synced}");
    assert!(before.iter().all(|two| matches!(two[0], Authenticity::Current { .. })), "setup: {before:?}");
    for (who, got) in [("the reader that saw it", after), ("one that came after the end", at_late)] {
        let ended = |a: &Authenticity| matches!(a, Authenticity::Unverifiable(UnverifiableReason::AfterKeyEnded { .. }));
        let counts = |a: &Authenticity| matches!(a, Authenticity::Current { .. });
        // Dated now, before the certificate ended, and after it. The second lies after the one key was replaced.
        let [left, replaced] = &got;
        assert!(counts(&left[0]) && counts(&left[1]) && ended(&left[2]), "{who}, a member that left: {left:?}");
        assert!(counts(&replaced[0]) && ended(&replaced[1]) && ended(&replaced[2]), "{who}, a member that replaced its key: {replaced:?}");
    }
    assert!(live.is_empty(), "an ended key signs nothing live");
    assert!(taken_back, "a removed member's key and a stolen one count for nothing, ended or not: {then:?}");
}

/// **A clock that ran ahead while a node signed for itself costs it one restart**: the certificate made then is dated ahead, and no peer believes it
/// before that date. Once the clock is right, the next round makes another. What the node writes is stamped ahead until its restart, so that one reaches its peers only
/// then; meanwhile they trust the node by the record they have.
///
/// Seen failing first: the node kept the one dated ahead, since it ends later, and its peers trusted it for nothing.
#[tokio::test]
async fn a_running_node_gives_up_a_certificate_dated_ahead() {
    let dir = fresh("ahead");
    let (ib, b) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let cfg = config(alloc_port(), beside(&dir), vec![ib], None);
    let (_, n) = started(cfg.clone()).await;
    let issued = || NodeRecord::parse(&n.task_ctx.tls.get().unwrap().node_record()).unwrap().identity.issued_ms.unwrap();
    let first = within(20, || trusts(&b, &n)).await;
    step(320 * DAY as i64);
    renewal::round(&n.task_ctx);
    step(0);
    let ahead = issued();
    renewal::round(&n.task_ctx);
    let (right, now) = (issued(), wall_now_ms());
    let trusted = trusts(&b, &n);
    n.shutdown().await;
    let (_, n) = started(cfg).await;
    let path = revocation::cert_record_key(&n.node_id, &n.identity_public_key().unwrap());
    let presented = || n.task_ctx.tls.get().unwrap().node_record();
    let published = within(20, || b.kv().get(&path).as_deref() == Some(&presented()[..]) && trusts(&b, &n)).await;
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(first && ahead > now + 300 * DAY, "setup: {first} {ahead}");
    assert!(right <= now, "KEPT: the certificate dated ahead");
    assert!(published && trusted, "{published} {trusted}");
}

/// **A node says that its fleet's CA ends, once a day from a year before**, and afterwards that it has.
#[tokio::test]
async fn the_cas_end_is_said_from_a_year_before() {
    let dir = fresh("ca-end");
    let (_, n) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let ends = tls::cert_not_after_ms(&n.task_ctx.tls.get().unwrap().roots_der()[0]).unwrap() - wall_now_ms();
    let log = crate::test_util::Warnings::capture();
    let mut said = Vec::new();
    for at in [0, ends - 366 * DAY, ends - 364 * DAY, ends - 364 * DAY + HOUR, ends - 363 * DAY, ends - HOUR, ends + HOUR, ends + 2 * DAY] {
        step(at as i64);
        log.take();
        renewal::round(&n.task_ctx);
        said.push(log.take().iter().filter(|l| l.contains("Plan the next CA")).map(|l| l.contains("CA ended")).collect::<Vec<_>>());
    }
    step(0);
    n.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(said, [vec![], vec![], vec![false], vec![], vec![false], vec![false], vec![], vec![true]]);
}

/// **A node that renews its own certificate says nothing of its end, unless it cannot renew**: here the CA's key has gone from beside it. Then it says
/// why, each day, and that stops once the key is back and the certificate is made.
#[tokio::test]
async fn a_node_that_cannot_renew_itself_says_why() {
    let dir = fresh("cannot");
    let (_, n) = started(config(alloc_port(), beside(&dir), vec![], None)).await;
    let log = crate::test_util::Warnings::capture();
    let (key, away) = (dir.join("ca-key.pem"), dir.join("away.pem"));
    std::fs::rename(&key, &away).unwrap();
    let mut said = Vec::new();
    for (days, back) in [(300, false), (310, false), (311, false), (355, false), (356, true)] {
        if back { std::fs::rename(&away, &key).unwrap(); }
        step((days * DAY) as i64 + HOUR as i64);
        log.take();
        renewal::round(&n.task_ctx);
        said.push(log.take().into_iter().filter(|l| l.contains("certificate ends") || l.contains("CERTIFICATE END")).collect::<Vec<_>>());
    }
    let ends = tls::record_ends_ms(&n.task_ctx.tls.get().unwrap().node_record()).unwrap();
    let now = wall_now_ms();
    step(0);
    n.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(said.iter().map(|l| l.iter().map(|l| l.starts_with("ERROR")).collect::<Vec<_>>()).collect::<Vec<_>>(), [vec![], vec![false], vec![false], vec![true], vec![]], "{said:?}");
    assert!(said[1][0].contains("could not") && said[1][0].contains("ca-key.pem") && !said[1][0].contains("tls renew"), "{}", said[1][0]);
    assert!(ends > now + 364 * DAY, "renewed once the key is back");
}

/// **A clock a year ahead for a while changes nothing at a node whose certificate was issued elsewhere.** It says that the certificate has ended, and
/// keeps it. Once the clock is right the peer trusts it as before, and its writes arrive: there was nothing to renew.
#[tokio::test]
async fn an_issued_certificate_outlasts_a_clock_that_was_ahead() {
    let dir = fresh("jump");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    let (ib, b) = started(config(alloc_port(), beside(&ca), vec![], None)).await;
    let port = alloc_port();
    let node = NodeId::new("127.0.0.1", port).unwrap();
    let cfg = config(port, issued(&ca, &own, &node, wall_now_ms() + 365 * DAY), vec![ib], None);
    let (_, n) = started(cfg).await;
    let before = within(20, || trusts(&b, &n)).await;
    let (path, record) = (revocation::cert_record_key(&node, &n.identity_public_key().unwrap()), n.task_ctx.tls.get().unwrap().node_record());
    let file = std::fs::read(own.join("node.cert.pem")).unwrap();
    let log = crate::test_util::Warnings::capture();
    step(366 * DAY as i64);
    renewal::round(&n.task_ctx);
    let said = log.take();
    let ahead = trusts(&b, &n);
    step(0);
    renewal::round(&n.task_ctx);
    let after = log.take();
    let trusted = within(20, || trusts(&b, &n)).await;
    let _ = n.kv().set("jump/after".to_string(), b"v".to_vec());
    let wrote = within(20, || b.kv().get("jump/after").is_some()).await;
    let kept = n.task_ctx.tls.get().unwrap().node_record() == record && std::fs::read(own.join("node.cert.pem")).unwrap() == file;
    let published = b.kv().get(&path).as_deref() == Some(&record[..]);
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(before && !ahead, "setup: {before} {ahead}");
    assert_eq!(said.iter().filter(|l| l.contains("THIS NODE'S CERTIFICATE ENDED") && l.contains("node.cert.pem")).count(), 1, "{said:?}");
    assert!(!after.iter().any(|l| l.contains("CERTIFICATE END")), "{after:?}");
    assert!(kept && published, "CHANGED: {kept} {published}");
    assert!(trusted && wrote, "LOST after the clock came back: {trusted} {wrote}");
}

/// **After its clock ran a year ahead a node keeps stamping ahead, and no peer takes what it writes; a restart ends that, with `[persistence]` too.** Its later
/// writes win then, over those from that time as well, and its capability is found. What `cert-rotation.md` tells an operator.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_ends_what_a_clock_that_ran_ahead_did_to_a_node() {
    let dir = fresh("stamps");
    let (ca, own) = (dir.join("ca"), dir.join("n"));
    let (peer_port, port) = (alloc_port(), alloc_port());
    let (peer, first) = started(config(peer_port, beside(&ca), vec![], None)).await;
    first.shutdown().await;
    let node = NodeId::new("127.0.0.1", port).unwrap();
    let cfg = config(port, issued(&ca, &own, &node, wall_now_ms() + 365 * DAY), vec![peer], Some(dir.join("data")));
    let days_ahead = |a: &GossipAgent| (crate::hlc::physical_ms(a.task_ctx.hlc.tick()).saturating_sub(wall_now_ms())) / DAY;
    let at = |a: &GossipAgent, k: &str| a.kv().get(k).map(|v| String::from_utf8_lossy(&v).into_owned());
    let set = |a: &GossipAgent, k: &str, v: &str| { let _ = a.kv().set(k.to_string(), v.as_bytes().to_vec()); };
    let offer = |a: &GossipAgent| a.capabilities().advertise_capability(crate::Capability::new("p", "tool"), std::time::Duration::from_secs(1));
    let found = |a: &GossipAgent| a.capabilities().resolve(&crate::CapFilter::new("p", "tool")).len();

    let (_, n) = started(cfg.clone()).await;
    let _offered = offer(&n);
    let before = within(20, || found(&n) == 1).await;
    step(366 * DAY as i64);
    set(&n, "k/then", "ahead");
    let cap = n.task_ctx.kv_state.store.pin().keys().find(|k| k.starts_with("cap/") && k.ends_with("/p/tool")).cloned().unwrap();
    let year = wall_now_ms() - DAY;
    let refreshed = within(20, || n.task_ctx.kv_state.store.pin().get(&cap).is_some_and(|e| crate::hlc::physical_ms(e.timestamp) > year)).await;
    step(0);
    // The peer's clock was never wrong: it starts now.
    let (_, b) = started(config(peer_port, beside(&ca), vec![], None)).await;
    let refused = within(60, || b.task_ctx.transport_bounds.kv_stamps_refused() > 0).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await; // and so is what comes after the first
    let reached = at(&b, "k/then").is_some() || b.kv().get(&cap).is_some();
    let running = days_ahead(&n);
    n.shutdown().await;

    let (_, n) = started(cfg).await;
    let restarted = days_ahead(&n);
    let _offered = offer(&n);
    set(&n, "k/then", "later");
    set(&n, "k/new", "1");
    let arrived = within(30, || at(&b, "k/new").is_some()).await;
    set(&b, "k/new", "2");
    let peers_write_wins = within(20, || at(&n, "k/new").as_deref() == Some("2")).await;
    let found_again = within(20, || found(&n) == 1 && found(&b) == 1).await;
    let then = [at(&n, "k/then"), at(&b, "k/then")];
    n.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(before && refreshed && refused && arrived, "setup: {before} {refreshed} {refused} {arrived}");
    assert!(!reached, "the peer took what is stamped a year ahead");
    assert!(running >= 364, "the running node stamps {running} days ahead");
    assert_eq!((restarted, peers_write_wins), (0, true), "a restart ends it");
    assert_eq!(then, [Some("later".to_string()), Some("later".to_string())], "what it writes now wins");
    assert!(found_again, "and its capability is found");
}
