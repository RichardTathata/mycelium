//! SR3's profile revision at the stem's start path (`docs/plans/external-security-review-2026-12-17.md` §SR3, point 4):
//! `secure-single-domain` rev 7 requires `host.component_bounded`, `host.component_no_ambient`, `host.install_signed`
//! and the two `stem.activation_*` ids; rev 8 (#1076, `deprecations.md` §246) adds `host.install_namespaced`, which
//! resolves as `host.install_signed` does. A node that provides every other requirement is built here as the stem binary
//! builds one — its configuration loaded from a file (`GossipConfig::load_from_file`, as `mycelium-stem -c` does), the
//! unit's `[hosts]` attached by [`crate::attach_before_start`] before `start()` — so a refusal is the profile's, not a
//! gap in the setup.

use crate::{attach_before_start, InMemorySource, InstallableCatalog, Provisioner, WasmHost};
use mycelium::test_util::alloc_port;
use mycelium::{GossipAgent, GossipConfig, NodeCapabilityConfig, NodeId, TlsConfig};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The governed-call scaffold's unit: its `[authority]` attaches the evaluator, the execution authority with durable
/// epochs, provider enforcement and the evidence journal from configuration alone.
const PURCHASER: &str = include_str!("../../templates/governed-call/units/purchaser.toml");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sr3-secure-{tag}-{}", alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A node, unstarted, configured from a file to meet every requirement of `secure-single-domain` that is not the
/// capability host's: a certificate issued off-node, a closed HTTPS gateway, identity proofs, an egress list,
/// persistence and `[authority]`. Not the electorate rule: it binds proposals, which a build without `consensus`, as the stem is, does not make,
/// and such a build refuses the setting.
async fn secure_node(root: &Path) -> Arc<GossipAgent> {
    secure_node_under(root, "profile = \"secure-single-domain\"").await
}

/// [`secure_node`] with `first`, the file's first lines, in place of the profile's.
async fn secure_node_under(root: &Path, first: &str) -> Arc<GossipAgent> {
    let port = alloc_port();
    let id = NodeId::new("127.0.0.1", port).unwrap();
    let ca_dir = root.join("issuer");
    {
        let issuer_port = alloc_port();
        let mut icfg = GossipConfig::auto();
        icfg.bind_port = issuer_port;
        icfg.tls = Some({
            let mut tls = TlsConfig::default();
            tls.auto_cert_dir = ca_dir.clone();
            tls
        });
        let issuer = GossipAgent::new(NodeId::new("127.0.0.1", issuer_port).unwrap(), icfg);
        issuer.start().await.expect("the issuer node mints the fleet CA");
        issuer.shutdown().await;
    }
    let cert_dir = root.join("tls");
    let (cert_pem, key_pem) = mycelium::issue_node_cert(&ca_dir, &id, &cert_dir).expect("a node certificate issued off-node");
    std::fs::copy(ca_dir.join("ca-cert.pem"), cert_dir.join("ca-cert.pem")).unwrap();
    let units = root.join("units");
    std::fs::create_dir_all(&units).unwrap();
    std::fs::write(units.join("purchaser.toml"), PURCHASER).unwrap();
    let toml = format!(
        "{first}\nbind_address = \"127.0.0.1\"\nbind_port = {port}\nhttp_port = {http}\n\
         http_addr = \"127.0.0.1\"\ngateway_auth_token = \"s3cret\"\nrequire_identity_proofs = true\ngateways = []\n\n\
         [tls]\nauto_cert_dir = \"{tls}\"\ncert_pem = \"{cert}\"\nkey_pem = \"{key}\"\n\n\
         [gateway_tls]\n\n[egress]\nallow_hosts = [\"idp.coop.example\"]\n\n[persistence]\nbase_path = \"{persist}\"\n\
         sync_mode = \"Flush\"\n\n[authority]\ndeclarations = \"{decl}\"\nunit = \"purchaser\"\njournal = \"{journal}\"\n",
        http = alloc_port(),
        tls = cert_dir.display(),
        cert = cert_pem.display(),
        key = key_pem.display(),
        persist = root.join("persist").display(),
        decl = units.display(),
        journal = root.join("evidence.log").display(),
    );
    let path = root.join("node.toml");
    std::fs::write(&path, toml).unwrap();
    let cfg = GossipConfig::load_from_file(&path).expect("the stem's loader reads it");
    Arc::new(GossipAgent::new(NodeId::new(&cfg.bind_address, cfg.bind_port).unwrap(), cfg))
}

/// A wasm host trusting one agent (non-operator) publisher, with `extra` appended to `[hosts]`.
fn hosts(extra: &str) -> NodeCapabilityConfig {
    let key = format!("pair:{}", "ab".repeat(32));
    NodeCapabilityConfig::from_toml_str(&format!("[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{key}\"]\n{extra}")).unwrap()
}

fn state(agent: &GossipAgent, id: &str) -> &'static str {
    agent.guarantee_report().entry(id).unwrap_or_else(|| panic!("{id} is reported")).resolution.state()
}

/// The stem's start path, as `mycelium-stem` runs it: attach from the unit before `start()`, then start.
async fn stem_start(units: &NodeCapabilityConfig, tag: &str) -> (Arc<GossipAgent>, Result<(), mycelium::GossipError>, PathBuf) {
    let root = scratch(tag);
    let agent = secure_node(&root).await;
    attach_before_start(&agent, units).expect("attached before start");
    let started = agent.start().await;
    (agent, started, root)
}

/// **A stem starts under each secure profile, from a file that an operator can write**, and its report says in words what this build does not do. The stem is built without `consensus`, `a2a` and
/// `otel`: no demand of a profile may be one that only a build with them meets. The setting that binds proposals is refused on it by name, not read and passed over.
///
/// Seen failing first: the file these tests had set `consensus_require_electorate`, and no stem started with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stem_starts_under_each_secure_profile() {
    for (profile, more) in [("secure-single-domain", ""), ("secure-multi-domain", "\ndomain_profile = \"enforced\"\nswim_failure_detector = false")] {
        let root = scratch(profile);
        let agent = secure_node_under(&root, &format!("profile = \"{profile}\"{more}")).await;
        attach_before_start(&agent, &hosts("fuel_per_call = 1000000\n")).expect("attached before start");
        agent.start().await.unwrap_or_else(|e| panic!("{profile}: {e}"));
        let report = agent.guarantee_report();
        assert!(report.node_requirements_satisfied(), "{profile}");
        let moot = report.not_applicable();
        let (_, because) = moot.iter().find(|(id, _)| *id == "cons.safety_profile").unwrap_or_else(|| panic!("{profile}: {moot:?}"));
        assert_eq!(*because, "built without `consensus`: this node proposes nothing");
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&root);

        let root = scratch("with-electorate");
        let agent = secure_node_under(&root, &format!("profile = \"{profile}\"{more}\nconsensus_require_electorate = true")).await;
        let refused = agent.start().await.expect_err("the setting would be read and passed over").to_string();
        assert!(refused.contains("consensus_require_electorate") && refused.contains("the secure profiles count `cons.safety_profile` as met"), "{refused}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// SR3, planned test: **a stem without agent fuel is refused under `secure-single-domain`**, naming the guarantee and
/// the setting. Its `[hosts]` trusts a non-operator publisher and sets no `fuel_per_call`, on a node providing every
/// other requirement. The control runs: the same stem with `fuel_per_call` set starts, every `host.*` id enforced; a
/// stem with no `[hosts]` starts too, reading them `not_applicable`.
///
/// Seen failing first on `main` at `64a114f2` (`secure-single-domain` rev 6): the stem without fuel **started** — the
/// profile did not require `host.component_bounded` — so `expect_err` panicked; the control runs passed there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stem_without_agent_fuel_is_refused_under_secure_single_domain() {
    // Control: the same stem, with fuel for its agent publisher, provides every requirement and starts.
    let (agent, started, root) = stem_start(&hosts("fuel_per_call = 1000000\n"), "fuel").await;
    started.expect("the stem with fuel_per_call starts under secure-single-domain");
    // #1076: its trusted key is bound to nothing, and `host.install_namespaced` reads enforced (an unbound key
    // provides nothing, §243), so rev 8 starts the stem rev 7 started.
    for id in ["host.component_bounded", "host.component_no_ambient", "host.install_signed", "host.install_namespaced"] {
        assert_eq!(state(&agent, id), "enforced", "{id}");
    }
    for id in mycelium::STEM_ACTIVATION_GUARANTEE_IDS {
        assert_eq!(state(&agent, id), "not_applicable", "{id}: the unit declares no [[activation]]");
    }
    assert!(agent.guarantee_report().node_requirements_satisfied());
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);

    // Control: a stem with no `[hosts]` attaches no host policy and starts.
    let (agent, started, root) = stem_start(&NodeCapabilityConfig::default(), "no-hosts").await;
    started.expect("a stem with no [hosts] starts under secure-single-domain");
    for id in ["host.component_bounded", "host.component_no_ambient", "host.install_signed", "host.install_namespaced"] {
        assert_eq!(state(&agent, id), "not_applicable", "{id}");
    }
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);

    // The case: no fuel_per_call while a non-operator publisher is trusted.
    let (agent, started, root) = stem_start(&hosts(""), "no-fuel").await;
    let err = started.expect_err("refused: host.component_bounded is not enforced").to_string();
    for needle in ["profile `secure-single-domain` rev 9", "host.component_bounded", "hosts.fuel_per_call"] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
    assert!(
        !err.contains("host.install_signed") && !err.contains("host.install_namespaced") && !err.contains("host.component_no_ambient"),
        "only the unmet id: {err}"
    );
    drop(agent);
    let _ = std::fs::remove_dir_all(&root);
}

/// SR3, planned test: **a late `Provisioner::new` is refused under a profile requiring the host ids.** A node under
/// `secure-single-domain` that attached no host policy starts — it runs no host, so the `host.*` ids read
/// `not_applicable` — and a provisioner built on it afterwards is refused by name, naming the profile, the ids and the
/// call to make, and nothing is counted as a late attachment. The warned-and-counted variant, under no requiring
/// profile, is `provisioner::tests::a_late_provisioner_without_a_requiring_profile_is_warned_and_counted`.
///
/// Seen failing first on `main` at `64a114f2` (`secure-single-domain` rev 6, which requires no `host.*` id): the
/// provisioner was admitted, warned and counted, so `expect_err` panicked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_provisioner_is_refused_under_a_profile_requiring_the_host_ids() {
    let root = scratch("late");
    let agent = secure_node(&root).await;
    agent.start().await.expect("a node with no capability host starts under secure-single-domain");
    assert_eq!(state(&agent, "host.component_bounded"), "not_applicable");
    let host = Arc::new(WasmHost::metered().expect("engine"));
    let err = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(InMemorySource::new()), 1.0)
        .err()
        .expect("refused: the node would host while its report read not_applicable")
        .to_string();
    for needle in [
        "Provisioner::new",
        "profile `secure-single-domain` rev 9",
        "host.component_bounded",
        "host.install_signed",
        "host.install_namespaced",
        "attach_host_policy",
    ] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
    assert_eq!(agent.late_attachments(), 0, "a refusal is not a late attachment");
    agent.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

/// SR4, invariant 1 under the production profiles: **a stem accepting unsigned entries is refused under
/// `secure-single-domain`**, naming `host.install_signed` and `hosts.accept_unsigned`. Under `accept_unsigned` any
/// catalogue line any peer gossips installs on demand alone (the library form is
/// `provisioner::tests::without_require_provenance_demand_installs_an_unsigned_gossiped_line`); SR3's
/// `host.install_signed` keeps such a stem from starting under the profile. The `[hosts]` sets `fuel_per_call`, so the
/// refusal is that id's alone. Control: the fuel stem of `a_stem_without_agent_fuel_is_refused_under_secure_single_domain`
/// on the same fixture, which starts with `host.install_signed` enforced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stem_accepting_unsigned_entries_is_refused_under_secure_single_domain() {
    let units = NodeCapabilityConfig::from_toml_str(
        "[hosts]\nkinds = [\"wasm-component\"]\naccept_unsigned = true\nfuel_per_call = 1000000\n",
    )
    .unwrap();
    let (agent, started, root) = stem_start(&units, "unsigned").await;
    let err = started.expect_err("refused: host.install_signed is not enforced").to_string();
    // #1076: rev 8 names `host.install_namespaced` beside `host.install_signed` — an entry with no provenance has no
    // publisher to bind. Seen failing first under rev 7, which named only `host.install_signed`.
    for needle in ["profile `secure-single-domain` rev 9", "host.install_signed", "host.install_namespaced", "hosts.accept_unsigned"] {
        assert!(err.contains(needle), "{needle}: {err}");
    }
    assert!(!err.contains("host.component_bounded") && !err.contains("host.component_no_ambient"), "only the unmet id: {err}");
    drop(agent);
    let _ = std::fs::remove_dir_all(&root);
}
