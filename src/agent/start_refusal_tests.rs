//! #1069: a `start()` refused after its binds leaves the agent as it was before the call — `Idle`, its boundary
//! unmarked, no WAL writer and no journal holding its file's lock, no loop spawned — so a retry in the same process
//! behaves like a first start. One test per refusal class between the binds and the accept loops: replay, the
//! grant journals, the startup snapshot, the TLS identity's journals, the CA commitment's pin, the bulk trust.
//!
//! Each asserts the same four things after the refusal: the state is `Idle` and the boundary unmarked; no task was
//! left in the agent's task set (so no identity watcher or maintenance task runs twice after a retry); the
//! persistence directory's `wal.bin` and every journal the start opened can be owned again; and, once the cause is
//! removed, the same agent starts — with a live WAL, and with exactly the tasks a fresh agent of the same
//! configuration has. (The gateway's `PreparedGateway::ready` refusal is not reachable by configuration: a gateway
//! that reuses the node identity without `[tls]` is refused at the bind, and with `[tls]` the identity is loaded
//! before `ready` runs.)

use super::{AgentState, GossipAgent};
use crate::config::{GossipConfig, PersistenceConfig, SyncMode};
use crate::node_id::NodeId;
use crate::test_util::alloc_port;
use mycelium_core::persistence::OwnershipLock;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-start-refusal-{tag}-{}-{}", std::process::id(), alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn persistence(base: &Path) -> PersistenceConfig {
    let mut persistence = PersistenceConfig::new(base.to_path_buf());
    persistence.sync_mode = SyncMode::Flush;
    persistence.snapshot_wal_threshold = 1_000;
    persistence.snapshot_interval_secs = 3_600;
    persistence
}

fn config(port: u16, persist: Option<&Path>) -> GossipConfig {
    let mut cfg = GossipConfig::auto();
    cfg.bind_port = port;
    cfg.http_port = None;
    cfg.persistence = persist.map(persistence);
    cfg
}

#[cfg(feature = "tls")]
fn with_tls(mut cfg: GossipConfig, dir: &Path) -> GossipConfig {
    cfg.tls = Some({
        let mut tls = crate::config::TlsConfig::default();
        tls.auto_cert_dir = dir.join("certs");
        tls
    });
    cfg
}

/// The node's `kv/` directory under `base`.
fn kv_dir(base: &Path, id: &NodeId) -> PathBuf {
    base.join(id.to_string()).join("kv")
}

fn tasks(a: &GossipAgent) -> usize {
    a.task_handles_lock().len()
}

/// Whether this process can own `file` now — taken and released at once.
fn ownable(file: &Path) -> bool {
    OwnershipLock::acquire(file).is_ok()
}

/// What a refused start must leave: `Idle`, unmarked, and no task added to the set `before` counted.
fn assert_as_before(a: &GossipAgent, before: usize, what: &str) {
    assert_eq!(a.state.load(Ordering::Acquire), AgentState::Idle as u8, "{what}: a refused start leaves the agent Idle");
    assert!(!a.task_ctx.started.load(Ordering::Acquire), "{what}: a refused start leaves the boundary unmarked");
    assert_eq!(tasks(a), before, "{what}: a refused start leaves no task of its own running");
}

/// A retried start comes up with a live WAL (not a writer the refused start left dead in the slot).
async fn assert_wal_live(a: &GossipAgent) {
    let wal = a.task_ctx.wal.get().expect("a persisting node holds its WAL");
    wal.sync().await.expect("the retried start's WAL writer is live");
    assert!(a.kv().set("after/retry", b"v".to_vec()), "the retried node takes a write");
}

/// **Replay.** An unreadable snapshot refuses the start; before #1069 the refusal returned with the state still
/// `Running`, so a retry once the file was fixed was refused as `AlreadyRunning`.
#[tokio::test]
async fn a_start_refused_at_replay_leaves_the_agent_as_it_was() {
    let base = fresh("replay");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let dir = kv_dir(&base, &id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("snapshot.bin"), crate::test_util::damaged_snapshot()).unwrap();
    let a = GossipAgent::new(id, config(port, Some(&base)));
    let before = tasks(&a);
    let e = a.start().await.expect_err("an unreadable snapshot refuses the start");
    assert!(e.to_string().contains("snapshot.bin"), "{e}");
    assert_as_before(&a, before, "replay");
    assert!(ownable(&dir.join("wal.bin")), "the persistence directory is not owned after the refusal");
    std::fs::remove_file(dir.join("snapshot.bin")).unwrap();
    a.start().await.expect("a start retried once the snapshot is gone comes up");
    assert_wal_live(&a).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **The startup snapshot**, the one refusal after the WAL writer is spawned. Before #1069 the state stayed
/// `Running`, and the writer — dropped, not stopped — released `wal.bin` only whenever its task got round to exiting.
/// The guard stops it, and only then reads `Idle`: the directory is free the moment the refusal returns.
#[cfg(unix)]
#[tokio::test]
async fn a_start_refused_at_the_startup_snapshot_stops_its_wal_writer() {
    use std::os::unix::fs::PermissionsExt as _;
    let base = fresh("snapshot");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let dir = kv_dir(&base, &id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wal.bin"), crate::test_util::torn_log()).unwrap();
    // The ownership lock file exists already, so the read-only directory stops only the snapshot.
    std::fs::write(dir.join("wal.bin.lock"), b"").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let a = GossipAgent::new(id, config(port, Some(&base)));
    let before = tasks(&a);
    let r = a.start().await;
    let free = ownable(&dir.join("wal.bin"));
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = r.expect_err("a failing startup snapshot refuses the start");
    assert!(e.to_string().contains("startup snapshot"), "{e}");
    assert_as_before(&a, before, "startup snapshot");
    assert!(free, "the refused start's WAL writer has released the persistence directory by the time start() returns");
    a.start().await.expect("a start retried once the directory is writable comes up");
    assert_wal_live(&a).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **The grant journals** (`gateway` + `tls`). The decision journal can be read and not written (what cannot be read is
/// refused in the preflight), so it cannot be opened after
/// the use journal was: before #1069 the use journal kept its file's lock and the state stayed `Running`.
#[cfg(all(unix, feature = "gateway", feature = "tls"))]
#[tokio::test]
async fn a_start_refused_at_a_grant_journal_closes_the_journals_it_opened() {
    let root = fresh("grants");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let grants = base.join(id.to_string()).join("grants");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |m: u32| std::fs::set_permissions(grants.join("decisions.journal"), std::fs::Permissions::from_mode(m)).unwrap();
    std::fs::create_dir_all(&grants).unwrap();
    std::fs::write(grants.join("decisions.journal"), b"").unwrap();
    mode(0o444);
    let a = GossipAgent::new(id.clone(), with_tls(config(port, Some(&base)), &root));
    let before = tasks(&a);
    let e = a.start().await.expect_err("a grant-decision journal that cannot be opened refuses the start");
    assert!(e.to_string().contains("grant-decision journal"), "{e}");
    assert_as_before(&a, before, "grant journals");
    assert!(ownable(&grants.join("uses.journal")), "the grant-use journal opened before the refusal is closed");
    assert!(ownable(&kv_dir(&base, &id).join("wal.bin")), "the persistence directory is not owned after the refusal");
    mode(0o644);
    a.start().await.expect("a start retried once the journal can be opened comes up");
    assert_wal_live(&a).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **The TLS identity's journals** (`tls`, with `[persistence]`). The client-certificate journal cannot be opened
/// after the revocation journal was. Before #1069 this came after the WAL writer was installed in its `OnceLock`: the
/// refused agent kept `wal.bin` and the revocation journal, stayed `Running`, and a retry — had it got past
/// `AlreadyRunning` — would have kept the dead writer in the slot.
#[cfg(feature = "tls")]
#[tokio::test]
async fn a_start_refused_at_an_identity_journal_releases_the_wal_and_the_journals() {
    let root = fresh("identity");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let identity = base.join("identity");
    std::fs::create_dir_all(identity.join("client-certs.journal")).unwrap();
    let a = GossipAgent::new(id.clone(), with_tls(config(port, Some(&base)), &root));
    let before = tasks(&a);
    let e = a.start().await.expect_err("a client-certificate journal that cannot be opened refuses the start");
    assert!(e.to_string().contains("client-certificate journal"), "{e}");
    assert_as_before(&a, before, "identity journals");
    assert!(ownable(&identity.join("revocations.journal")), "the revocation journal opened before the refusal is closed");
    assert!(ownable(&kv_dir(&base, &id).join("wal.bin")), "the persistence directory is not owned after the refusal");
    assert!(a.task_ctx.wal.get().is_none(), "a refused start installs no WAL");
    assert!(a.task_ctx.tls.get().is_none(), "a refused start installs no identity");
    std::fs::remove_dir(identity.join("client-certs.journal")).unwrap();
    a.start().await.expect("a start retried once the journal can be opened comes up");
    assert_wal_live(&a).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **The CA commitment's pin** (`tls`, no `[persistence]`): a node holding a commitment without persistence is
/// refused. Before #1069 the state stayed `Running` and the identity's sealed and certificate records were already
/// in the store; now nothing is published before the last refusal.
#[cfg(feature = "tls")]
#[tokio::test]
async fn a_start_refused_at_the_ca_commitment_leaves_the_agent_as_it_was() {
    let root = fresh("ca-commit");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let certs = root.join("certs");
    std::fs::create_dir_all(&certs).unwrap();
    let commit = certs.join(mycelium_core::tls::CA_COMMIT_FILE);
    std::fs::write(&commit, b"a commitment this node holds").unwrap();
    let a = GossipAgent::new(id.clone(), with_tls(config(port, None), &root));
    let before = tasks(&a);
    let e = a.start().await.expect_err("a CA commitment without [persistence] refuses the start");
    assert!(e.to_string().contains("CA commitment"), "{e}");
    assert_as_before(&a, before, "CA commitment");
    let sealed = format!("{}{}", crate::signal::kv_ns::IDENTITY_SIGNED, id);
    assert!(a.kv().get(&sealed).is_none(), "nothing of the identity is published before the last refusal");
    std::fs::remove_file(&commit).unwrap();
    a.start().await.expect("a start retried once the commitment is removed comes up");
    assert!(a.kv().get(&sealed).is_some(), "the retried start publishes the identity");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **The bulk trust** (`gateway` + `tls`): a `bulk_ca_pem_path` holding no certificate. Before #1069 this came after
/// the identity watcher and maintenance task were spawned and the WAL installed: the refused agent ran both tasks,
/// owned `wal.bin`, and stayed `Running`. The retried agent runs exactly the tasks a fresh agent of the same
/// configuration runs — no identity task twice.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[tokio::test]
async fn a_start_refused_at_the_bulk_trust_spawns_no_identity_task() {
    let root = fresh("bulk");
    let bulk_ca = root.join("bulk-ca.pem");
    std::fs::write(&bulk_ca, b"no certificate here").unwrap();
    let cfg_for = |port: u16, base: &Path| {
        let mut cfg = with_tls(config(port, Some(base)), &root);
        cfg.gateway_tls = Some({
            let mut g = crate::config::GatewayTlsConfig::default();
            g.bulk_ca_pem_path = Some(bulk_ca.clone());
            g
        });
        cfg
    };
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let base = root.join("persist");
    let a = GossipAgent::new(id.clone(), cfg_for(port, &base));
    let before = tasks(&a);
    let e = a.start().await.expect_err("a bulk CA file with no certificate refuses the start");
    assert!(e.to_string().contains("bulk_ca_pem_path"), "{e}");
    assert_as_before(&a, before, "bulk trust");
    assert!(ownable(&kv_dir(&base, &id).join("wal.bin")), "the persistence directory is not owned after the refusal");
    assert!(ownable(&base.join("identity").join("revocations.journal")), "the revocation journal is closed");
    // A real CA in the file, and the same agent starts.
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    std::fs::write(&bulk_ca, p.self_signed(&key).unwrap().pem()).unwrap();
    a.start().await.expect("a start retried once the bulk CA file holds a certificate comes up");
    assert_wal_live(&a).await;
    // The control: a fresh agent of the same configuration, started once.
    let port_b = alloc_port();
    let b = GossipAgent::new(NodeId::new("127.0.0.1", port_b).unwrap(), cfg_for(port_b, &root.join("persist-b")));
    b.start().await.expect("the control starts");
    assert!(a.kv().set("after/retry/2", b"v".to_vec()) && b.kv().set("after/retry/2", b"v".to_vec()));
    assert_eq!(tasks(&a), tasks(&b), "the retried agent runs the tasks a first start runs, none twice");
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **#1069's review, finding 1: a start dropped while it gives back.** The start's future is dropped while `undo`
/// awaits the WAL writer's exit — `started` already un-marked, the state still `Running` — as a caller's
/// `timeout(.., start())` or a `select!` against ctrl-c does. Before the fix `Drop` saw the guard released and returned,
/// and the agent read `Running` for good: every later start refused as `AlreadyRunning`.
#[cfg(unix)]
#[tokio::test]
async fn a_start_dropped_while_it_gives_back_still_leaves_the_agent_idle() {
    use std::os::unix::fs::PermissionsExt as _;
    let base = fresh("dropped");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let dir = kv_dir(&base, &id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wal.bin"), crate::test_util::torn_log()).unwrap();
    std::fs::write(dir.join("wal.bin.lock"), b"").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let a = GossipAgent::new(id, config(port, Some(&base)));
    let giving_back = || a.state.load(Ordering::Acquire) == AgentState::Running as u8 && !a.task_ctx.started.load(Ordering::Acquire);
    let mut caught = false;
    {
        let fut = a.start();
        tokio::pin!(fut);
        loop {
            tokio::select! { biased;
                r = &mut fut => { r.expect_err("the startup snapshot refuses"); break; }
                () = tokio::task::yield_now() => {
                    if giving_back() { caught = true; break; }
                }
            }
        }
    } // the start's future dropped here, mid-undo
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(caught, "the probe reached the give-back (started un-marked, state still Running) before start() returned");
    assert_eq!(a.state.load(Ordering::Acquire), AgentState::Idle as u8, "a start dropped mid-undo still leaves the agent Idle");
    assert!(!a.task_ctx.started.load(Ordering::Acquire));
    // The writer the dropped start spawned exits on its own now that its handle is gone; a retry may meet its lock
    // until then (stated in the rustdoc), so the retry waits for the directory to be free.
    while !ownable(&dir.join("wal.bin")) {
        tokio::task::yield_now().await;
    }
    a.start().await.expect("a start retried after a dropped one comes up");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// **#1069's review, finding 2: a refused start does not lift the grant-decision start fence.** The decision journal's
/// existence was what told a start the node remembers its earlier answers (#886 F1). A first start refused at the bulk
/// trust created it, empty; the retry — or the next process — read it as memory and skipped the fence. Nothing is
/// deleted (the identity journals are shared across node ids, and another agent may own a file): the empty file stays,
/// and the journal remembers only with an entry in it.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[tokio::test]
async fn a_retry_after_a_refused_first_start_pays_the_start_fence_though_the_empty_journal_stays() {
    let root = fresh("fence");
    let bulk_ca = root.join("bulk-ca.pem");
    std::fs::write(&bulk_ca, b"no certificate here").unwrap();
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let base = root.join("persist");
    let mut cfg = with_tls(config(port, Some(&base)), &root);
    cfg.gateway_tls = Some({
        let mut g = crate::config::GatewayTlsConfig::default();
        g.bulk_ca_pem_path = Some(bulk_ca.clone());
        g
    });
    let a = GossipAgent::new(id.clone(), cfg);
    a.start().await.expect_err("a bulk CA file with no certificate refuses the start");
    let decisions = base.join(id.to_string()).join("grants").join("decisions.journal");
    assert!(decisions.exists(), "the refused start's empty grant-decision journal stays: nothing is deleted");
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    std::fs::write(&bulk_ca, p.self_signed(&key).unwrap().pem()).unwrap();
    a.start().await.expect("the retry comes up");
    assert!(!a.task_ctx.grant_decisions_spent.remembers(), "the retry is a first start: it pays the start fence");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **#1069's review, finding 6: a start that a `shutdown()` overtakes commits nothing.** The hook stands where a
/// concurrent shutdown lands — after the prepare, before the commit — and moves the state as `shutdown()` does first.
/// Before the fix the start committed anyway: every loop spawned behind a stopped agent, the WAL installed and owned.
#[tokio::test]
async fn a_start_overtaken_by_shutdown_commits_nothing() {
    let base = fresh("overtaken");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    super::lifecycle::TEST_BEFORE_COMMIT.pin().insert(id.to_string(), std::sync::Arc::new(|a: &GossipAgent| {
        let _ = a.state.compare_exchange(AgentState::Running as u8, AgentState::Stopped as u8, Ordering::AcqRel, Ordering::Acquire);
    }));
    let a = GossipAgent::new(id.clone(), config(port, Some(&base)));
    let before = tasks(&a);
    let r = a.start().await;
    super::lifecycle::TEST_BEFORE_COMMIT.pin().remove(&id.to_string());
    assert!(matches!(r, Err(crate::error::GossipError::Shutdown)), "an overtaken start says so: {r:?}");
    assert_eq!(a.state.load(Ordering::Acquire), AgentState::Stopped as u8, "the shutdown's Stopped stands");
    assert_eq!(tasks(&a), before, "nothing is spawned behind a stopped agent");
    assert!(a.task_ctx.wal.get().is_none(), "no WAL installed");
    assert!(ownable(&kv_dir(&base, &id).join("wal.bin")), "the persistence directory is not owned");
    let _ = std::fs::remove_dir_all(&base);
}

/// **The sibling in `shutdown()`**: an anchor append still in flight when the agent shuts down holds the revocation
/// journal's handle, and with it the file's lock. Before the fix `shutdown()` returned with it held, and a new agent
/// over the same directory in this process was refused the journal. The append is held by the ledger's test hook and
/// released only once the journal is closed — so on the unfixed code `shutdown()` returns first, deterministically.
#[cfg(feature = "tls")]
#[tokio::test]
async fn shutdown_waits_for_an_in_flight_journal_append_to_release_the_journal() {
    let root = fresh("shutdown-append");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let a = std::sync::Arc::new(GossipAgent::new(id, with_tls(config(port, Some(&base)), &root)));
    a.task_ctx.identity_ledger.hook_appends_for_test(Some(0), None);
    a.start().await.unwrap();
    assert!(a.task_ctx.identity_ledger.appends_started_for_test() > 0, "start journals this node's own anchor");
    let releaser = {
        let a = std::sync::Arc::clone(&a);
        tokio::spawn(async move {
            while a.task_ctx.identity_ledger.journal_open_for_test() {
                tokio::task::yield_now().await;
            }
            a.task_ctx.identity_ledger.release_held_for_test();
        })
    };
    a.shutdown().await;
    let free = ownable(&base.join("identity").join("revocations.journal"));
    releaser.abort();
    a.task_ctx.identity_ledger.release_held_for_test();
    assert!(free, "the revocation journal is free when shutdown() returns");
    let _ = std::fs::remove_dir_all(&root);
}

/// **A directory that is somebody else's is refused before it is touched**: `<base_path>/<node>/` holding files and nothing of a node's, as a
/// wrong `base_path` would name it. Its files and it keep their modes, and nothing is made in it. A new volume, which has a `lost+found`,
/// and a node's own directory with an operator's file beside what the node wrote, are the node's. Seen failing first: the start locked
/// the application's files.
#[cfg(unix)]
#[tokio::test]
async fn a_start_on_somebody_elses_directory_is_refused_and_leaves_it_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("own-dir-{}", alloc_port()));
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    for (there, ours) in [(&["photos/a", "index"][..], false), (&["lost+found/x", ".snapshot/y"][..], true), (&["notes", "grants/uses.journal.old"][..], true)] {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let own = root.join(id.to_string());
        for file in there {
            let file = own.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"1").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = GossipAgent::new(id, config(port, Some(&root)));
        let started = a.start().await;
        if ours {
            started.unwrap_or_else(|e| panic!("{there:?}: {e}"));
            a.shutdown().await;
            continue;
        }
        let e = started.expect_err("somebody else's directory").to_string();
        assert!(e.contains("persistence") && e.contains(&*own.to_string_lossy()) && e.contains("base_path"), "{e}");
        assert_eq!(mode(&own), 0o755);
        for file in there {
            assert_eq!(mode(&own.join(file)), 0o644, "{file}");
        }
        assert!(!own.join("kv").exists(), "nothing is made in it");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// **#1069's review, finding 5**: a bind address that does not parse, or a node id naming another address, is refused
/// with the rest of the configuration — before the boundary is marked. Before the fix both came after `started` was
/// set, outside the guard, and left the boundary marked on an agent that never ran.
#[tokio::test]
async fn a_start_refused_for_its_bind_address_leaves_the_boundary_unmarked() {
    let port = alloc_port();
    let mut cfg = config(port, None);
    cfg.bind_address = "not-an-address".into();
    let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    let before = tasks(&a);
    let e = a.start().await.expect_err("an unparsable bind address refuses the start");
    assert!(e.to_string().contains("bind_address"), "{e}");
    assert_as_before(&a, before, "bind address");
    let other = alloc_port();
    let b = GossipAgent::new(NodeId::new("127.0.0.1", other).unwrap(), config(port, None));
    let e = b.start().await.expect_err("a node id naming another address refuses the start");
    assert!(matches!(e, crate::error::GossipError::NodeIdMismatch { .. }), "{e:?}");
    assert_as_before(&b, tasks(&b), "node id");
}

/// **#1069's review, finding 3: a start that loses the race never touches the boundary.** The hook stands right after
/// the first start takes the state and before it marks the boundary, and polls a second `start()` once. It is refused
/// `AlreadyRunning` with `started` still unmarked — before the fix the second start marked the boundary before its own
/// CAS, so a refusal of either could leave the other's boundary wrong.
#[tokio::test]
async fn a_start_that_loses_the_race_never_touches_the_boundary() {
    use std::future::Future as _;
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let seen: std::sync::Arc<std::sync::Mutex<Option<(String, bool)>>> = std::sync::Arc::default();
    {
        let seen = std::sync::Arc::clone(&seen);
        super::lifecycle::TEST_AFTER_STATE_TAKEN.pin().insert(id.to_string(), std::sync::Arc::new(move |a: &GossipAgent| {
            let mut slot = seen.lock().unwrap();
            if slot.is_some() {
                return;
            }
            let fut = a.start();
            let mut fut = std::pin::pin!(fut);
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let polled = match fut.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(r) => format!("{r:?}"),
                std::task::Poll::Pending => "pending".into(),
            };
            *slot = Some((polled, a.task_ctx.started.load(Ordering::Acquire)));
        }));
    }
    let a = GossipAgent::new(id.clone(), config(port, None));
    a.start().await.expect("the first start comes up");
    super::lifecycle::TEST_AFTER_STATE_TAKEN.pin().remove(&id.to_string());
    let (polled, started) = seen.lock().unwrap().clone().expect("the hook ran");
    assert!(polled.contains("AlreadyRunning"), "the second start is refused at once: {polled}");
    assert!(!started, "the refused second start did not mark the boundary");
    assert!(a.task_ctx.started.load(Ordering::Acquire), "the first start's boundary stands");
    a.shutdown().await;
}

/// An audit sink that keeps nothing — enough for `start()` to open #995's head journal.
#[cfg(feature = "compliance")]
struct NowhereSink;
#[cfg(feature = "compliance")]
impl crate::AuditSink for NowhereSink {
    fn export(&self, _: &crate::SignedAuditRecord) {}
}

/// **#1073 × #1069: a start refused after #995's head journal is opened** (the startup snapshot, the prepare's last
/// refusal, comes after it) releases the journal with everything else, and the retry opens it again: it is not held by
/// the refused attempt. While the retried node runs, its sink drain owns the journal; once it shuts down, nothing does.
#[cfg(all(unix, feature = "compliance"))]
#[tokio::test]
async fn a_start_refused_after_the_audit_head_journal_opens_releases_it_for_the_retry() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = fresh("audit-head-after");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let dir = kv_dir(&base, &id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("wal.bin"), crate::test_util::torn_log()).unwrap();
    std::fs::write(dir.join("wal.bin.lock"), b"").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let head = base.join(id.to_string()).join("audit").join("head.journal");
    let a = GossipAgent::new(id, with_tls(config(port, Some(&base)), &root));
    a.with_audit_sink(std::sync::Arc::new(NowhereSink));
    let before = tasks(&a);
    let r = a.start().await;
    let head_free = ownable(&head);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = r.expect_err("a failing startup snapshot refuses the start");
    assert!(e.to_string().contains("startup snapshot"), "{e}");
    assert_as_before(&a, before, "after the audit head journal");
    assert!(head.exists(), "the head journal was opened before the refusal (and is not deleted)");
    assert!(head_free, "the refused start released the audit head journal");
    a.start().await.expect("the retry opens the head journal again and comes up");
    assert!(!ownable(&head), "the retried node's sink drain owns the head journal");
    a.shutdown().await;
    assert!(ownable(&head), "after shutdown nothing owns it");
    let _ = std::fs::remove_dir_all(&root);
}

/// **#1073's own refusal, through the guard**: a head journal holding an entry that does not read refuses the start
/// (the head would be a guess). #1073 set `Idle` by hand there, after the WAL writer, the identity's journals and its
/// watcher were already running; now the refusal is `preflight()`'s (#1074, so `mycelium doctor` names it), before the
/// identity is loaded, and nothing of the start is left.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_start_refused_by_an_unreadable_audit_head_journal_leaves_the_agent_as_it_was() {
    let root = fresh("audit-head-bad");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let head = base.join(id.to_string()).join("audit").join("head.journal");
    std::fs::create_dir_all(head.parent().unwrap()).unwrap();
    let body = b"not a head entry";
    let frame = super::journal::frame(body).unwrap();
    std::fs::write(&head, &frame).unwrap();
    let a = GossipAgent::new(id.clone(), with_tls(config(port, Some(&base)), &root));
    a.with_audit_sink(std::sync::Arc::new(NowhereSink));
    let before = tasks(&a);
    let e = a.start().await.expect_err("an unreadable head journal refuses the start");
    assert!(e.to_string().contains("audit head journal"), "{e}");
    assert_as_before(&a, before, "unreadable audit head journal");
    // Since #1074 the refusal is `preflight()`'s (so `mycelium doctor` names it), before the persistence directory is
    // owned and the TLS identity loaded: neither the WAL's directory nor the identity's certificates exist.
    assert!(!kv_dir(&base, &id).exists(), "refused before the persistence directory is taken");
    assert!(!root.join("certs").exists(), "refused before the TLS identity is loaded");
    assert!(a.task_ctx.wal.get().is_none() && a.task_ctx.tls.get().is_none(), "nothing installed");
    assert_eq!(std::fs::read(&head).unwrap(), frame, "the journal is left as it was");
    std::fs::remove_file(&head).unwrap();
    a.start().await.expect("the retry comes up once the journal is readable");
    // The journal is now read in `preflight()`, before the state is taken (#1074): over a running agent and its valid,
    // live journal a second start still answers `AlreadyRunning`.
    assert!(head.exists(), "the running node's head journal is open");
    assert!(matches!(a.start().await, Err(crate::GossipError::AlreadyRunning)), "a second start is AlreadyRunning");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// **#1082's review: the sink is read once.** A sink attached from another task after the prepare read it (here from
/// the hook between prepare and commit, after the startup snapshot) gets no drain — as a sink attached after
/// `start()` does — rather than a drain with no head journal, which would offer records unjournaled under
/// `[persistence]` while `audit.sink` reads enforced. Before the fix the commit read the sink again and spawned that
/// drain.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_sink_attached_during_the_start_gets_no_drain_without_its_head_journal() {
    let root = fresh("audit-sink-late");
    let base = root.join("persist");
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    super::lifecycle::TEST_BEFORE_COMMIT.pin().insert(id.to_string(), std::sync::Arc::new(|a: &GossipAgent| {
        a.with_audit_sink(std::sync::Arc::new(NowhereSink));
    }));
    let a = GossipAgent::new(id.clone(), with_tls(config(port, Some(&base)), &root));
    let r = a.start().await;
    super::lifecycle::TEST_BEFORE_COMMIT.pin().remove(&id.to_string());
    r.expect("the start comes up");
    let head = base.join(id.to_string()).join("audit").join("head.journal");
    assert!(a.task_ctx.audit_sink_tx.get().is_none(), "a sink the prepare did not see gets no drain");
    assert!(!head.exists(), "and no head journal was opened for it");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
