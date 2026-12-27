//! The **stem node** — a node that declares from its unit file and loads what the declarations
//! call for (`docs/plans/design-time-tooling.md` §13, D18; phase R1's runtime half, R2's image).
//!
//! A stem node holds nothing application-specific at deploy time. Given a
//! [`NodeCapabilityConfig`] it:
//!
//! - **advertises** every `[[capability]]` (always-alive; a `probe_url` is the node binary's
//!   probe loop's business and is logged, not honoured, here),
//! - **declares** every `[[requirement]]` (`declare_requirement`) and **defines** every
//!   `[[group]]` (`define_capability_group`), so the design-time file and the runtime vocabulary
//!   are one thing — every declaration still travels as its own evaporating KV entry, and no
//!   other node reads the file,
//! - and, when the file has a `[hosts]` table, runs a **provisioner** configured from it —
//!   kinds → runtimes, install budget, headroom, trusted publisher keys, placement root, fuel —
//!   with every `[[presence]]` as a supervision policy, ticking against the **live** catalogue
//!   (refreshed from KV each tick, because the catalogue arrives by gossip after the node
//!   starts).
//!
//! `[[lane]]`, `[[mandate]]` and `[[rule]]` are vocabulary for the offline check and the
//! evaluator; the stem itself does nothing with them at runtime and says so once at start. The
//! one runtime reading is the node's: with an `[authority]` table in the stem's configuration (a
//! build with `compliance`), `GossipAgent::start()` builds the evaluator from the `[[rule]]`s of
//! the unit it names, and the start line says that instead.
//!
//! **What a stem fleet is not** (plan §13): only WASM components and blobs load dynamically;
//! the stem image is itself a direct deployment; the catalogue is the supply chain, so the
//! publisher keys in `[hosts].trusted_publishers` are the posture to review.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mycelium::{CapValue, Capability, CapabilityGroupHandle, CapabilityReg, GossipAgent, NodeCapabilityConfig, RequirementHandle};

use crate::artifact::ArtifactSource;
use crate::catalog::InstallableCatalog;
use crate::host::WasmHost;
use crate::librarian::{librarian_filter, LIBRARIAN_NAME, LIBRARIAN_NS};
use crate::http_source::DiskStagedSource;
use crate::mesh_source::{serve_artifacts, MeshRangedFetcher};
use crate::provisioner::Provisioner;
use crate::resources::SystemResourceProbe;
use crate::runtime::{BlobRuntime, FuelPolicy};
use crate::task::AbortOnDrop;
use crate::FsLibrarySource;

/// Where a stem node pulls artifact bytes from.
#[derive(Debug, Clone)]
pub enum StemSource {
    /// Peer pull over the mesh from whoever advertises the librarian (or a cache): a component in
    /// one whole-object pull, a blob past the frame cap in ranges, both **staged to disk** and
    /// verified before the runtime reads them (zero-gaps Z3) — nothing the stem pulls lives in
    /// memory, and what it staged it re-serves to peers.
    Mesh { timeout: Duration },
    /// A library directory this node can read (a mounted volume, or the librarian's own store):
    /// ranged, so blobs stream to the placement root.
    Library(std::path::PathBuf),
    /// An object store by URL (`s3://bucket/prefix`, `gs://…`, `file:///dir`; zero-gaps Z1, D1): the
    /// blobs and the manifest live there, credentials come from the environment, the node's egress
    /// policy gates the URL, and what the stem pulls is staged to disk in ranges exactly as from a
    /// mesh peer — and re-served to peers that have no credentials. Needs feature `object_store`.
    Store { url: String },
}

/// How a stem node runs.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `StemOptions::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StemOptions {
    pub source:             StemSource,
    /// The provisioner's tick.
    pub tick:               Duration,
    /// Probability of self-electing for an unmet want on a round (herd damping); `1.0` for a
    /// small fleet or a test.
    pub self_elect_p:       f64,
    /// Re-assertion interval for declared requirements and groups.
    pub declare_interval:   Duration,
    /// How often a live `[[activation]]`'s probe is re-run (X2).
    pub reprobe_every:      Duration,
    /// The decision trace (plan I5): a sink the provisioner records every round's decisions into,
    /// from values it already produced. `None` (the default) records nothing.
    pub trace:              Option<Arc<mycelium::decision::DecisionSink>>,
    /// Where a mesh- or store-sourced stem stages what it pulls (zero-gaps Z3); `None` is this node's own,
    /// `<placement_root>/stage-<node>`. What is staged is content-addressed and verified on read, so a complete stale
    /// file is never served wrong; but **one stage directory belongs to one process**: opening it removes an earlier
    /// run's half-written `.part` files, so a directory two live stems share loses one's in-flight pull on the other's
    /// restart.
    pub stage_dir:          Option<std::path::PathBuf>,
    /// The most one artifact may stage, in bytes (default
    /// [`DEFAULT_MAX_STAGE_BYTES`](crate::DEFAULT_MAX_STAGE_BYTES), 64 GiB). A holder's
    /// `artifact.size` reply past it — or past the entry's own `size_bytes` hint — is refused
    /// before a byte is requested.
    pub max_stage_bytes:    u64,
    /// The most the stage may hold in all, in bytes (default
    /// [`DEFAULT_MAX_STAGE_TOTAL_BYTES`](crate::DEFAULT_MAX_STAGE_TOTAL_BYTES), 256 GiB). Files no line this stem would install
    /// names are removed to make room; a pull that still does not fit is refused.
    pub max_stage_total_bytes: u64,
    /// The least speed at which an artifact may arrive, in bytes a second (default
    /// [`DEFAULT_LEAST_PULL_BYTES_PER_SEC`](crate::DEFAULT_LEAST_PULL_BYTES_PER_SEC), 256 KiB). A slower pull is given up, so that a holder
    /// cannot keep a place for ever. Lower it for a site on a slow line.
    pub least_pull_bytes_per_sec: u64,
}

impl Default for StemOptions {
    fn default() -> Self {
        Self {
            source:           StemSource::Mesh { timeout: Duration::from_secs(5) },
            tick:             Duration::from_millis(500),
            self_elect_p:     0.5,
            declare_interval: Duration::from_secs(5),
            reprobe_every:    Duration::from_secs(10),
            trace:            None,
            stage_dir:        None,
            max_stage_bytes:  crate::DEFAULT_MAX_STAGE_BYTES,
            max_stage_total_bytes: crate::DEFAULT_MAX_STAGE_TOTAL_BYTES,
            least_pull_bytes_per_sec: crate::DEFAULT_LEAST_PULL_BYTES_PER_SEC,
        }
    }
}

/// Why a stem could not start from its file. Each names the section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StemError(pub String);

impl std::fmt::Display for StemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for StemError {}

/// A running stem node. Dropping it retracts every advertisement, requirement and group it
/// declared, stops the provisioner's ticker, and ends its re-probe, `[[serve]]` and peer-serve
/// tasks; installed capabilities are withdrawn with the provisioner, which stops their serving and
/// keeps what they placed (ER5). Prefer [`stop`](Self::stop) to wait for the ticker.
pub struct Stem {
    _caps:   Vec<CapabilityReg>,
    _reqs:   Vec<RequirementHandle>,
    _groups: Vec<CapabilityGroupHandle>,
    stop:    Option<tokio::sync::watch::Sender<bool>>,
    ticker:  Option<tokio::task::JoinHandle<()>>,
    hosted:  Arc<AtomicUsize>,
    /// X2: on the mesh path a hosting stem re-serves its verified cache to peers (the late
    /// joiner's source once the librarian is gone), advertised as `artifact/librarian` with
    /// `role = "cache"` only once the cache holds something.
    /// ER5 PR 2: this and the next two are aborted when the stem is dropped or stopped.
    _peer_serve: Option<AbortOnDrop>,
    /// X2: the `[[activation]]` re-probe task, when the unit declares any.
    reprobe: Option<AbortOnDrop>,
    /// X2: the `[[serve]]` task, when the unit declares any (feature `llm`).
    serve: Option<AbortOnDrop>,
    /// Row M: each `[[activation]]`'s `ns/name`, why its egress proxy refuses it (if it does), and its
    /// `[activation.confine]` — what [`Stem::activation_confinement`] assesses when it is read.
    confinement: Vec<(String, Option<String>, Option<mycelium::ConfineDecl>)>,
    /// Rows L and M: each `[activation.confine.egress]` activation's proxy (or why it could not start),
    /// by its index in the unit's `[[activation]]` list, kept for the stem's life.
    egress: crate::activation::EgressProxies,
    /// `ns/name` of each `[[activation]]`, by index — what [`Stem::set_activation_egress_hosts`] looks up.
    activation_names: Vec<String>,
}

/// Each activation's confinement now: refused when its egress proxy could not start, else what `assess` reads.
fn assess_confinement(declared: &[(String, Option<String>, Option<mycelium::ConfineDecl>)]) -> Vec<(String, crate::activation_sandbox::Confinement)> {
    declared
        .iter()
        .map(|(at, refused, confine)| {
            let c = match refused {
                Some(why) => crate::activation_sandbox::Confinement::Refused { reason: why.clone() },
                None => crate::activation_sandbox::assess(confine.as_ref()),
            };
            (at.clone(), c)
        })
        .collect()
}

/// Start an egress proxy for every `[[activation]]` whose profile names `[activation.confine.egress]`
/// (post-360 rows L and M). A misconfiguration refuses the stem's start by name — a credential that is not
/// a binding on this node, a host the node's allow-list denies, or any way a binding's value could reach a
/// confined command (`check_confined_secrets`, which this crate does not export). A proxy that cannot **start** (it cannot
/// bind, no runtime) is not a start refusal: its activation is refused, by name, each time it would run.
pub fn start_egress_proxies(agent: &GossipAgent, units: &NodeCapabilityConfig) -> Result<crate::activation::EgressProxies, StemError> {
    start_egress_proxies_on(agent, units, crate::EgressProxy::DEFAULT_BIND)
}

/// [`start_egress_proxies`] on `bind` — a test forces a proxy that cannot start with an address in use.
pub fn start_egress_proxies_on(agent: &GossipAgent, units: &NodeCapabilityConfig, bind: std::net::SocketAddr) -> Result<crate::activation::EgressProxies, StemError> {
    check_confined_secrets(agent, units)?;
    let mut out = std::collections::HashMap::new();
    for (i, a) in units.activations.iter().enumerate() {
        let Some(e) = a.confine.as_ref().and_then(|c| c.egress.as_ref()) else { continue };
        let at = format!("{}/{}", a.ns, a.name);
        // A host the node's own allow-list refuses is a misconfiguration, refused here by name.
        crate::activation_egress::parse_hosts(&e.hosts, agent.egress_policy()).map_err(|why| StemError(format!("[[activation]] {at}: {why}")))?;
        #[cfg(any(feature = "gateway", feature = "llm"))]
        let gate = {
            for c in &e.credentials {
                if !agent.egress_credentials().is_some_and(|g| g.has(c)) {
                    return Err(StemError(format!(
                        "[[activation]] {at}: [activation.confine.egress] credential `{c}` is not a binding on this node — add [[egress_credentials]] name = \"{c}\" to the node's config (it is read at the agent's start)"
                    )));
                }
            }
            agent.egress_credentials()
        };
        #[cfg(not(any(feature = "gateway", feature = "llm")))]
        if let Some(c) = e.credentials.first() {
            return Err(StemError(format!(
                "[[activation]] {at}: [activation.confine.egress] credential `{c}` needs a stem built with the `gateway` or `llm` feature (the node's egress gate attaches it)"
            )));
        }
        let started = crate::EgressProxy::start(crate::activation_egress::ProxyOptions {
            label: at.clone(),
            decl: e,
            node_egress: agent.egress_policy(),
            bind,
            limits: Default::default(),
            peer_uid: None,
            fd_budget: None,
            #[cfg(any(feature = "gateway", feature = "llm"))]
            gate,
        });
        if let Err(why) = &started {
            tracing::warn!(activation = %at, reason = %why, "activation egress proxy could not start: the activation is refused, never run without it");
        }
        out.insert(i, started.map(Arc::new));
    }
    Ok(Arc::new(out))
}

/// No credential reaches a **confined** command another way (#644's review, finding 3): for every confined
/// `[[activation]]`, refused by name —
/// - an `[activation.confine] env` entry naming a binding's `value_env` variable;
/// - an `env` entry whose value, as the stem has it, **is** a binding's value (under any name);
/// - a binding's `value_file` the command could read: under the placement root, a `read` or `write` path, or
///   the platform's always-readable set ([`crate::activation_sandbox::readable_roots`]).
///
/// Every binding is checked against every confined activation, not only those granted it: a confined command
/// that can read a value file needs no grant. Names and paths are never echoed (a value pasted into a field
/// would be).
pub fn check_confined_secrets(agent: &GossipAgent, units: &NodeCapabilityConfig) -> Result<(), StemError> {
    let bindings = &agent.config().egress_credentials;
    let root = units.hosts.as_ref().and_then(|h| h.placement_root.clone()).unwrap_or_else(|| "artifacts".into());
    // #644's round-2 review, N7: a value file with a second hard link has another name that may lie in a
    // confined command's readable paths — refused while any activation is confined. (A file moved or linked
    // into a readable path **after** this check is not seen: the check runs once, at start.)
    if units.activations.iter().any(|a| a.confine.is_some()) {
        for (i, b) in bindings.iter().enumerate() {
            if let Some(file) = &b.value_file
                && crate::activation_sandbox::hard_links(file) > 1
            {
                return Err(StemError(format!(
                    "[[egress_credentials]] [{i}] `{}`: its value_file has another hard link, which a confined command might read — give the value one name",
                    b.name
                )));
            }
        }
    }
    for a in &units.activations {
        let Some(c) = &a.confine else { continue };
        let at = format!("{}/{}", a.ns, a.name);
        for v in &c.env {
            if bindings.iter().any(|b| b.value_env.as_deref() == Some(v.as_str())) {
                return Err(StemError(format!(
                    "[[activation]] {at}: [activation.confine] env passes a variable an [[egress_credentials]] binding reads its value from — the value would be in the command's environment; name the binding in [activation.confine.egress] credentials instead"
                )));
            }
            // #644's round-2 review, N7: a value **inside** a longer string, not only equal to one.
            #[cfg(any(feature = "gateway", feature = "llm"))]
            if let (Ok(value), Some(gate)) = (std::env::var(v), agent.egress_credentials())
                && gate.appears_in(&value)
            {
                return Err(StemError(format!(
                    "[[activation]] {at}: [activation.confine] env passes a variable that holds an [[egress_credentials]] binding's value — it would be in the command's environment"
                )));
            }
        }
        let roots = crate::activation_sandbox::readable_roots(c, std::path::Path::new(&root));
        for (i, b) in bindings.iter().enumerate() {
            let Some(file) = &b.value_file else { continue };
            let abs = std::path::absolute(file).unwrap_or_else(|_| file.clone());
            let file = abs.canonicalize().unwrap_or(abs);
            if roots.iter().any(|r| file.starts_with(r)) {
                return Err(StemError(format!(
                    "[[activation]] {at}: [[egress_credentials]] [{i}] `{}`: its value_file is readable by this confined command (under the placement root, a declared read or write path, or the system set) — move the file out of every confined command's reach",
                    b.name
                )));
            }
        }
    }
    Ok(())
}

/// `"pair:<64 hex>"` → the key's id; `field` names the table entry in the refusal.
fn parse_publisher(field: &str, s: &str) -> Result<mycelium::sig::KeyId, StemError> {
    crate::tools::publisher_from_str(s).map_err(|e| StemError(format!("hosts.{field}: {e}")))
}

/// Zero-gaps Z2 (D2): the bearer a `[[serve]]` sends — `api_key` as written, or the value of the
/// variable `api_key_env` names, read once here. An unset variable is a refusal that names it.
///
/// Post-360 plan row L: a `credential` resolves to the binding's **placeholder**, never its value — the
/// node's egress gate attaches the value at the binding's host (`serve::spawn` hands the backend the
/// gate). Whether the node holds that binding is checked by `Stem::start`, which has the agent.
pub fn resolve_serve_key(d: &mycelium::ServeDecl) -> Result<Option<String>, StemError> {
    if let Some(binding) = &d.credential {
        return Ok(Some(mycelium::credential_placeholder(binding)));
    }
    if let Some(lit) = &d.api_key {
        return Ok(Some(lit.clone()));
    }
    match &d.api_key_env {
        None => Ok(None),
        // Named by its section and field, never by the field's contents: a key pasted into
        // `api_key_env` was echoed into a start-time log line (row L's review, finding 2).
        Some(var) => std::env::var(var).map(Some).map_err(|_| StemError(format!(
            "[[serve]] {}/{}: the variable its api_key_env names is not set — export it on this host, or use api_key for a literal", d.ns, d.name
        ))),
    }
}

impl Stem {
    /// Declare everything in `units` on `agent` and, if it hosts, start provisioning.
    /// `agent` must already be started.
    pub fn start(agent: Arc<GossipAgent>, units: &NodeCapabilityConfig, opts: StemOptions) -> Result<Self, StemError> {
        let watch: crate::activation::WatchList = Arc::new(std::sync::Mutex::new(Vec::new()));
        units.validate().map_err(|e| StemError(e.to_string()))?;
        // ER10 (R21): one requirement record per name on a node, so two filters for one name are refused before
        // anything is declared.
        if let Some(why) = units.requirement_filters_conflict() {
            return Err(StemError(why));
        }
        // Beside R21: one prompt skill per name on a node carries one template and backend, so two `[[serve]]` sections
        // of one name with different settings are refused before anything is declared.
        if let Some(why) = units.serve_settings_conflict() {
            return Err(StemError(why));
        }
        // Adopter-surface Y2: refused before anything is declared, so a refused stem has advertised nothing.
        if !units.schedules.is_empty() {
            return Err(StemError("[[schedule]] is run by the application that embeds the node (mycelium::GossipAgent::run_schedule), which supplies the work: a stem has none to run".into()));
        }
        // SR3 (#1047's review, M1): activations run only where the report can say how — refused under a profile that
        // requires the `stem.activation_*` ids when no assessor is attached, warned and counted otherwise.
        if !units.activations.is_empty() {
            agent.require_activation_assessor("Stem::start").map_err(|e| StemError(e.to_string()))?;
        }
        // SR3 (#1048's review, M1): an attached activation assessor must describe this unit's `[[activation]]`s, or the
        // report reads one set of activations while another runs — as the host policy below. An assessor that records
        // nothing cannot be checked, and is refused when this unit runs activations. Refused before anything is declared.
        if let Some(assessor) = agent.activation_assessor() {
            match assessor.describes(&units.activations) {
                Some(true) => {}
                None if units.activations.is_empty() => {}
                Some(false) => {
                    return Err(StemError(format!(
                        "the activation assessor attached to this node does not describe this unit's [[activation]]s \
                         ({} here, each [activation.confine] compared): the report would describe activations that do \
                         not run — attach with `attach_before_start` from the unit the stem starts with",
                        units.activations.len()
                    )));
                }
                None => {
                    return Err(StemError(
                        "the activation assessor attached to this node records no [[activation]]s \
                         (`ActivationAssessor::describing` was not called), so it does not describe this unit's \
                         [[activation]]s: attach with `attach_before_start` from the unit the stem starts with"
                            .into(),
                    ));
                }
            }
        }
        // SR3 (#1047's review, M2): an attached host policy must be the one this unit's `[hosts]` and its host give, or
        // the report reads one host while another runs. Refused before anything is declared.
        if let Some(attached) = agent.host_policy() {
            let Some(h) = &units.hosts else {
                return Err(StemError(
                    "a capability-host policy is attached to this node, and this unit has no [hosts]: the report would \
                     describe a host that does not run — attach from the unit the stem starts with"
                        .into(),
                ));
            };
            let mine = wasm_host_for(h)?.host_policy(h);
            if mine != *attached {
                return Err(StemError(format!(
                    "the capability-host policy attached to this node does not describe this unit's [hosts] ({} differs): \
                     attach with `attach_before_start` from the unit the stem starts with",
                    first_difference(attached, &mine)
                )));
            }
        }
        // Rows L and M: each `[activation.confine.egress]` activation's proxy, before anything can run it.
        let egress = start_egress_proxies(&agent, units)?;

        #[cfg(not(feature = "llm"))]
        if !units.serves.is_empty() {
            return Err(StemError("[[serve]] needs a stem built with the `llm` feature".into()));
        }
        let mut caps = Vec::new();
        for c in &units.capabilities {
            if c.probe_url.is_some() {
                tracing::info!(ns = %c.ns, name = %c.name, "stem: probe_url is not honoured here — advertised as always-alive (the node binary's probe loop honours it)");
            }
            caps.push(agent.capabilities().advertise_capability(c.build_capability_public(), Duration::from_secs(c.ttl_secs)));
        }
        let mut reqs = Vec::new();
        for r in &units.requirements {
            let filter = r.to_filter().map_err(StemError)?;
            reqs.push(agent.capabilities().declare_requirement(filter, opts.declare_interval));
        }
        let mut groups = Vec::new();
        for g in &units.groups {
            let def = g.to_def().map_err(StemError)?;
            groups.push(agent.capabilities().define_capability_group(g.name.as_str(), def, opts.declare_interval));
        }
        if !units.lanes.is_empty() || !units.mandates.is_empty() || !units.rules.is_empty() {
            match &agent.config().authority {
                // `[authority]`: the node's start() built its evaluator from the named unit's rules — enforced at the
                // doors, not vocabulary. Lanes and mandates stay vocabulary either way.
                Some(auth) => tracing::info!(
                    lanes = units.lanes.len(), mandates = units.mandates.len(), rules = units.rules.len(),
                    authority_unit = %auth.unit, declarations = %auth.declarations.display(),
                    "stem: [authority] is attached — this node's evaluator enforces the named unit's [[rule]]s at its \
                     doors; lanes and mandates are vocabulary for the check"
                ),
                None => tracing::info!(
                    lanes = units.lanes.len(), mandates = units.mandates.len(), rules = units.rules.len(),
                    "stem: lanes, mandates and rules are vocabulary for the check and the evaluator — nothing to do at \
                     runtime without an [authority] table, which builds this node's evaluator from a unit's rules"
                ),
            }
        }

        let hosted = Arc::new(AtomicUsize::new(0));
        let (stop, ticker, peer_serve) = match &units.hosts {
            None => {
                if !units.presence.is_empty() {
                    return Err(StemError("[[presence]] needs a [hosts] table: only a hosting unit can keep providers alive".into()));
                }
                (None, None, None)
            }
            Some(h) => {
                let metered = h.fuel_per_call.is_some() || h.operator_fuel_per_call.is_some();
                let host = wasm_host_for(h)?;
                // Zero-gaps Z3: the mesh path stages to disk through the same `DiskStagedSource` an
                // object store fills — a component in one pull, a blob past the frame cap in ranges —
                // under `<placement_root>/stage-<node>` (or `stage_dir`), so nothing pulled lives in memory
                // and the provisioner streams it like a library blob.
                let (source, mesh): (Arc<dyn ArtifactSource + Send + Sync>, Option<Arc<DiskStagedSource>>) = match &opts.source {
                    StemSource::Mesh { timeout } => {
                        let stage_dir = opts.stage_dir.clone().unwrap_or_else(|| default_stage_dir(h.placement_root.as_deref(), agent.node_id()));
                        let fetcher = Arc::new(MeshRangedFetcher::resolving(Arc::clone(&agent), librarian_filter(), *timeout).with_least_bytes_per_sec(opts.least_pull_bytes_per_sec));
                        let staged = Arc::new(DiskStagedSource::open(fetcher, &stage_dir)
                            .map_err(|e| StemError(format!("stage {}: {e}", stage_dir.display())))?
                            .with_max_stage_bytes(opts.max_stage_bytes)
                            .with_max_total_bytes(opts.max_stage_total_bytes)
                            .with_least_bytes_per_sec(opts.least_pull_bytes_per_sec));
                        (Arc::clone(&staged) as Arc<dyn ArtifactSource + Send + Sync>, Some(staged))
                    }
                    StemSource::Library(dir) => (Arc::new(
                        FsLibrarySource::open(dir).map_err(|e| StemError(format!("library {}: {e}", dir.display())))?,
                    ), None),
                    #[cfg(feature = "object_store")]
                    StemSource::Store { url } => {
                        let stage_dir = opts.stage_dir.clone().unwrap_or_else(|| default_stage_dir(h.placement_root.as_deref(), agent.node_id()));
                        let fetcher = Arc::new(
                            crate::object_store_source::ObjectStoreFetcher::from_url(url, agent.egress_policy().clone())
                                .map_err(|e| StemError(format!("store {url}: {e}")))?,
                        );
                        let staged = Arc::new(DiskStagedSource::open(fetcher, &stage_dir)
                            .map_err(|e| StemError(format!("stage {}: {e}", stage_dir.display())))?
                            .with_max_stage_bytes(opts.max_stage_bytes)
                            .with_max_total_bytes(opts.max_stage_total_bytes)
                            .with_least_bytes_per_sec(opts.least_pull_bytes_per_sec));
                        (Arc::clone(&staged) as Arc<dyn ArtifactSource + Send + Sync>, Some(staged))
                    }
                    #[cfg(not(feature = "object_store"))]
                    StemSource::Store { url } => {
                        return Err(StemError(format!("a store URL ({url}) needs a stem built with the `object_store` feature")));
                    }
                };
                // X2: whatever this stem staged and verified, it will answer for — in ranges too — so
                // a peer's pull finds it here before the library of record.
                let peer_serve = mesh.as_ref().map(|m| {
                    AbortOnDrop::new(serve_artifacts(Arc::clone(&agent), Arc::clone(m) as Arc<dyn ArtifactSource + Send + Sync>))
                });
                let mut prov = Provisioner::new(
                    Arc::clone(&agent),
                    Arc::new(host),
                    InstallableCatalog::from_kv(&agent.kv()),
                    source,
                    opts.self_elect_p,
                )
                .map_err(|e| StemError(format!("provisioner: {e}")))?;
                if let Some(sink) = opts.trace.clone() {
                    prov.with_decision_trace(sink);
                }
                // `[hosts].kinds` is what this stem may run — exactly (#736's review, defect A): the
                // WASM-component runtime `Provisioner::new` registers goes unless it is declared, as
                // `wire-check` and the unit-file reference already read it.
                let kinds = h
                    .kinds
                    .iter()
                    .map(|k| crate::tools::kind_from_name(k).ok_or_else(|| StemError(format!("hosts.kinds: unknown artifact kind {k:?}"))))
                    .collect::<Result<Vec<_>, _>>()?;
                if kinds.is_empty() {
                    tracing::warn!("[hosts] kinds is empty: this stem hosts no artifact kind and installs nothing");
                }
                prov.restrict_kinds(kinds);
                if h.kinds.iter().any(|k| k == "blob") {
                    let root = h.placement_root.clone().unwrap_or_else(|| "artifacts".into());
                    let mut blob = BlobRuntime::new(root);
                    if !units.activations.is_empty() {
                        blob = blob.with_entry_activation(crate::activation::hook_with_egress(units.activations.clone(), Arc::clone(&watch), Arc::clone(&egress)));
                    }
                    prov.register_runtime(Arc::new(blob));
                }
                if let Some(b) = h.install_budget_bytes {
                    prov.set_install_budget(b);
                }
                if let Some(secs) = h.install_deadline_secs {
                    prov.set_install_deadline(Duration::from_secs(secs));
                }
                if let Some(hr) = h.headroom {
                    prov.set_resource_policy(Arc::new(SystemResourceProbe::new()), hr);
                }
                if !h.trusted_publishers.is_empty() {
                    let keys = h
                        .trusted_publishers
                        .iter()
                        .map(|s| parse_publisher("trusted_publishers", s))
                        .collect::<Result<Vec<_>, _>>()?;
                    // SR7: set before the first round (the ticker below runs it), so never refused here; a refusal
                    // would be a start-order bug, said by name rather than ignored.
                    // SR5, #1060: a key no binding names provides nothing here — each line it signs is refused
                    // `namespace_not_bound` (counted, `mycelium_artifact_publisher_unbound_total`); said once here, by key.
                    let bindings = crate::catalog::PublisherBindings::from_hosts(h).map_err(StemError)?;
                    let unbound: Vec<String> = bindings.unbound(&keys).map(crate::catalog::key_name).collect();
                    if !unbound.is_empty() {
                        tracing::warn!(keys = %unbound.join(", "),
                            "[hosts] trusted publisher keys with no publisher_namespaces binding provide nothing here: every line \
                             one signs is refused namespace_not_bound at both provisioning passes, the publish route and staging \
                             (deprecations.md §243) — bind each key to the namespaces it may provide");
                    }
                    prov.require_provenance(keys).map_err(|e| StemError(e.to_string()))?;
                    prov.bind_publishers(bindings).map_err(|e| StemError(e.to_string()))?;
                } else if h.accept_unsigned {
                    // `validate()` refused the empty list unless this was said on purpose; say it
                    // back once, where the operator reads the start.
                    tracing::warn!(
                        "[hosts] accept_unsigned = true: this stem installs entries with no provenance — \
                         any catalogue line any peer gossips installs here; list trusted_publishers to close it"
                    );
                } else {
                    // Unreachable through `NodeCapabilityConfig::validate()`; a config built in code
                    // and never validated gets the same refusal, by name.
                    return Err(StemError(
                        "hosts.trusted_publishers is empty and hosts.accept_unsigned is not set: list the publisher keys, or accept unsigned entries on purpose".into(),
                    ));
                }
                if metered {
                    let operator_publishers = h
                        .operator_publishers
                        .iter()
                        .map(|s| parse_publisher("operator_publishers", s))
                        .collect::<Result<Vec<_>, _>>()?;
                    prov.set_fuel_policy(FuelPolicy {
                        operator_publishers,
                        agent_budget: h.fuel_per_call,
                        operator_budget: h.operator_fuel_per_call,
                    });
                }
                if !h.trusted_reviewers.is_empty() {
                    let keys = h.trusted_reviewers.iter().map(|s| parse_publisher("trusted_reviewers", s)).collect::<Result<Vec<_>, _>>()?;
                    prov.require_reviewers(keys).map_err(|e| StemError(e.to_string()))?;
                }
                for p in &units.presence {
                    let filter = p.filter.to_filter().map_err(StemError)?;
                    match p.max_providers {
                        Some(max) => prov.supervise_band(filter, p.min_providers, max),
                        None => prov.supervise(filter, p.min_providers),
                    }
                }
                let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
                let tick = opts.tick;
                let kv = agent.kv();
                let hosted_w = Arc::clone(&hosted);
                let cache_agent = Arc::clone(&agent);
                // Staging runs beside the rounds: a holder that does not answer holds up neither them nor another line's pull.
                // The provisioner takes a line up once its bytes are here.
                let staging = mesh.as_ref().map(|m| {
                    let staged = Arc::clone(m);
                    prov.install_only(Arc::new(move |id: &crate::artifact::ArtifactId| crate::artifact::RangedArtifactSource::size(staged.stage(), id).is_some()));
                    let (wanted, rx) = tokio::sync::watch::channel(Vec::new());
                    (wanted, AbortOnDrop::new(tokio::spawn(run_staging(Arc::clone(m), rx, UNWANTED_FOR))))
                });
                let ticker = tokio::spawn(async move {
                    let mut cache_cap: Option<CapabilityReg> = None;
                    loop {
                        if *stop_rx.borrow_and_update() {
                            break;
                        }
                        prov.refresh_catalog(InstallableCatalog::from_kv(&kv));
                        // The round first: it checks the signatures of the lines that came, once, and staging reads its answer.
                        prov.provision_round();
                        hosted_w.store(prov.hosted_count(), Ordering::Relaxed);
                        if let (Some(m), Some((wanted, _))) = (&mesh, &staging) {
                            // Every line this stem could install (`stageable`), once: a component whole, a blob in ranges, each
                            // bounded by the line's size and the stage's limits.
                            wanted.send_replace(prov.catalog().entries().iter().filter(|e| stageable(&prov, e)).map(|e| (e.artifact, e.size_bytes, e.is_signed())).collect());
                            // Once the stage holds something, say so: a peer holder, not the
                            // library of record.
                            if cache_cap.is_none() && m.stage().list().map(|l| !l.is_empty()).unwrap_or(false) {
                                cache_cap = Some(cache_agent.capabilities().advertise_capability(
                                    Capability::new(LIBRARIAN_NS, LIBRARIAN_NAME).with("role", CapValue::Text(Arc::from("cache"))),
                                    Duration::from_secs(30),
                                ));
                            }
                        }
                        tokio::select! {
                            _ = tokio::time::sleep(tick) => {}
                            _ = stop_rx.changed() => {}
                        }
                    }
                    drop(staging);
                    drop(cache_cap);
                    // ER5: withdraw every advertisement and retire every install — its serve loop stops, its
                    // placed bytes stay. An abort of this task drops `prov`, which does the same.
                    prov.shutdown();
                });
                (Some(stop_tx), Some(ticker), peer_serve)
            }
        };

        // Row M: say once, at start, what applies to each activation — confined (and how), unconfined
        // (the default, with the stem's privileges), or refused (a profile this node cannot apply).
        // An activation whose egress proxy could not start is refused (rows L and M).
        let confinement: Vec<(String, Option<String>, Option<mycelium::ConfineDecl>)> = units
            .activations
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let refused = match egress.get(&i) {
                    Some(Err(why)) => Some(why.clone()),
                    _ => None,
                };
                (format!("{}/{}", a.ns, a.name), refused, a.confine.clone())
            })
            .collect();
        for (at, c) in &assess_confinement(&confinement) {
            use crate::activation_sandbox::Confinement::*;
            match c {
                Unconfined => tracing::info!(activation = %at, "activation unconfined: its commands run with this stem's privileges (no [activation.confine])"),
                Confined { backend } => tracing::info!(activation = %at, backend = backend.as_str(), "activation confined"),
                // ER36 review: Seatbelt's answer not settled yet (`activation_sandbox::settle_seatbelt` not called, or a
                // transient probe): refused for now, not "cannot be applied".
                Refused { reason } if reason.contains("unavailable for now") => tracing::info!(activation = %at, %reason, "activation confinement not yet probed: refused until this node's answer settles, never run unconfined"),
                Refused { reason } => tracing::warn!(activation = %at, %reason, "activation refused: its [activation.confine] profile cannot be applied on this node, and it will not run unconfined"),
            }
        }
        let reprobe = (!units.activations.is_empty()).then(|| AbortOnDrop::new(crate::activation::spawn_reprobe(watch, opts.reprobe_every)));
        #[cfg(feature = "llm")]
        let serve = if units.serves.is_empty() {
            None
        } else {
            // Zero-gaps Z2: every key resolved here, before anything is served — an unset variable
            // refuses the start by name rather than serving a skill with no key.
            let resolved = units.serves.iter()
                .map(|d| resolve_serve_key(d).map(|k| (d.clone(), k)))
                .collect::<Result<Vec<_>, _>>()?;
            // Row L: a `credential` must name a binding this node's gate holds — refused by name here,
            // not discovered as an endpoint's 401 (or a skill that never answers) later.
            for d in &units.serves {
                let Some(binding) = &d.credential else { continue };
                let Some(gate) = agent.egress_credentials().filter(|g| g.has(binding)) else {
                    return Err(StemError(format!(
                        "[[serve]] {}/{}: credential `{binding}` is not a binding on this node — add [[egress_credentials]] name = \"{binding}\" to the node's config (it is read at the agent's start)",
                        d.ns, d.name
                    )));
                };
                // Row L's review, finding 9: the endpoint the skill calls must be one its binding
                // authorises — refused here, by name, not as every call's refusal at the gate.
                let url = format!("{}/chat/completions", d.endpoint.trim_end_matches('/'));
                if let Err(e) = gate.authorises(binding, &url) {
                    return Err(StemError(format!("[[serve]] {}/{}: its endpoint is not one credential `{binding}` authorises — {e}", d.ns, d.name)));
                }
            }
            Some(AbortOnDrop::new(crate::serve::spawn(Arc::clone(&agent), resolved, opts.tick)))
        };
        #[cfg(not(feature = "llm"))]
        let serve: Option<AbortOnDrop> = None;
        let activation_names = units.activations.iter().map(|a| format!("{}/{}", a.ns, a.name)).collect();
        Ok(Self { _caps: caps, _reqs: reqs, _groups: groups, stop, ticker, hosted, _peer_serve: peer_serve, reprobe, serve, confinement, egress, activation_names })
    }

    /// The egress proxy of the `[[activation]]` providing `ns/name`, when its profile names one and it is
    /// running (rows L and M).
    pub fn activation_egress(&self, ns: &str, name: &str) -> Option<Arc<crate::EgressProxy>> {
        let at = format!("{ns}/{name}");
        self.activation_names
            .iter()
            .enumerate()
            .filter(|(_, n)| **n == at)
            .find_map(|(i, _)| self.egress.get(&i).and_then(|r| r.as_ref().ok()).cloned())
    }

    /// Replace the egress allow-list of the `[[activation]]` providing `ns/name` **while the stem runs**
    /// (post-360 row M's live network allow-list): the next request its command makes meets the new list;
    /// the command, its confinement profile and the proxy's port are unchanged. Every entry is checked as
    /// at start (form, duplicates, the node's egress allow-list) before anything changes — on `Err` the old
    /// list stands. Only `hosts` changes live; `credentials` and `env` are fixed for the stem's life.
    pub fn set_activation_egress_hosts(&self, ns: &str, name: &str, hosts: &[String]) -> Result<(), StemError> {
        let proxy = self.activation_egress(ns, name).ok_or_else(|| {
            StemError(format!("[[activation]] {ns}/{name}: no running egress proxy (the stem started without an [activation.confine.egress] table for it — a table added later needs a restart — or its proxy could not start)"))
        })?;
        proxy.set_hosts(hosts).map_err(|e| StemError(format!("[[activation]] {ns}/{name}: {e}")))
    }

    /// Apply `units`' `[activation.confine.egress] hosts` to each running proxy — what `mycelium-stem` does on
    /// `SIGHUP` with its unit file re-read. One answer per activation in `units` that names an egress table —
    /// the list now in force, or why it was refused (the old list then stands) — and one per running proxy the
    /// file no longer names, narrowed to an empty list. Only `hosts` is applied; every other change in the
    /// file needs a restart.
    pub fn reload_egress_hosts(&self, units: &NodeCapabilityConfig) -> Vec<(String, Result<Vec<String>, StemError>)> {
        let named: Vec<(String, &mycelium::EgressDecl)> = units
            .activations
            .iter()
            .filter_map(|a| a.confine.as_ref().and_then(|c| c.egress.as_ref()).map(|e| (format!("{}/{}", a.ns, a.name), e)))
            .collect();
        let mut out: Vec<(String, Result<Vec<String>, StemError>)> = named
            .iter()
            .map(|(at, e)| {
                let (ns, name) = at.split_once('/').unwrap_or((at.as_str(), ""));
                let applied = self
                    .set_activation_egress_hosts(ns, name, &e.hosts)
                    .and_then(|()| self.activation_egress(ns, name).map(|p| p.hosts()).ok_or_else(|| StemError("its proxy is gone".into())));
                (at.clone(), applied)
            })
            .collect();
        // #644's review, finding 2: a running proxy the re-read file no longer names — its table removed, its
        // activation removed or renamed — is narrowed to nothing, by name; the narrowest list is the one the
        // file now states for it.
        for (i, at) in self.activation_names.iter().enumerate() {
            if named.iter().any(|(n, _)| n == at) {
                continue;
            }
            if let Some(Ok(proxy)) = self.egress.get(&i) {
                let applied = proxy.set_hosts(&[]).map(|()| proxy.hosts()).map_err(StemError);
                tracing::warn!(activation = %at, "egress reload: the unit file no longer names this activation's egress table — its proxy now carries nothing (restart the stem to remove it)");
                out.push((at.clone(), applied));
            }
        }
        out
    }

    /// What applies to each `[[activation]]` (`ns/name`) on this node (row M): confined and by which backend,
    /// unconfined, or refused. ER36 review: assessed **when read**, from the Seatbelt answer `prepare_with` reads — a
    /// stem started before that answer settled (no `activation_sandbox::settle_seatbelt`) reads *refused, unavailable
    /// for now* until it does, never for good. Until ER36 it returned the reading taken at start, as a slice. The
    /// node-wide summary is the `stem.activation_confined` guarantee
    /// ([`crate::activation_sandbox::confinement_assessment`]).
    pub fn activation_confinement(&self) -> Vec<(String, crate::activation_sandbox::Confinement)> {
        assess_confinement(&self.confinement)
    }

    /// How many artifacts this stem currently hosts (as of its last tick).
    pub fn hosted_count(&self) -> usize {
        self.hosted.load(Ordering::Relaxed)
    }

    /// ER5 PR 2's test: an abort handle per background task the stem holds besides its ticker — what a drop must end.
    #[cfg(test)]
    fn background_tasks(&self) -> Vec<(&'static str, tokio::task::AbortHandle)> {
        [("peer_serve", &self._peer_serve), ("reprobe", &self.reprobe), ("serve", &self.serve)]
            .into_iter()
            .filter_map(|(n, t)| t.as_ref().map(|t| (n, t.abort_handle())))
            .collect()
    }

    /// Stop the provisioner's ticker and wait for it — it ends in `Provisioner::shutdown` — then end the re-probe,
    /// `[[serve]]` and peer-serve tasks; declarations are retracted on drop. A drop does the same without the wait
    /// (ER5): it aborts the ticker, whose provisioner shuts down as it drops, and the three tasks' guards abort them.
    pub async fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
        if let Some(t) = self.ticker.take() {
            let _ = t.await;
        }
        drop((self._peer_serve.take(), self.reprobe.take(), self.serve.take()));
    }
}

impl Drop for Stem {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(true);
        }
        if let Some(t) = self.ticker.take() {
            t.abort();
        }
    }
}

/// The stem tick's retry discipline for staging. A failed stage is not retried every tick: after
/// the n-th consecutive failure the next attempt is due `2^min(n,6)` ticks after the failure
/// (2, 4, … at most 64). No holder answering is not a failure — nothing was staged, and a
/// catalogue line can gossip ahead of its bytes — so it is retried on the next tick. Over the mesh
/// a listed holder that does not answer in time is *no holder answering* too, so it is re-asked
/// each tick, each ask costing the fetcher's timeout, for as long as it is a candidate (ER35, R13-04). Counted in
/// ticks, so it needs no clock of its own.
#[derive(Default)]
struct StageBackoff {
    /// Per id: consecutive failures, and the tick the next attempt is due.
    failures: std::collections::HashMap<crate::artifact::ArtifactId, (u32, u64)>,
}

impl StageBackoff {
    fn retain(&mut self, keep: impl Fn(&crate::artifact::ArtifactId) -> bool) {
        self.failures.retain(|id, _| keep(id));
    }

    fn due(&self, id: &crate::artifact::ArtifactId, tick: u64) -> bool {
        self.failures.get(id).is_none_or(|&(_, next)| tick >= next)
    }

    fn record(&mut self, id: crate::artifact::ArtifactId, outcome: crate::http_source::StageOutcome, tick: u64) {
        use crate::http_source::StageOutcome::*;
        match outcome {
            Staged => {
                self.failures.remove(&id);
            }
            NoHolder => {}
            Failed => {
                let e = self.failures.entry(id).or_insert((0, 0));
                e.0 = e.0.saturating_add(1);
                e.1 = tick.saturating_add(1u64 << e.0.min(6));
            }
        }
    }
}

/// How long no line must have named a file of the stage before it may go to make room.
const UNWANTED_FOR: Duration = Duration::from_secs(300);

/// How many artifacts a stem pulls at once.
const PULLS_AT_ONCE: usize = 4;

/// Pull what `wanted` names, each with its size and whether a signed line states it, into the stage until its sender goes: [`PULLS_AT_ONCE`] at a time, the artifact never tried before the one
/// tried longest ago, each at most once a round and a failed one after its [`StageBackoff`]. So a line whose holder is silent costs the
/// others one place among the pulls for the length of a request, and a new line goes ahead of it. Every round sends `wanted`, changed
/// or not, and that is the clock here.
async fn run_staging(stage: Arc<DiskStagedSource>, mut wanted: tokio::sync::watch::Receiver<Vec<(crate::artifact::ArtifactId, u64, bool)>>, unwanted_for: Duration) {
    use std::collections::HashMap;
    let mut backoff = StageBackoff::default();
    let mut tried: HashMap<crate::artifact::ArtifactId, u64> = HashMap::new();
    let mut running: HashMap<tokio::task::Id, crate::artifact::ArtifactId> = HashMap::new();
    let mut pulls = tokio::task::JoinSet::new();
    let mut round: u64 = 0;
    // Since when no line names a file of the stage. It counts from when the catalogue was first heard: after a restart, not before.
    let mut unwanted: HashMap<crate::artifact::ArtifactId, u64> = HashMap::new();
    loop {
        tokio::select! {
            sent = wanted.changed() => {
                if sent.is_err() {
                    return;
                }
                round += 1;
            }
            Some(done) = pulls.join_next_with_id() => {
                let (task, outcome) = match done {
                    Ok((task, outcome)) => (task, outcome),
                    Err(e) => (e.id(), crate::http_source::StageOutcome::Failed),
                };
                if let Some(id) = running.remove(&task) {
                    backoff.record(id, outcome, round);
                }
            }
        }
        let mut next = wanted.borrow_and_update().clone();
        let named: std::collections::HashSet<_> = next.iter().map(|(id, ..)| *id).collect();
        backoff.retain(|id| named.contains(id));
        tried.retain(|id, _| named.contains(id));
        let now = mycelium::sim_seam::mono_now_ns();
        // While the catalogue is silent the time starts again every round.
        unwanted.retain(|id, _| !named.is_empty() && !named.contains(id));
        for id in stage.staged_here().into_iter().filter(|id| !named.contains(id)) {
            unwanted.entry(id).or_insert(now);
        }
        let mut spare: Vec<_> = unwanted.iter().filter(|(_, since)| u128::from(now - **since) >= unwanted_for.as_nanos()).map(|(id, since)| (*since, *id)).collect();
        spare.sort_by_key(|(since, _)| *since);
        let spare: Arc<[_]> = spare.into_iter().map(|(_, id)| id).collect();
        next.retain(|(id, ..)| tried.get(id).is_none_or(|at| *at < round) && backoff.due(id, round));
        next.sort_by_key(|(id, ..)| tried.get(id).copied().unwrap_or(0));
        for (id, size, stated) in next {
            if pulls.len() >= PULLS_AT_ONCE {
                break;
            }
            if running.values().any(|r| *r == id) || crate::artifact::RangedArtifactSource::size(stage.stage(), &id).is_some() {
                continue;
            }
            tried.insert(id, round);
            let (stage, wanted, spare) = (Arc::clone(&stage), wanted.clone(), Arc::clone(&spare));
            let task = pulls.spawn(async move {
                // As it is when the room is made: a line may have come since.
                let spare = || { let named = wanted.borrow(); spare.iter().filter(|id| !named.iter().any(|(w, ..)| w == *id)).copied().collect() };
                stage.try_stage_among(&id, size, stated, &spare).await
            });
            running.insert(task.id(), id);
        }
    }
}

/// Whether a stem's mesh staging pulls `entry`'s bytes: a kind this stem declares, and a line the provisioner does not
/// refuse by name — a substrate namespace or a plumbing mark (`mycelium::capability::is_reserved_for_the_substrate`,
/// SR9), or a line its verified signer's binding does not cover, or whose signer no binding names
/// (`namespace_not_bound`, SR5, #1060), or a line that has expired by this node's clock — which can not be
/// installed here, so its bytes are neither pulled nor re-served. Nor does a line no trusted publisher signed stage: any member
/// can gossip one. A stem that trusts no key (`accept_unsigned`) installs such lines, and stages them.
fn stageable(prov: &Provisioner, entry: &crate::catalog::InstallableEntry) -> bool {
    prov.kind_declared(entry.kind)
        && !mycelium::capability::is_reserved_for_the_substrate(&entry.provides.namespace, &entry.provides.name)
        && prov.provenance_ok(entry)
        && !prov.refused_by_binding(entry)
        && !prov.refused_by_expiry(entry)
}

/// The wasm host a `[hosts]` table asks for. D19: the engine counts fuel whenever any budget is
/// declared (who pays is the provisioner's policy, decided per entry from its verified signer).
/// Row D: every call is bounded in wall-clock time, metered or not — `call_deadline_ms`, or the
/// host's `DEFAULT_CALL_DEADLINE`.
fn wasm_host_for(h: &mycelium::HostsDecl) -> Result<WasmHost, StemError> {
    let metered = h.fuel_per_call.is_some() || h.operator_fuel_per_call.is_some();
    let host = if metered { WasmHost::metered() } else { WasmHost::new() }
        .map_err(|e| StemError(format!("wasm host: {e}")))?;
    let host = match h.call_deadline_ms {
        Some(ms) => host.with_call_deadline(Some(Duration::from_millis(ms))),
        None => host,
    };
    // SR3: the operator's memory cap (`validate()` holds it in (0, 4 GiB]); absent, the host's 256 MiB stands.
    Ok(match h.memory_limit_bytes {
        Some(bytes) => host.with_memory_cap(bytes),
        None => host,
    })
}

/// **What a stem attaches to its node before `start()`** (SR3, `docs/plans/external-security-review-2026-12-17.md`):
/// the capability host's policy, read from the host `[hosts]` builds ([`WasmHost::host_policy`] over the same
/// `wasm_host_for` that [`Stem::start`] configures its provisioner from), so the `host.*` guarantees and the host's
/// behaviour read one source; and the activation assessor behind `stem.activation_confined` and
/// `stem.activation_egress`, read live when the report is read (ER36). A unit with no `[hosts]` attaches no host
/// policy (the `host.*` ids read *not_applicable*). `mycelium-stem` calls it before `agent.start()`, and its `--doctor`
/// passes it to [`mycelium::doctor::run_attached`] ([`stem_doctor`]), so the doctor's verdict is the start's.
///
/// Settle the Seatbelt answer first (`activation_sandbox::settle_seatbelt`) where it matters to the verdict: the
/// assessment reads it live, and an unsettled answer reads *unavailable for now*.
///
/// Both are attached by `GossipAgent::attach_stem`, which checks both slots first: a second call, or one after `start()`,
/// attaches neither (#1047's review, L4).
pub fn attach_before_start(agent: &GossipAgent, units: &NodeCapabilityConfig) -> Result<(), StemError> {
    let policy = match &units.hosts {
        Some(h) => Some(wasm_host_for(h)?.host_policy(h)),
        None => None,
    };
    let assessor = mycelium::ActivationAssessor::new(
        crate::activation_sandbox::confinement_assessment(units),
        crate::activation_egress::egress_assessment(units),
    )
    .describing(&units.activations);
    agent.attach_stem(policy, assessor).map_err(|e| StemError(e.to_string()))
}

/// The first field in which two host policies differ, for a refusal that names it.
fn first_difference(attached: &mycelium::HostPolicy, mine: &mycelium::HostPolicy) -> &'static str {
    if attached.kinds != mine.kinds { "kinds" }
    else if attached.fuel_per_call != mine.fuel_per_call { "fuel_per_call" }
    else if attached.operator_fuel_per_call != mine.operator_fuel_per_call { "operator_fuel_per_call" }
    else if attached.trusted_publishers != mine.trusted_publishers { "trusted_publishers" }
    else if attached.operator_publishers != mine.operator_publishers { "operator_publishers" }
    else if attached.accept_unsigned != mine.accept_unsigned { "accept_unsigned" }
    else if attached.trusted_reviewers != mine.trusted_reviewers { "trusted_reviewers" }
    else if attached.publisher_namespaces != mine.publisher_namespaces { "publisher_namespaces" }
    else if attached.call_deadline_ms != mine.call_deadline_ms { "call_deadline_ms" }
    else { "the host's limits or grants" }
}

/// **The stem's doctor** (SR3, #1044's review M2): `mycelium::doctor::run_attached` over `config_path` with
/// [`attach_before_start`] as the attachment — the same function the stem's start runs — so the report reads the
/// `host.*` and `stem.activation_*` guarantees as the stem would start with them, and a profile refusal is the one its
/// `start()` would give. Call it inside a tokio runtime. A failed attachment is the doctor's refusal, stage `attach`.
pub fn stem_doctor(config_path: Option<&std::path::Path>, units: &NodeCapabilityConfig) -> mycelium::doctor::Doctor {
    let mut failed: Option<String> = None;
    let mut d = mycelium::doctor::run_attached(config_path, |agent| {
        if let Err(e) = attach_before_start(&agent, units) {
            failed = Some(e.0);
        }
        agent
    });
    if let Some(reason) = failed {
        d.refusal = Some(mycelium::doctor::Refusal { stage: "attach", field: "units".into(), reason });
    }
    d
}

/// Where a mesh- or store-sourced stem stages when `StemOptions::stage_dir` is not set: **this node's own**,
/// `<placement_root>/stage-<node>` (or `$TMPDIR/mycelium-stem-stage-<node>`). One stage directory belongs to one process —
/// opening it sweeps an earlier run's half-written parts — so two stems on one placement root must not share one (ER18,
/// review round 2; it was `<placement_root>/stage`, and before that the temp default named only the port).
fn default_stage_dir(placement_root: Option<&str>, node: &mycelium::NodeId) -> std::path::PathBuf {
    let node: String = node.to_string().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    match placement_root {
        Some(root) => std::path::Path::new(root).join(format!("stage-{node}")),
        None => std::env::temp_dir().join(format!("mycelium-stem-stage-{node}")),
    }
}

#[cfg(test)]
mod tests {
    /// ER18, review round 2: **two stems sharing a placement root do not share a stage.** Opening a stage sweeps an
    /// earlier run's half-written parts, so a shared default directory let one stem's restart delete the other's
    /// in-flight pull. Seen failing first: both stems defaulted to `<placement_root>/stage`.
    #[test]
    fn two_stems_on_one_placement_root_stage_apart() {
        let a = mycelium::NodeId::new("127.0.0.1", 7001).unwrap();
        let b = mycelium::NodeId::new("127.0.0.1", 7002).unwrap();
        let root = "/var/lib/mycelium/artifacts";
        let (sa, sb) = (default_stage_dir(Some(root), &a), default_stage_dir(Some(root), &b));
        assert_ne!(sa, sb, "two stems on one placement root share a stage");
        assert!(sa.starts_with(root) && sb.starts_with(root), "each stage stays under the placement root: {sa:?} {sb:?}");
        assert_ne!(default_stage_dir(None, &a), default_stage_dir(None, &b));
    }

    /// Review finding 3: `[hosts].call_deadline_ms` reaches the host the stem builds; absent, the
    /// host's default stands. Planted: with the wiring removed the first assertion fails.
    #[test]
    fn hosts_call_deadline_ms_reaches_the_stems_wasm_host() {
        let mut h = mycelium::HostsDecl::default();
        h.call_deadline_ms = Some(250);
        assert_eq!(wasm_host_for(&h).unwrap().call_deadline(), Some(Duration::from_millis(250)));
        let mut fuelled = mycelium::HostsDecl::default();
        fuelled.call_deadline_ms = Some(250);
        fuelled.fuel_per_call = Some(10);
        let host = wasm_host_for(&fuelled).unwrap();
        assert!(host.is_metered());
        assert_eq!(host.call_deadline(), Some(Duration::from_millis(250)));
        assert_eq!(wasm_host_for(&mycelium::HostsDecl::default()).unwrap().call_deadline(), Some(crate::host::DEFAULT_CALL_DEADLINE));
    }

    /// SR3: `[hosts].memory_limit_bytes` reaches the host the stem builds — the cap the WASM runtime limits each
    /// install by and the provisioner elects against; absent, the host's 256 MiB stands.
    #[test]
    fn hosts_memory_limit_bytes_reaches_the_stems_wasm_host() {
        let mut h = mycelium::HostsDecl::default();
        h.memory_limit_bytes = Some(32 << 20);
        assert_eq!(wasm_host_for(&h).unwrap().memory_cap(), 32 << 20);
        assert_eq!(wasm_host_for(&mycelium::HostsDecl::default()).unwrap().memory_cap(), crate::host::DEFAULT_MEMORY_LIMIT_BYTES as u64);
    }


    /// A catalogue line can gossip ahead of its bytes: no holder answering is not a failed stage
    /// and must not push the next attempt out; a real failure backs off, the wait doubling per
    /// consecutive failure up to 64 ticks, counted from the failure. Seen failing first: a
    /// `NoHolder` outcome was counted and the id skipped on the next tick.
    #[test]
    fn a_missing_holder_is_not_a_failed_stage_and_a_failure_backs_off_from_the_failure() {
        use crate::http_source::StageOutcome::*;
        let id = crate::artifact::ArtifactId::of(b"named before its bytes arrive");
        let mut b = StageBackoff::default();

        // No holder yet: retried on the very next tick, however long it lasts.
        for t in 0..10 {
            assert!(b.due(&id, t), "tick {t}: a missing holder must not delay the next attempt");
            b.record(id, NoHolder, t);
        }
        // A failure at tick 11 waits two ticks from 11, not to the next multiple of two.
        b.record(id, Failed, 11);
        assert!(!b.due(&id, 12));
        assert!(b.due(&id, 13), "the first failure waits 2 ticks from the failure");
        b.record(id, Failed, 13);
        assert!(!b.due(&id, 16));
        assert!(b.due(&id, 17), "the second waits 4");
        // The wait is capped at 64 ticks.
        for t in [17u64, 100, 200, 300, 400, 500, 600] { b.record(id, Failed, t); }
        assert!(!b.due(&id, 663));
        assert!(b.due(&id, 664), "capped at 64 ticks");
        // A success clears it.
        b.record(id, Staged, 664);
        assert!(b.due(&id, 665));
    }
    use super::*;
    use crate::catalog::{InstallableEntry, Manifest, MANIFEST_FILE};
    use crate::librarian::{spawn_librarian, LibrarianConfig};
    use mycelium::PairKey;
    use mycelium::{CapFilter, Capability, NodeId};

    const ECHO_COMPONENT: &[u8] = include_bytes!("../tests/fixtures/echo_component.wasm");

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    async fn agent(port: u16, bootstrap: Option<u16>) -> Arc<GossipAgent> {
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = bootstrap.map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()]).unwrap_or_default();
        cfg.health_check_interval_secs = 2;
        let a = Arc::new(GossipAgent::new(id, cfg));
        a.start().await.expect("agent start");
        a
    }

    async fn wait_until(secs: u64, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        while std::time::Instant::now() < deadline {
            if cond() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        cond()
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!("mycelium-stem-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Rows L and M at the stem: a misconfigured `[activation.confine.egress]` refuses the start by name — an
    /// `env` passing a binding's `value_env` variable, a credential the node has no binding for, a host the
    /// node's allow-list denies — while a proxy that cannot *start* is not a start refusal but its activation's
    /// (`Confinement::Refused`, naming it). A running stem replaces an activation's list live
    /// (`set_activation_egress_hosts`, `reload_egress_hosts` — `mycelium-stem`'s `SIGHUP`), a bad list leaving the
    /// old one in force. Seen failing first with the `env` check removed: the stem started.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_misconfigured_activation_egress_refuses_the_start_and_a_reload_applies_hosts() {
        let units_with = |name: &str, confine: &str, egress: Option<&str>| {
            NodeCapabilityConfig::from_toml_str(&format!(
                "[hosts]\nkinds=[\"blob\"]\naccept_unsigned=true\nplacement_root=\"{}\"\n\
                 [[activation]]\nns=\"data\"\nname=\"{name}\"\ncommand=[\"true\"]\n[activation.confine]\n{confine}{}",
                scratch("egress-units").display(),
                egress.map(|e| format!("[activation.confine.egress]\n{e}")).unwrap_or_default()
            ))
            .unwrap()
        };
        let units = |egress: &str| units_with("pack", "", Some(egress));
        let mut cfg = mycelium::GossipConfig::default();
        cfg.egress = { let mut egress = mycelium::EgressPolicy::default(); egress.allow_hosts = vec!["127.0.0.1".into(), "api.example.com".into()]; egress };
        cfg.egress_credentials = vec![{
            let mut binding = mycelium::CredentialBinding::new("model", "api.example.com", mycelium::CredentialForm::Bearer);
            binding.value_env = Some("MYCELIUM_TEST_EGRESS_VALUE_ENV_7F".into());
            binding
        }];
        let unstarted = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), cfg);
        let e = start_egress_proxies(&unstarted, &units_with("pack", "env = [\"MYCELIUM_TEST_EGRESS_VALUE_ENV_7F\"]\n", None)).unwrap_err().to_string();
        assert!(e.contains("data/pack") && e.contains("env passes a variable") && !e.contains("MYCELIUM_TEST_EGRESS_VALUE_ENV_7F"), "{e}");
        let e = start_egress_proxies(&unstarted, &units("credentials = [\"model\"]\n")).unwrap_err().to_string();
        assert!(e.contains("data/pack") && e.contains("`model`"), "a credential with no gate to attach it (unstarted, or no gateway build): {e}");
        let e = start_egress_proxies(&unstarted, &units("hosts = [\"https://other.example\"]\n")).unwrap_err().to_string();
        assert!(e.contains("data/pack") && e.contains("allow-list does not permit other.example"), "{e}");

        // A proxy that cannot start: its activation's refusal, not the stem's.
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let map = start_egress_proxies_on(&unstarted, &units("hosts = [\"https://api.example.com\"]\n"), taken.local_addr().unwrap()).expect("not a start refusal");
        assert!(matches!(map.get(&0), Some(Err(why)) if why.contains("data/pack") && why.contains("could not start")), "{map:?}");
        drop(taken);

        // A running stem: the list replaced live, a bad one refused with the old one standing.
        let a = agent(alloc_port(), None).await;
        let stem = Stem::start(Arc::clone(&a), &units("hosts = [\"http://127.0.0.1:9\"]\n"), StemOptions::default()).expect("starts");
        let proxy = stem.activation_egress("data", "pack").expect("a running proxy");
        assert_eq!(proxy.hosts(), ["http://127.0.0.1:9"]);
        let reloaded = stem.reload_egress_hosts(&units("hosts = [\"http://127.0.0.1:9\", \"https://api.example.com\"]\n"));
        assert!(matches!(reloaded.as_slice(), [(at, Ok(h))] if at == "data/pack" && h.len() == 2), "{reloaded:?}");
        assert_eq!(stem.activation_egress("data", "pack").unwrap().port(), proxy.port(), "the same proxy");
        let e = stem.set_activation_egress_hosts("data", "pack", &["https://*.example.com".into()]).unwrap_err().to_string();
        assert!(e.contains("wildcard"), "{e}");
        assert_eq!(proxy.hosts().len(), 2, "the old list stands");
        assert!(stem.set_activation_egress_hosts("data", "other", &[]).is_err(), "no such activation");
        assert!(matches!(stem.activation_confinement().as_slice(), [(at, _)] if at == "data/pack"));

        // #644's review, finding 2: a reload whose file no longer names the activation's egress table — table
        // removed, or the activation renamed — narrows the running proxy to nothing, by name. Seen failing
        // first: the old list stayed live and the reload said nothing about it.
        let reloaded = stem.reload_egress_hosts(&units_with("pack", "", None));
        assert!(matches!(reloaded.as_slice(), [(at, Ok(h))] if at == "data/pack" && h.is_empty()), "{reloaded:?}");
        assert!(proxy.hosts().is_empty(), "the removed table's list is gone: {:?}", proxy.hosts());
        proxy.set_hosts(&["http://127.0.0.1:9".into()]).unwrap();
        let reloaded = stem.reload_egress_hosts(&units_with("renamed", "", Some("hosts = [\"http://127.0.0.1:9\"]\n")));
        assert!(reloaded.iter().any(|(at, r)| at == "data/pack" && r.as_ref().is_ok_and(|h| h.is_empty())), "{reloaded:?}");
        assert!(proxy.hosts().is_empty(), "a renamed activation's old proxy is narrowed");
        // #646's review, round 2: a table named for an activation that started without a proxy is refused by name
        // (a table added later needs a restart).
        assert!(
            reloaded.iter().any(|(at, r)| at == "data/renamed" && r.as_ref().is_err_and(|e| e.to_string().contains("needs a restart"))),
            "{reloaded:?}"
        );
        stem.stop().await;
        a.shutdown().await;
    }

    /// #644's review, finding 3: no binding's value reaches a confined command another way — a `value_file`
    /// the command could read (under a `read` path, under the placement root, or the system set), or an
    /// `env` entry whose *value* is a binding's value under another name. Each refuses the start by name,
    /// for every confined activation (not only one granted the binding). Seen failing first: both started.
    #[cfg(any(feature = "gateway", feature = "llm"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_credential_reaches_a_confined_command_another_way() {
        const VALUE: &str = "sk-act-egress-value-file-7f";
        let dir = scratch("secret-dir");
        let placement = scratch("secret-placement");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&placement).unwrap();
        let file = dir.join("key");
        std::fs::write(&file, VALUE).unwrap();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = alloc_port();
        cfg.egress_credentials = vec![{
            let mut binding = mycelium::CredentialBinding::new("model", "api.example.com", mycelium::CredentialForm::Bearer);
            binding.value_file = Some(file.clone());
            binding
        }];
        let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
        a.start().await.expect("starts");
        let units = |placement: &std::path::Path, confine: &str| {
            NodeCapabilityConfig::from_toml_str(&format!(
                "[hosts]\nkinds=[\"blob\"]\naccept_unsigned=true\nplacement_root=\"{}\"\n\
                 [[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"true\"]\n[activation.confine]\n{confine}",
                placement.display()
            ))
            .unwrap()
        };
        let e = check_confined_secrets(&a, &units(&placement, &format!("read = [\"{}\"]\n", dir.display()))).unwrap_err().to_string();
        assert!(e.contains("data/pack") && e.contains("`model`") && e.contains("value_file") && !e.contains(&file.display().to_string()), "{e}");
        let e = check_confined_secrets(&a, &units(&dir, "")).unwrap_err().to_string();
        assert!(e.contains("value_file"), "under the placement root: {e}");
        check_confined_secrets(&a, &units(&placement, "")).expect("out of reach: fine");
        // SAFETY: as `a_served_skill_reads_its_key_from_the_environment` — test code, a unique variable, written once.
        #[allow(unsafe_code)]
        unsafe { std::env::set_var("MYCELIUM_TEST_SAME_VALUE_7F", VALUE); }
        let e = check_confined_secrets(&a, &units(&placement, "env = [\"MYCELIUM_TEST_SAME_VALUE_7F\"]\n")).unwrap_err().to_string();
        assert!(e.contains("holds an [[egress_credentials]] binding's value") && !e.contains(VALUE), "{e}");
        // #644's round-2 review, N7: a value inside a longer string, and a value file with a second hard link
        // (its other name may sit in a readable directory), each refuse the start while any activation is
        // confined. Seen failing first: both started.
        // SAFETY: as above — test code, a unique variable, written once.
        #[allow(unsafe_code)]
        unsafe { std::env::set_var("MYCELIUM_TEST_HOLDS_VALUE_7F", format!("prefix-{VALUE}-suffix")); }
        let e = check_confined_secrets(&a, &units(&placement, "env = [\"MYCELIUM_TEST_HOLDS_VALUE_7F\"]\n")).unwrap_err().to_string();
        assert!(e.contains("holds an [[egress_credentials]] binding's value") && !e.contains(VALUE), "{e}");
        let other = scratch("secret-link");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::hard_link(&file, other.join("alias")).unwrap();
        let e = check_confined_secrets(&a, &units(&placement, "")).unwrap_err().to_string();
        assert!(e.contains("`model`") && e.contains("hard link"), "{e}");
        std::fs::remove_file(other.join("alias")).unwrap();
        check_confined_secrets(&a, &units(&placement, "")).expect("one link again: fine");
        // Stem::start runs the same check.
        let e = Stem::start(Arc::clone(&a), &units(&placement, &format!("read = [\"{}\"]\n", dir.display())), StemOptions::default()).err().expect("refused").to_string();
        assert!(e.contains("value_file"), "{e}");
        a.shutdown().await;
    }

    /// #644's round-3 review, finding 1: a `value_file` that is a symlink is judged by the file it points to — one
    /// with a second hard link refuses the start like a hard-linked file named directly. Seen failing first: the
    /// link's own count (1) was read, and the start went through.
    #[test]
    fn a_symlinked_value_file_is_judged_by_the_file_it_names() {
        let dir = scratch("symlinked-value");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("secret");
        std::fs::write(&target, "sk-symlinked-7f").unwrap();
        std::fs::hard_link(&target, dir.join("second-name")).unwrap();
        let link = dir.join("value-file");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.egress_credentials = vec![{
            let mut binding = mycelium::CredentialBinding::new("model", "api.example.com", mycelium::CredentialForm::Bearer);
            binding.value_file = Some(link.clone());
            binding
        }];
        let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), cfg);
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "[hosts]\nkinds=[\"blob\"]\naccept_unsigned=true\nplacement_root=\"{}\"\n[[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"true\"]\n[activation.confine]\n",
            scratch("symlinked-placement").display()
        ))
        .unwrap();
        let e = check_confined_secrets(&a, &units).unwrap_err().to_string();
        assert!(e.contains("`model`") && e.contains("hard link"), "{e}");
        std::fs::remove_file(dir.join("second-name")).unwrap();
        check_confined_secrets(&a, &units).expect("one name again: fine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// R1's runtime half: a node started from a unit file declares what the file says — the
    /// advertisement, the requirement and the group are visible on a second node — and the
    /// declarations evaporate when the stem is dropped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stem_declares_from_its_file_and_a_peer_sees_it() {
        let a = agent(alloc_port(), None).await;
        let b = agent(alloc_port(), Some(a.node_id().to_socket_addr().port())).await;
        let units = NodeCapabilityConfig::from_toml_str(
            "principal=\"planner\"\n\
             [[capability]]\nns=\"plan\"\nname=\"route\"\nttl_secs=30\n[capability.attrs]\nregion=\"north\"\n\
             [[requirement]]\nns=\"llm\"\nname=\"inference\"\n\
             [[group]]\nname=\"routers\"\n[group.filter]\nns=\"plan\"\nname=\"route\"\n[[group.provides]]\nns=\"plan\"\nname=\"routing\"\n",
        )
        .unwrap();
        let stem = Stem::start(Arc::clone(&a), &units, StemOptions::default()).unwrap();
        assert_eq!(stem.hosted_count(), 0, "no [hosts] table, no provisioner");

        let seen = wait_until(30, || {
            !b.capabilities().resolve(&CapFilter::new("plan", "route")).is_empty()
                && b.kv().get(&format!("req/{}/llm/inference", a.node_id().as_str())).is_some()
                && b.kv().get("cap-group/routers").is_some()
        })
        .await;
        assert!(seen, "the peer sees the advertisement, the requirement and the group");
        let cap = b.capabilities().resolve(&CapFilter::new("plan", "route")).remove(0).1;
        assert_eq!(cap.attributes.get("region"), Some(&mycelium::CapValue::Text("north".into())));

        drop(stem);
        let gone = wait_until(30, || b.capabilities().resolve(&CapFilter::new("plan", "route")).is_empty()).await;
        assert!(gone, "declarations evaporate with the stem");
        a.shutdown().await;
        b.shutdown().await;
    }

    /// Adopter-surface Y2: a stem refuses a `[[schedule]]` by name — the work is the embedding application's — and
    /// before it has declared anything.
    #[tokio::test]
    async fn a_schedule_is_refused_by_a_stem_before_anything_is_declared() {
        let units = NodeCapabilityConfig::from_toml_str(
            "[[capability]]\nns=\"ledger\"\nname=\"closer\"\n[[schedule]]\nid=\"close\"\nperiod_secs=60\n[schedule.holders]\nns=\"ledger\"\nname=\"closer\"\n",
        ).unwrap();
        let node = agent(alloc_port(), None).await;
        // Any write under the unit's capability — an advertisement, or the tombstone a refused start would leave —
        // moves this watch: the refusal must come before anything is declared, not be cleaned up after.
        let watch = node.kv().subscribe_prefix(format!("cap/{}/ledger/", node.node_id()));
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&scratch("sched"))) {
            Ok(stem) => { stem.stop().await; panic!("a stem must refuse [[schedule]]") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("[[schedule]]") && err.contains("run_schedule"), "{err}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!watch.has_changed().unwrap_or(true), "nothing was written under the unit's capability, not even a tombstone");
        assert!(node.capabilities().resolve(&CapFilter::new("ledger", "closer")).is_empty(), "nothing was advertised");
        node.shutdown().await;
    }

    /// **R21, two editions (ER10):** a stem whose unit requires one capability under two schemas refuses to start, by
    /// name, before it declares anything — a node publishes one requirement record per name, so the fleet snapshot and
    /// the diagnosis saw one edition and left the other's gap out. Seen failing first: the stem started and declared
    /// both.
    #[tokio::test]
    async fn two_editions_of_one_requirement_are_refused_by_a_stem() {
        let units = NodeCapabilityConfig::from_toml_str(concat!(
            "[[requirement]]\nns=\"library\"\nname=\"hours\"\nschema_id=\"v1\"\n",
            "[[requirement]]\nns=\"library\"\nname=\"hours\"\nschema_id=\"v2\"\n",
        )).unwrap();
        let node = agent(alloc_port(), None).await;
        let watch = node.kv().subscribe_prefix(format!("req/{}/library/", node.node_id()));
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&scratch("editions"))) {
            Ok(stem) => { stem.stop().await; panic!("a stem must refuse two editions of one requirement") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("library/hours") && err.contains("different filter"), "{err}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!watch.has_changed().unwrap_or(true), "nothing was declared");
        node.shutdown().await;
    }

    /// Bucket C (beside R21): **a stem whose unit declares two `[[serve]]` sections of one name with different settings
    /// refuses to start, by name, before it declares anything** — the skill would serve with the newer section's
    /// `max_tokens` and `temperature` for both. Seen failing first: the stem started (without `llm`, it then refused
    /// `[[serve]]` as a whole, with another sentence).
    #[tokio::test]
    async fn two_serve_sections_of_one_name_with_different_settings_are_refused_by_a_stem() {
        let serve = |max_tokens: u32| format!(
            "[[serve]]\nname=\"chat\"\nendpoint=\"http://127.0.0.1:1/v1\"\nmodel=\"m\"\nmax_tokens={max_tokens}\n");
        let units = NodeCapabilityConfig::from_toml_str(&format!("[[capability]]\nns=\"text\"\nname=\"echo\"\n{}{}", serve(256), serve(1024))).unwrap();
        let node = agent(alloc_port(), None).await;
        let watch = node.kv().subscribe_prefix(format!("cap/{}/", node.node_id()));
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&scratch("serve-settings"))) {
            Ok(stem) => { stem.stop().await; panic!("a stem must refuse two settings of one [[serve]] name") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("llm/chat") && err.contains("different settings"), "{err}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!watch.has_changed().unwrap_or(true), "nothing was declared");
        node.shutdown().await;
    }

    #[test]
    fn presence_without_hosts_is_refused_and_a_bad_publisher_key_is_named() {
        assert!(parse_publisher("trusted_publishers", "pair:zz").unwrap_err().0.contains("64 hex"));
        assert!(parse_publisher("trusted_publishers", "rsa:aa").unwrap_err().0.contains("pair:<64 hex>"));
        let ok = parse_publisher("trusted_publishers", &format!("pair:{}", "ab".repeat(32))).unwrap();
        assert_eq!(ok, mycelium::sig::KeyId::from_bytes([0xab; 32]));
    }

    /// R2: the stem fleet. Three identical stem nodes from one unit file, a librarian holding
    /// one artifact, a presence floor of two. The fleet converges to two providers of a
    /// capability nobody deployed; kill one host and the third stem brings it back; and the
    /// offline check over the same files agrees with what the fleet did — the first
    /// declared-versus-observed comparison, run locally with no consumer.
    /// A library of blobs with a librarian on `seed`, and a unit file over it: (seed, lib dir,
    /// units text prefix) — shared by the two activation tests.
    async fn blob_library(tag: &str, blobs: &[(&str, &[u8])]) -> (Arc<GossipAgent>, std::path::PathBuf, String, Vec<crate::artifact::ArtifactId>) {
        let lib_dir = scratch(tag);
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(9);
        let mut entries = Vec::new();
        let mut ids = Vec::new();
        for (name, bytes) in blobs {
            let id = lib.store(bytes).unwrap();
            ids.push(id);
            entries.push(
                InstallableEntry::new(Capability::new("data", *name), id)
                    .with_kind(crate::artifact::ArtifactKind::Blob)
                    .with_cost(bytes.len() as u64, 1)
                    .signed_for_test(&key),
            );
        }
        Manifest::from_entries(entries).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let seed = agent(alloc_port(), None).await;
        let _librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        std::mem::forget(_librarian);
        let publisher_hex: String = key.id().to_string();
        let place = lib_dir.join("placed");
        let head = format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\nplacement_root=\"{}\"\n",
            place.display()
        );
        (seed, lib_dir, head, ids)
    }

    fn stem_opts(lib_dir: &std::path::Path) -> StemOptions {
        StemOptions {
            source: StemSource::Library(lib_dir.to_path_buf()),
            tick: Duration::from_millis(300),
            self_elect_p: 1.0,
            declare_interval: Duration::from_secs(2),
            reprobe_every: Duration::from_millis(500),
            trace: None,
            stage_dir: None,
            max_stage_bytes: crate::DEFAULT_MAX_STAGE_BYTES,
            max_stage_total_bytes: crate::DEFAULT_MAX_STAGE_TOTAL_BYTES,
            least_pull_bytes_per_sec: crate::DEFAULT_LEAST_PULL_BYTES_PER_SEC,
        }
    }

    /// #738's review, finding 7: a mesh-sourced stem staged every catalogue entry, whatever its kind,
    /// and then re-served it as a cache holder, so a blob-only stem pulled and offered WASM components it
    /// can never run. Staging now follows the declared kinds. Seen failing first: the component's bytes
    /// were in the blob-only stem's stage.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mesh_stem_stages_only_the_kinds_it_declares() {
        let lib_dir = scratch("kinds-stage-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(12);
        let blob = lib.store(b"a data pack to stage").unwrap();
        let component = lib.store(ECHO_COMPONENT).unwrap();
        Manifest::from_entries(vec![
            InstallableEntry::new(Capability::new("data", "pack"), blob)
                .with_kind(crate::artifact::ArtifactKind::Blob)
                .with_cost(20, 1)
                .signed_for_test(&key),
            InstallableEntry::new(Capability::new("route", "optimize"), component)
                .with_cost(ECHO_COMPONENT.len() as u64, 1)
                .signed_for_test(&key),
        ])
        .save(&lib_dir.join(MANIFEST_FILE))
        .unwrap();
        let seed = agent(alloc_port(), None).await;
        let _librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        let publisher_hex: String = key.id().to_string();
        let stage_dir = scratch("kinds-stage");
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\nplacement_root=\"{}\"\n\
             [[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n",
            scratch("kinds-stage-placed").display()
        ))
        .unwrap();
        let opts = StemOptions {
            source: StemSource::Mesh { timeout: Duration::from_secs(5) },
            stage_dir: Some(stage_dir.clone()),
            ..stem_opts(&lib_dir)
        };
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        assert!(wait_until(60, || stem.hosted_count() == 1).await, "the blob is pulled over the mesh and hosted");
        // A few more ticks: every entry the stem would stage has had its turn.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let staged = FsLibrarySource::open(&stage_dir).unwrap().list().unwrap();
        assert!(staged.contains(&blob), "the declared kind is staged: {staged:?}");
        assert!(!staged.contains(&component), "a kind this stem cannot run is not staged: {staged:?}");
        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// Trusted lines whose holder never answers hold up neither the rounds nor another line's pull: the operator's pack installs while
    /// they are asked for again and again. One after another, as staging once ran inside the round, the thirty would take a minute.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn silent_holders_hold_up_no_install() {
        let lib_dir = scratch("silent-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(12);
        let mk = |name: String, id, size| InstallableEntry::new(Capability::new("data", name), id).with_kind(crate::artifact::ArtifactKind::Blob).with_cost(size, 1).signed_for_test(&key);
        let silent: Vec<_> = (0..30u8).map(|i| mk(format!("silent{i}"), crate::ArtifactId::of(&[i]), 1)).collect();
        Manifest::from_entries(silent.clone()).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let seed = agent(alloc_port(), None).await;
        let port = seed.node_id().to_socket_addr().port();
        // Announces the lines, and says it holds artifacts, and answers for none: nothing serves on this member.
        let member = agent(alloc_port(), Some(port)).await;
        let _cap = member.capabilities().advertise_capability(Capability::new(LIBRARIAN_NS, LIBRARIAN_NAME), Duration::from_secs(5));
        silent.iter().for_each(|e| assert!(crate::catalog::publish_installable(&member.kv(), e)));
        let node = agent(alloc_port(), Some(port)).await;
        assert!(wait_until(20, || InstallableCatalog::from_kv(&node.kv()).entries().len() == 30
            && !node.capabilities().resolve(&CapFilter::new(LIBRARIAN_NS, LIBRARIAN_NAME)).is_empty()).await);
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{0}\"]\npublisher_namespaces={{\"pair:{0}\"=[\"data\"]}}\nplacement_root=\"{1}\"\n[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n",
            key.id(), scratch("silent-placed").display())).unwrap();
        let opts = StemOptions { source: StemSource::Mesh { timeout: Duration::from_secs(2) }, stage_dir: Some(scratch("silent-stage")), ..stem_opts(&lib_dir) };
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        // Now the library, and in it the operator's pack beside the thirty.
        let pack = mk("pack".into(), lib.store(b"the operator's pack").unwrap(), 19);
        let mut lines = silent;
        lines.push(pack);
        Manifest::from_entries(lines).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let _librarian = spawn_librarian(Arc::clone(&seed), Arc::clone(&lib) as Arc<_>, LibrarianConfig {
            manifest_path: lib_dir.join(MANIFEST_FILE), publisher: key.id(), sync_interval: Duration::from_millis(200), manifest_source: None });
        assert!(wait_until(30, || stem.hosted_count() == 1).await, "the pack waited for the silent ones");
        stem.stop().await;
        node.shutdown().await;
        member.shutdown().await;
        seed.shutdown().await;
    }

    /// A member with no key says that it holds the trusted artifacts. It answers their size truly, and then a byte at a time, or wrong bytes.
    /// It holds up neither the operator's pack nor the artifacts themselves, which the library has.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_holder_that_drips_or_lies_holds_up_no_install() {
        use crate::mesh_source::{ARTIFACT_RANGE_KIND, ARTIFACT_SIZE_KIND};
        for drips in [true, false] {
            let lib_dir = scratch("liar-lib");
            let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
            let key = PairKey::for_demo(12);
            let mk = |name: String, id, size| InstallableEntry::new(Capability::new("data", name), id).with_kind(crate::artifact::ArtifactKind::Blob).with_cost(size, 1).signed_for_test(&key);
            let mut lines: Vec<_> = (0..4u8).map(|i| mk(format!("d{i}"), lib.store(&[i; 4000]).unwrap(), 4000)).collect();
            Manifest::from_entries(lines.clone()).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
            let seed = agent(alloc_port(), None).await;
            let port = seed.node_id().to_socket_addr().port();
            let member = agent(alloc_port(), Some(port)).await;
            let _cap = member.capabilities().advertise_capability(Capability::new(LIBRARIAN_NS, LIBRARIAN_NAME), Duration::from_secs(5));
            let (mut sizes, mut ranges) = (member.service().rpc_rx(ARTIFACT_SIZE_KIND), member.service().rpc_rx(ARTIFACT_RANGE_KIND));
            let m = Arc::clone(&member);
            let says = AbortOnDrop::new(tokio::spawn(async move { while let Some(q) = sizes.recv().await { m.service().rpc_respond(&q, 4000u64.to_be_bytes().to_vec()); } }));
            let m = Arc::clone(&member);
            let asked = Arc::new(AtomicUsize::new(0));
            let asks = Arc::clone(&asked);
            let gives = AbortOnDrop::new(tokio::spawn(async move {
                while let Some(q) = ranges.recv().await {
                    asks.fetch_add(1, Ordering::Relaxed);
                    let m = Arc::clone(&m);
                    tokio::spawn(async move {
                        if drips { tokio::time::sleep(Duration::from_secs(2)).await; }
                        m.service().rpc_respond(&q, vec![9u8; if drips { 1 } else { 4000 }]);
                    });
                }
            }));
            lines.iter().for_each(|e| assert!(crate::catalog::publish_installable(&member.kv(), e)));
            let node = agent(alloc_port(), Some(port)).await;
            assert!(wait_until(20, || InstallableCatalog::from_kv(&node.kv()).entries().len() == 4
                && !node.capabilities().resolve(&CapFilter::new(LIBRARIAN_NS, LIBRARIAN_NAME)).is_empty()).await);
            let units = NodeCapabilityConfig::from_toml_str(&format!(
                "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{0}\"]\npublisher_namespaces={{\"pair:{0}\"=[\"data\"]}}\nplacement_root=\"{1}\"\n[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n",
                key.id(), scratch("liar-placed").display())).unwrap();
            let stage = scratch("liar-stage");
            let stem = Stem::start(Arc::clone(&node), &units, StemOptions { source: StemSource::Mesh { timeout: Duration::from_secs(5) }, stage_dir: Some(stage.clone()), ..stem_opts(&lib_dir) }).unwrap();
            // The library comes when the liar has been asked for all four, and so has all four places.
            assert!(wait_until(20, || asked.load(Ordering::Relaxed) >= 4).await);
            lines.push(mk("pack".into(), lib.store(b"the operator's pack").unwrap(), 19));
            Manifest::from_entries(lines).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
            let librarian = spawn_librarian(Arc::clone(&seed), Arc::clone(&lib) as Arc<_>, LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE), publisher: key.id(), sync_interval: Duration::from_millis(200), manifest_source: None });
            // Less than the 30 seconds after which a pull is given up anyway.
            assert!(wait_until(20, || stem.hosted_count() == 1).await, "drips {drips}: the pack waited for the liar");
            let held = || FsLibrarySource::open(&stage).unwrap().list().unwrap().len();
            assert!(wait_until(60, || held() == 5).await, "drips {drips}: {} of 5 staged", held());
            stem.stop().await;
            drop((says, gives, librarian));
            node.shutdown().await;
            member.shutdown().await;
            seed.shutdown().await;
        }
    }

    /// A staged file goes to make room only when no line has named it for the time given, counted from when the catalogue was heard.
    #[tokio::test]
    async fn a_file_a_line_named_a_moment_ago_does_not_make_room() {
        struct Store;
        #[async_trait::async_trait]
        impl crate::http_source::BlobFetcher for Store {
            async fn fetch_remote(&self, _id: &crate::ArtifactId) -> Result<Option<bytes::Bytes>, String> { Ok(None) }
        }
        #[async_trait::async_trait]
        impl crate::http_source::RangedBlobFetcher for Store {
            async fn size(&self, _id: &crate::ArtifactId) -> Result<Option<u64>, String> { Ok(Some(6)) }
            async fn fetch_range(&self, id: &crate::ArtifactId, _o: u64, _l: u64) -> Result<Option<bytes::Bytes>, String> {
                Ok([&b"first "[..], b"second"].into_iter().find(|b| crate::ArtifactId::of(b) == *id).map(bytes::Bytes::from_static))
            }
        }
        let [first, second] = [&b"first "[..], b"second"].map(crate::ArtifactId::of);
        let dir = scratch("unwanted");
        let mut left = Vec::new();
        // An hour, and no time at all.
        for wait in [Duration::from_secs(3_600), Duration::ZERO] {
            let stage = Arc::new(DiskStagedSource::open(Arc::new(Store), &dir).unwrap().with_max_total_bytes(10));
            let (tx, rx) = tokio::sync::watch::channel(Vec::new());
            let _run = AbortOnDrop::new(tokio::spawn(run_staging(Arc::clone(&stage), rx, wait)));
            for round in 0..40u32 {
                // The first run stages the first file; then the line of the other artifact comes.
                let line = if left.is_empty() && round < 10 { first } else { second };
                tx.send_replace(vec![(line, 6, true)]);
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            left.push(stage.stage().list().unwrap());
        }
        assert_eq!(left, [vec![first], vec![second]]);

        // After a restart the catalogue is silent for longer than the wait. The time counts from its first word.
        let wait = Duration::from_secs(1);
        let stage = Arc::new(DiskStagedSource::open(Arc::new(Store), &dir).unwrap().with_max_total_bytes(10));
        let (tx, rx) = tokio::sync::watch::channel(Vec::new());
        let _run = AbortOnDrop::new(tokio::spawn(run_staging(Arc::clone(&stage), rx, wait)));
        for _ in 0..75 {
            tx.send_replace(Vec::new());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let heard = std::time::Instant::now();
        while stage.stage().list().unwrap() != [first] {
            tx.send_replace(vec![(first, 6, true)]);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(heard.elapsed() < Duration::from_secs(60), "the room is made in the end");
            assert!(heard.elapsed() >= wait || stage.stage().list().unwrap() == [second], "removed {:?} after the first word", heard.elapsed());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #736's review, defect A: `[hosts].kinds` is what this stem may run, and nothing else. A stem
    /// declaring only `blob` still registered the WASM-component runtime (`Provisioner::new` adds it, and
    /// a fuel policy re-added it), so it installed and ran a third-party component that `wire-check` and
    /// the unit-file reference say it cannot host. Now the declared kinds are the registered runtimes
    /// exactly, and the refusal is recorded by name (`prov.eligible` → `kind_not_declared`). Seen failing
    /// first: the component installed beside the blob and no such record was made.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blob_only_stem_never_installs_a_wasm_component() {
        let lib_dir = scratch("kinds-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(11);
        let blob = lib.store(b"a data pack").unwrap();
        let component = lib.store(ECHO_COMPONENT).unwrap();
        Manifest::from_entries(vec![
            InstallableEntry::new(Capability::new("data", "pack"), blob)
                .with_kind(crate::artifact::ArtifactKind::Blob)
                .with_cost(11, 1)
                .signed_for_test(&key),
            InstallableEntry::new(Capability::new("route", "optimize"), component)
                .with_cost(ECHO_COMPONENT.len() as u64, 1)
                .signed_for_test(&key),
        ])
        .save(&lib_dir.join(MANIFEST_FILE))
        .unwrap();
        let seed = agent(alloc_port(), None).await;
        let _librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        let publisher_hex: String = key.id().to_string();
        // `fuel_per_call` too: the fuel policy used to re-register the WASM runtime it meters.
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\n\
             fuel_per_call=100000000\nplacement_root=\"{}\"\n\
             [[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n\
             [[presence]]\nns=\"route\"\nname=\"optimize\"\nmin_providers=1\n",
            lib_dir.join("placed").display()
        ))
        .unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let opts = StemOptions { trace: Some(Arc::clone(&sink)), ..stem_opts(&lib_dir) };
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        let refused = || {
            sink.snapshot().iter().any(|r| {
                r.rule == "prov.eligible" && r.reason == "kind_not_declared" && r.target.as_deref() == Some("route/optimize")
            })
        };
        assert!(wait_until(30, || stem.hosted_count() >= 1 && refused()).await,
            "the blob is hosted and the component refused by name (hosted={})", stem.hosted_count());
        // A few more rounds: the component is never installed, and this node never provides it.
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(stem.hosted_count(), 1, "only the blob");
        let optimize = CapFilter::new("route", "optimize");
        assert!(!node.capabilities().resolve(&optimize).iter().any(|(n, _)| n == node.node_id()));
        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// SR5: **a stem reads `[hosts].publisher_namespaces` and its provisioner refuses a line outside the binding.** One
    /// key, bound to `data`, signs two blob lines, `data/pack` and `other/pack`, each with a presence floor: the stem
    /// hosts `data/pack` and refuses `other/pack` by name (`prov.presence_floor` → `namespace_not_bound`), and never
    /// provides it. Seen failing first with the stem's `bind_publishers` call planted out (both were hosted).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stem_binds_its_publishers_from_the_unit_file() {
        let lib_dir = scratch("sr5-bound-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(15);
        let (pack, other) = (lib.store(b"a data pack").unwrap(), lib.store(b"another pack").unwrap());
        let line = |ns: &str, id, size| InstallableEntry::new(Capability::new(ns, "pack"), id)
            .with_kind(crate::artifact::ArtifactKind::Blob).with_cost(size, 1).signed_for_test(&key);
        Manifest::from_entries(vec![line("data", pack, 11), line("other", other, 12)]).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let seed = agent(alloc_port(), None).await;
        let _librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        let publisher_hex: String = key.id().to_string();
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\nplacement_root=\"{}\"\n\
             [hosts.publisher_namespaces]\n\"pair:{publisher_hex}\" = [\"data\"]\n\
             [[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n\
             [[presence]]\nns=\"other\"\nname=\"pack\"\nmin_providers=1\n",
            lib_dir.join("placed").display()
        ))
        .unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let opts = StemOptions { trace: Some(Arc::clone(&sink)), ..stem_opts(&lib_dir) };
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        let refused = || {
            sink.snapshot().iter().any(|r| {
                r.rule == "prov.presence_floor" && r.reason == "namespace_not_bound" && r.target.as_deref() == Some("other/pack")
            })
        };
        assert!(wait_until(30, || stem.hosted_count() >= 1 && refused()).await,
            "data/pack hosted and other/pack refused by name (hosted={})", stem.hosted_count());
        assert_eq!(stem.hosted_count(), 1, "only the bound namespace's line");
        assert!(!node.capabilities().resolve(&CapFilter::new("other", "pack")).iter().any(|(n, _)| n == node.node_id()));
        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// ER5's fixtures: a library holding `blobs`, a key that signs its catalogue lines, and a unit file whose
    /// `[hosts]` declares `kind` and keeps one provider of `units/convert` present.
    fn er5_library(tag: &str, kind: &str, blobs: &[&[u8]]) -> (std::path::PathBuf, std::path::PathBuf, PairKey, NodeCapabilityConfig) {
        let lib_dir = scratch(tag);
        let lib = FsLibrarySource::open(&lib_dir).unwrap();
        for b in blobs {
            lib.store(b).unwrap();
        }
        let key = PairKey::for_demo(14);
        let publisher_hex: String = key.id().to_string();
        let place = lib_dir.join("placed");
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"{kind}\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\nplacement_root=\"{}\"\n\
             [[presence]]\nns=\"units\"\nname=\"convert\"\nmin_providers=1\n",
            place.display()
        ))
        .unwrap();
        (lib_dir, place, key, units)
    }

    /// Publish `bytes` as this node's catalogue line for `units/convert`, of `kind`.
    fn er5_publish(node: &GossipAgent, key: &PairKey, bytes: &[u8], kind: crate::artifact::ArtifactKind) -> InstallableEntry {
        let entry = InstallableEntry::new(Capability::new("units", "convert"), crate::artifact::ArtifactId::of(bytes))
            .with_kind(kind)
            .with_cost(bytes.len() as u64, 1)
            .signed_for_test(key);
        assert!(crate::catalog::publish_installable(&node.kv(), &entry));
        entry
    }

    /// Whether this node advertises `units/convert`.
    fn er5_provides(node: &GossipAgent) -> bool {
        node.capabilities().resolve(&CapFilter::new("units", "convert")).iter().any(|(n, _)| n == node.node_id())
    }

    async fn er5_call(node: &GossipAgent, payload: &[u8]) -> Result<bytes::Bytes, mycelium::RpcError> {
        node.service()
            .rpc_call(node.node_id().clone(), crate::runtime::cap_invoke_kind("units", "convert"), payload.to_vec(), Duration::from_secs(2))
            .await
    }

    /// ER5 (R14-01, the reviewer's sequence): a stem hosts one build of `units/convert`, is stopped, its catalogue
    /// line is replaced by another build's, and a new stem starts on the same running node. One call then reaches
    /// the current build only. The first build (the echo component) writes each input under its `last-input` key
    /// before replying; the second (the unit converter) writes nothing, so the key shows whether the retired build
    /// ran. Seen failing first: the retired build's serve loop, detached by `drop(prov)`, still held its receiver
    /// and recorded the second input.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_restarted_stem_dispatches_only_to_the_current_build() {
        const CONVERT: &[u8] = include_bytes!("../tests/fixtures/unit_convert_component.wasm");
        let (lib_dir, _place, key, units) = er5_library("restart", "wasm-component", &[ECHO_COMPONENT, CONVERT]);
        let node = agent(alloc_port(), None).await;
        let echo = er5_publish(&node, &key, ECHO_COMPONENT, crate::artifact::ArtifactKind::WasmComponent);
        let first = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        assert!(wait_until(30, || first.hosted_count() == 1 && er5_provides(&node)).await, "the first build is live");
        let receipt = format!("comp/{}/units/last-input", node.node_id());
        let control = br#"{"kg":1}"#;
        assert_eq!(er5_call(&node, control).await.expect("the first build serves").as_ref(), control);
        assert_eq!(node.kv().get(&receipt).as_deref(), Some(&control[..]));

        first.stop().await;
        assert!(wait_until(30, || !er5_provides(&node)).await, "the stopped stem's advertisement is withdrawn");
        assert!(node.kv().delete(echo.kv_key().as_str()));
        er5_publish(&node, &key, CONVERT, crate::artifact::ArtifactKind::WasmComponent);
        let next = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        assert!(wait_until(30, || next.hosted_count() == 1 && er5_provides(&node)).await, "the second build is live");

        let current = br#"{"kg":2000}"#;
        let reply = er5_call(&node, current).await.expect("the current build serves");
        // Either receiver could answer first; the retired build, if it ran, has written its receipt by now.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let receipt_now = node.kv().get(&receipt);
        next.stop().await;
        node.shutdown().await;
        assert_eq!(String::from_utf8_lossy(&reply), r#"{"tonnes":2.0}"#, "the current build answers");
        assert_eq!(receipt_now.as_deref(), Some(&control[..]), "the retired build must not run the call: its receipt changed");
    }

    /// ER5 (R14-01): a stem dropped without [`Stem::stop`] stops serving what it installed — its ticker is aborted, and
    /// the provisioner it owned stops its installs as it drops. Seen failing first: the advertisement was withdrawn
    /// but the install's serve loop still answered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dropped_stem_stops_serving_its_installs() {
        let (lib_dir, _place, key, units) = er5_library("dropped", "wasm-component", &[ECHO_COMPONENT]);
        let node = agent(alloc_port(), None).await;
        er5_publish(&node, &key, ECHO_COMPONENT, crate::artifact::ArtifactKind::WasmComponent);
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        assert!(wait_until(30, || stem.hosted_count() == 1 && er5_provides(&node)).await, "live");
        assert_eq!(er5_call(&node, b"before").await.expect("serves").as_ref(), b"before");
        drop(stem);
        assert!(wait_until(30, || !er5_provides(&node)).await, "the dropped stem's advertisement is withdrawn");
        let after = er5_call(&node, b"after").await;
        node.shutdown().await;
        assert!(after.is_err(), "the dropped stem's install still serves: {after:?}");
    }

    /// ER5 (R14-01, item 2): a stop retires an install — it stops serving and keeps what it placed, so the next
    /// start reuses the file — while a withdraw uninstalls it, removing the file. A pin: the unfixed stop dropped the
    /// install without tearing it down, which kept the file too; it fails if a stop is made an uninstall.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stopped_stem_keeps_its_placed_blob_and_a_withdraw_removes_it() {
        let pack: &[u8] = b"a weekly data pack, placed once";
        let (lib_dir, place, key, units) = er5_library("blob-kept", "blob", &[pack]);
        let node = agent(alloc_port(), None).await;
        let entry = er5_publish(&node, &key, pack, crate::artifact::ArtifactKind::Blob);
        let placed = place.join(entry.artifact.to_hex());
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        assert!(wait_until(30, || stem.hosted_count() == 1 && er5_provides(&node)).await, "live");
        assert_eq!(std::fs::read(&placed).unwrap(), pack);
        stem.stop().await;
        assert!(wait_until(30, || !er5_provides(&node)).await, "the stop withdraws the advertisement");
        assert_eq!(std::fs::read(&placed).ok().as_deref(), Some(pack), "a stop keeps the placed file");

        let host = Arc::new(crate::host::WasmHost::new().unwrap());
        let source = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let mut prov = crate::provisioner::Provisioner::new(Arc::clone(&node), host, InstallableCatalog::from_kv(&node.kv()), source, 1.0).expect("provisioner");
        prov.restrict_kinds([crate::artifact::ArtifactKind::Blob]);
        prov.register_runtime(Arc::new(crate::runtime::BlobRuntime::new(&place)));
        prov.supervise(CapFilter::new("units", "convert"), 1);
        assert_eq!(prov.provision_round(), 1);
        assert!(wait_until(30, || prov.hosted_count() == 1).await, "reinstalled over the kept file");
        assert!(prov.withdraw(&entry.artifact));
        assert!(!placed.exists(), "a withdraw removes the placed file");
        drop(prov);
        node.shutdown().await;
    }

    /// ER5 PR 2 (R14-01, item 5): **a stem dropped without [`Stem::stop`] ends its re-probe, `[[serve]]` and peer-serve
    /// tasks**, as `stop` does. A mesh-sourced stem (so it re-serves its stage) with an `[[activation]]` (so it
    /// re-probes) and, under `llm`, a `[[serve]]` whose `while_live` is live, so its skill is registered; each task's
    /// abort handle is taken before the drop and the test waits for each to finish, and for the skill's advertisement to
    /// go. Seen failing first: the drop aborted only the ticker, and the three ran on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dropped_stem_stops_its_reprobe_serve_and_peer_serve_tasks() {
        let lib_dir = scratch("dropped-tasks");
        let place = lib_dir.join("placed");
        let key = PairKey::for_demo(15);
        let publisher_hex: String = key.id().to_string();
        let serve = if cfg!(feature = "llm") {
            "[[serve]]\nname=\"pack-model\"\nendpoint=\"http://127.0.0.1:9/v1\"\nmodel=\"pack\"\n[serve.while_live]\nns=\"data\"\nname=\"pack\"\n"
        } else {
            ""
        };
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"blob\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\nplacement_root=\"{}\"\n\
             [[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"true\"]\nprobe=[\"true\"]\n{serve}",
            place.display()
        ))
        .unwrap();
        let node = agent(alloc_port(), None).await;
        let opts = StemOptions {
            source: StemSource::Mesh { timeout: Duration::from_secs(1) },
            stage_dir: Some(lib_dir.join("stage")),
            ..stem_opts(&lib_dir)
        };
        // Under `llm`, the `[[serve]]` section's `while_live` is made live here, so its skill is registered and the drop
        // must retract it (review M2).
        let skill = CapFilter::new("llm", "pack-model");
        let served_here = |a: &Arc<GossipAgent>| a.capabilities().resolve(&skill).iter().any(|(n, _)| n == a.node_id());
        let _pack = cfg!(feature = "llm").then(|| node.capabilities().advertise_capability(Capability::new("data", "pack"), Duration::from_secs(30)));
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        if cfg!(feature = "llm") {
            assert!(wait_until(30, || served_here(&node)).await, "the `[[serve]]` skill is registered while its install is live");
        }
        let tasks = stem.background_tasks();
        let names: Vec<_> = tasks.iter().map(|(n, _)| *n).collect();
        let expected: &[&str] = if cfg!(feature = "llm") { &["peer_serve", "reprobe", "serve"] } else { &["peer_serve", "reprobe"] };
        assert_eq!(names, expected, "the stem holds each task the unit asks for");
        assert!(tasks.iter().all(|(_, t)| !t.is_finished()), "each runs while the stem lives");
        drop(stem);
        let ended = wait_until(10, || tasks.iter().all(|(_, t)| t.is_finished())).await;
        let running: Vec<_> = tasks.iter().filter(|(_, t)| !t.is_finished()).map(|(n, _)| *n).collect();
        // The skill's advertisement is tombstoned with the task, while `data/pack` is still advertised.
        let retracted = !cfg!(feature = "llm") || wait_until(30, || !served_here(&node)).await;
        node.shutdown().await;
        assert!(retracted, "a dropped stem's `[[serve]]` skill is still advertised");
        assert!(ended, "a dropped stem's tasks still run: {running:?}");
    }

    /// X2 (the model demos' gap): a unit's `[[activation]]` hands a placed blob to the local
    /// runtime — here a shell command standing in for `ollama create` — and gates the capability
    /// on its probe. When the probe starts failing, the install is withdrawn and the next round
    /// reinstalls and re-activates. Seen failing first: with the sections ignored, the activation
    /// marker never appeared.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_declared_activation_runs_after_placement_and_its_probe_gates_the_capability() {
        let (seed, lib_dir, head, ids) = blob_library("act", &[("pack", b"a data pack, standing in for weights")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n\
             [[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"sh\",\"-c\",\"cp {{path}} {{path}}.active\"]\nprobe=[\"test\",\"-f\",\"{{path}}.active\"]\n"
        )).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        let active = lib_dir.join("placed").join(format!("{}.active", ids[0].to_hex()));
        assert!(wait_until(60, || stem.hosted_count() == 1 && active.exists()).await, "placed, activated, live");
        assert_eq!(std::fs::read(&active).unwrap(), b"a data pack, standing in for weights");

        // The runtime loses it: the probe fails, the install is withdrawn, and the floor brings it
        // back — re-placed and re-activated.
        std::fs::remove_file(&active).unwrap();
        assert!(wait_until(30, || stem.hosted_count() == 0).await, "a failing probe withdraws the install");
        assert!(wait_until(60, || stem.hosted_count() == 1 && active.exists()).await, "restart ≡ provisioning: re-activated");

        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// Row M, end to end: a stem whose `[[activation]]` names a profile runs it confined — `{dir}`
    /// expands to the real placement root, so the command writes its marker there — and says so; the
    /// same activation under a backend this platform lacks is refused at every attempt, nothing is
    /// hosted, and the stem says that too. Written after the hook; planted — with the hook ignoring the
    /// profile, the foreign-backend half hosts the blob and fails.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_confined_activation_runs_in_a_stem_and_the_stem_says_which_applies() {
        use crate::activation_sandbox::Confinement;
        if !crate::activation_sandbox::native_backend_or_skip("a_confined_activation_runs_in_a_stem_and_the_stem_says_which_applies") {
            return;
        }
        let (seed, lib_dir, head, ids) = blob_library("confined", &[("pack", b"bytes for a confined runtime")]).await;
        std::fs::create_dir_all(lib_dir.join("placed")).unwrap();
        let unit = |backend: &str| NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n\
             [[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"sh\",\"-c\",\"cp {{path}} {{path}}.active\"]\nprobe=[\"test\",\"-f\",\"{{path}}.active\"]\n\
             [activation.confine]\nbackend=\"{backend}\"\nwrite=[\"{{dir}}\"]\n"
        )).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let stem = Stem::start(Arc::clone(&node), &unit("auto"), stem_opts(&lib_dir)).unwrap();
        assert!(matches!(stem.activation_confinement().as_slice(), [(at, Confinement::Confined { .. })] if at == "data/pack"), "{:?}", stem.activation_confinement());
        let active = lib_dir.join("placed").join(format!("{}.active", ids[0].to_hex()));
        assert!(wait_until(60, || stem.hosted_count() == 1 && active.exists()).await, "placed, activated under the profile, live");
        stem.stop().await;
        node.shutdown().await;

        // The same unit forced onto the backend this platform lacks: refused, never run, never hosted.
        std::fs::remove_dir_all(lib_dir.join("placed")).unwrap();
        let foreign = if cfg!(target_os = "macos") { "landlock" } else { "seatbelt" };
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let sink = Arc::new(mycelium::decision::DecisionSink::default());
        let opts = StemOptions { trace: Some(Arc::clone(&sink)), ..stem_opts(&lib_dir) };
        let stem = Stem::start(Arc::clone(&node), &unit(foreign), opts).unwrap();
        assert!(matches!(stem.activation_confinement().as_slice(), [(_, Confinement::Refused { reason })] if reason.contains(foreign)), "{:?}", stem.activation_confinement());
        // Review finding 9 (#636): observe the refusal itself, not a quiet interval.
        let refused = || sink.snapshot().iter().any(|r| r.rule == "prov.activation" && r.reason == "confinement_unavailable");
        assert!(wait_until(60, refused).await, "the provisioner tried, and the refusal is recorded by name");
        assert_eq!(stem.hosted_count(), 0, "a refused activation hosts nothing");
        assert!(!active.exists(), "and its command never ran");
        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// X2 (`reheal_deploy`'s bridge, declared): `[[serve]]` registers the routable skill while
    /// the install it waits for is live here, and retracts it when the install goes — so a router
    /// fails over. The backend is never called here; the test is about the skill's lifecycle.
    /// Seen failing first: with the serve task not spawned, `llm/pack-model` never resolved.
    #[cfg(feature = "llm")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_served_skill_follows_the_install_it_waits_for() {
        let (seed, lib_dir, head, ids) = blob_library("serve", &[("pack", b"weights standing in")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[presence]]\nns=\"data\"\nname=\"pack\"\nmin_providers=1\n\
             [[activation]]\nns=\"data\"\nname=\"pack\"\ncommand=[\"sh\",\"-c\",\"test -f {{dir}}/allow && cp {{path}} {{path}}.active\"]\nprobe=[\"test\",\"-f\",\"{{path}}.active\"]\n\
             [[serve]]\nname=\"pack-model\"\nendpoint=\"http://127.0.0.1:9/v1\"\nmodel=\"pack\"\n[serve.while_live]\nns=\"data\"\nname=\"pack\"\n"
        )).unwrap();
        // The activation runs only while `allow` exists, so the test decides when a reinstall may land.
        let allow = lib_dir.join("placed").join("allow");
        std::fs::create_dir_all(lib_dir.join("placed")).unwrap();
        std::fs::write(&allow, b"").unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        let skill = CapFilter::new("llm", "pack-model");
        let served_here = |a: &Arc<GossipAgent>| a.capabilities().resolve(&skill).iter().any(|(n, _)| n == a.node_id());
        assert!(wait_until(60, || stem.hosted_count() == 1 && served_here(&node)).await, "the skill is served once the install is live");

        // The install goes (its probe fails and it is withdrawn): the skill goes with it.
        let active = lib_dir.join("placed").join(format!("{}.active", ids[0].to_hex()));
        std::fs::remove_file(&allow).unwrap();
        std::fs::remove_file(&active).unwrap();
        assert!(wait_until(30, || !served_here(&node)).await, "the skill is retracted when the install goes");
        // And it comes back with the reinstall, once a reinstall may land.
        std::fs::write(&allow, b"").unwrap();
        assert!(wait_until(60, || served_here(&node)).await, "the skill returns with the reinstall");

        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// Zero-gaps Z2 (D2): a `[[serve]]` key comes from the environment by name, resolved **at
    /// start**: a literal stays a literal, a named variable is read once, and an unset variable is
    /// a refusal that names it. Written before `api_key_env` existed and seen failing to compile.
    #[test]
    fn a_served_skill_reads_its_key_from_the_environment() {
        let decl = |literal: Option<&str>, env: Option<&str>| {
            let mut serve = mycelium::ServeDecl::new("m", "http://127.0.0.1:9/v1", "x");
            serve.api_key = literal.map(str::to_string);
            serve.api_key_env = env.map(str::to_string);
            serve
        };
        // The crate is `#![deny(unsafe_code)]` (post-360 P3); this env write is its only `unsafe`.
        // SAFETY — the hazard, stated honestly: edition 2024 marks `set_var` unsafe because a
        // concurrent read of the environment from ANY thread (a C `getenv` in another test, e.g.
        // inside name resolution) can observe it mid-update, and no lock here prevents that; Rust's
        // own `std::env` calls are serialised by std's internal lock, so the residual race is a libc
        // `getenv` on another test thread. Tolerated because this is test code (the worst outcome is
        // a crashed test run), the variable is unique to this test and written once.
        #[allow(unsafe_code)]
        unsafe { std::env::set_var("MYCELIUM_TEST_SERVE_KEY_SET_7F", "sk-test-7f"); }
        assert_eq!(resolve_serve_key(&decl(None, None)).unwrap(), None, "no key: none sent");
        assert_eq!(resolve_serve_key(&decl(Some("sk-lit"), None)).unwrap().as_deref(), Some("sk-lit"));
        assert_eq!(resolve_serve_key(&decl(None, Some("MYCELIUM_TEST_SERVE_KEY_SET_7F"))).unwrap().as_deref(), Some("sk-test-7f"));
        let e = resolve_serve_key(&decl(None, Some("MYCELIUM_TEST_SERVE_KEY_UNSET_7F"))).unwrap_err();
        // Named by its section and field, never by the field's contents (row L's review, finding 2: a key
        // pasted into `api_key_env` was echoed into a start-time log line).
        assert!(e.to_string().contains("llm/m") && e.to_string().contains("api_key_env"), "{e}");
        assert!(!e.to_string().contains("MYCELIUM_TEST_SERVE_KEY_UNSET_7F"), "{e}");
        let pasted = "sk-live-pasted-into-the-name-field-7f";
        let e = resolve_serve_key(&decl(None, Some(pasted))).unwrap_err();
        assert!(!e.to_string().contains(pasted) && !format!("{e:?}").contains(pasted), "{e}");
    }

    /// Post-360 plan row L, end to end: a stem whose `[[serve]]` names a credential binding serves a
    /// skill whose calls reach the endpoint carrying the binding's value — which the unit file, the
    /// stem and the backend never held (the stem holds the placeholder; the node's gate attaches it).
    #[cfg(feature = "llm")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_served_skill_sends_its_binding_value_which_the_stem_never_held() {
        const SECRET: &str = "sk-row-L-serve-e2e-91c";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint_port = listener.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    log.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
                    let body = r#"{"choices":[{"message":{"content":"served"}}],"usage":{"total_tokens":1},"model":"pack"}"#;
                    let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = sock.write_all(reply.as_bytes()).await;
                });
            }
        });
        let secret_file = std::env::temp_dir().join(format!("mycelium-row-l-serve-{}", std::process::id()));
        std::fs::write(&secret_file, SECRET).unwrap();

        let (seed, lib_dir, head, _ids) = blob_library("credential-e2e", &[("pack", b"weights standing in")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[serve]]\nname=\"keyed\"\nendpoint=\"http://localhost:{endpoint_port}/v1\"\nmodel=\"pack\"\ncredential=\"model\"\n"
        )).unwrap();
        assert!(!format!("{units:?}").contains(SECRET));
        let port = alloc_port();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![NodeId::new("127.0.0.1", seed.node_id().to_socket_addr().port()).unwrap()];
        cfg.health_check_interval_secs = 2;
        cfg.egress_credentials = vec![{
            let mut binding = mycelium::CredentialBinding::new("model", "localhost", mycelium::CredentialForm::Bearer);
            binding.path_prefix = Some("/v1".into());
            binding.value_file = Some(secret_file.clone());
            binding.port = Some(endpoint_port);
            binding
        }];
        let node = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        node.start().await.expect("agent start");
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        let skill = CapFilter::new("llm", "keyed");
        assert!(wait_until(30, || node.capabilities().resolve(&skill).iter().any(|(n, _)| n == node.node_id())).await, "the skill is served");
        let out = node.llm().call_prompt_skill("llm", "keyed", "hello", Default::default(), Duration::from_secs(10)).await.expect("the call answers");
        assert_eq!(out, "served");
        let seen = seen.lock().unwrap().clone();
        assert!(seen.iter().any(|r| r.contains(&format!("Bearer {SECRET}"))), "the endpoint received the binding's value: {seen:?}");
        assert!(seen.iter().all(|r| !r.contains("mycelium-credential:")), "and never the placeholder");
        assert_eq!(node.egress_credentials().unwrap().uses()[0].attached as usize, seen.len());

        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
        let _ = std::fs::remove_file(&secret_file);
    }

    /// Row L's review, finding 9: a `[[serve]]` whose endpoint its binding does not authorise (another
    /// host, port or path) **refuses the start**, naming the section and the binding — not a skill
    /// served whose every call the gate refuses.
    #[cfg(feature = "llm")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_serve_whose_endpoint_its_binding_does_not_authorise_refuses_the_start() {
        let secret_file = std::env::temp_dir().join(format!("mycelium-row-l-serve-misdirected-{}", std::process::id()));
        std::fs::write(&secret_file, "sk-row-L-misdirected").unwrap();
        let (seed, lib_dir, head, _ids) = blob_library("credential-misdirected", &[("pack", b"weights standing in")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[serve]]\nname=\"keyed\"\nendpoint=\"https://elsewhere.example/v1\"\nmodel=\"pack\"\ncredential=\"model\"\n"
        )).unwrap();
        let port = alloc_port();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = vec![NodeId::new("127.0.0.1", seed.node_id().to_socket_addr().port()).unwrap()];
        cfg.health_check_interval_secs = 2;
        cfg.egress_credentials = vec![{
            let mut binding = mycelium::CredentialBinding::new("model", "api.example.com", mycelium::CredentialForm::Bearer);
            binding.value_file = Some(secret_file.clone());
            binding
        }];
        let node = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        node.start().await.expect("agent start");
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)) {
            Ok(stem) => { stem.stop().await; panic!("a serve whose endpoint its binding does not authorise must refuse the start") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("llm/keyed") && err.contains("`model`") && err.contains("elsewhere.example"), "{err}");
        node.shutdown().await;
        seed.shutdown().await;
        let _ = std::fs::remove_file(&secret_file);
    }

    /// Post-360 plan row L: a `[[serve]]`'s `credential` resolves to the binding's placeholder (the
    /// stem never holds the value), and a binding the node does not have **refuses the start**, naming
    /// it. Seen failing first: the stem started and served with the placeholder as its bearer.
    #[cfg(feature = "llm")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_serve_naming_a_binding_the_node_lacks_refuses_the_start() {
        let mut d = mycelium::ServeDecl::new("m", "https://api.example/v1", "x");
        d.credential = Some("openai".into());
        assert_eq!(resolve_serve_key(&d).unwrap(), Some(mycelium::credential_placeholder("openai")));
        let (seed, lib_dir, head, _ids) = blob_library("credential", &[("pack", b"weights standing in")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[serve]]\nname=\"keyed\"\nendpoint=\"http://127.0.0.1:9/v1\"\nmodel=\"pack\"\ncredential=\"openai\"\n"
        )).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)) {
            Ok(stem) => { stem.stop().await; panic!("a serve naming a binding the node lacks must refuse the start") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("credential `openai`") && err.contains("egress_credentials"), "{err}");
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// Zero-gaps Z2 (D2): a stem whose `[[serve]]` names an unset variable **refuses to start**,
    /// naming the variable — never a skill served with no key, never a silent `"none"`. Seen failing
    /// first: the unknown field was ignored and the stem started.
    #[cfg(feature = "llm")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_serve_whose_key_variable_is_unset_refuses_the_start() {
        let (seed, lib_dir, head, _ids) = blob_library("keyenv", &[("pack", b"weights standing in")]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[serve]]\nname=\"keyed\"\nendpoint=\"http://127.0.0.1:9/v1\"\nmodel=\"pack\"\napi_key_env=\"MYCELIUM_TEST_SERVE_KEY_UNSET_7F\"\n"
        )).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let err = match Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)) {
            Ok(stem) => { stem.stop().await; panic!("a serve whose key variable is unset must refuse the start") }
            Err(e) => e.to_string(),
        };
        assert!(err.contains("llm/keyed") && err.contains("api_key_env"), "{err}");
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// Zero-gaps Z3 (D3): a **mesh-only** stem (no `--library`) installs a blob past the frame cap —
    /// the model demos' shape, which until now every model host avoided with `--library /lib`. Seen
    /// failing first: the whole-object mesh pull could not carry it and nothing was ever hosted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mesh_only_stem_installs_a_blob_past_the_frame_cap() {
        let big: Vec<u8> = (0..12u32 * 1024 * 1024).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
        let (seed, lib_dir, head, _ids) = blob_library("bigmesh", &[("weights", &big)]).await;
        let units = NodeCapabilityConfig::from_toml_str(&format!("{head}[[presence]]\nns=\"data\"\nname=\"weights\"\nmin_providers=1\n")).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let opts = StemOptions { source: StemSource::Mesh { timeout: Duration::from_secs(5) }, ..stem_opts(&lib_dir) };
        let stem = Stem::start(Arc::clone(&node), &units, opts).unwrap();
        assert!(wait_until(120, || stem.hosted_count() == 1).await, "the 12 MiB blob installs over the mesh");
        let placed = lib_dir.join("placed");
        let on_disk = std::fs::read_dir(&placed).unwrap().flatten().any(|e| e.metadata().map(|m| m.len() == big.len() as u64).unwrap_or(false));
        assert!(on_disk, "the placed blob is on disk at its full size");
        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// `resolve_artifact_refs`: a profile naming its weights as `artifact:<hex>` is rendered with
    /// the placed path, and activation waits for the weights — ordering by retry, no resolver.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_activation_resolves_artifact_references_to_placed_paths() {
        let weights: &[u8] = b"the weights";
        let weights_hex = crate::artifact::ArtifactId::of(weights).to_hex();
        let profile = format!("FROM artifact:{weights_hex}\nSYSTEM be kind\n");
        let (seed, lib_dir, head, _ids) =
            blob_library("refs", &[("weights", weights), ("profile", profile.as_bytes())]).await;
        let out = lib_dir.join("model.out");
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[[presence]]\nns=\"data\"\nname=\"weights\"\nmin_providers=1\n[[presence]]\nns=\"data\"\nname=\"profile\"\nmin_providers=1\n\
             [[activation]]\nns=\"data\"\nname=\"profile\"\nresolve_artifact_refs=true\ncommand=[\"cp\",\"{{rendered}}\",\"{}\"]\n",
            out.display()
        )).unwrap();
        let node = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let stem = Stem::start(Arc::clone(&node), &units, stem_opts(&lib_dir)).unwrap();
        assert!(wait_until(60, || stem.hosted_count() == 2 && out.exists()).await, "both placed, the profile activated");
        let text = std::fs::read_to_string(&out).unwrap();
        let placed = lib_dir.join("placed").join(&weights_hex);
        assert!(text.contains(&format!("FROM {}", placed.display())), "the reference became the placed path: {text}");
        assert!(!text.contains("artifact:"), "{text}");

        stem.stop().await;
        node.shutdown().await;
        seed.shutdown().await;
    }

    /// X2 (the catalog demo's phase 6, as stems): a hosting stem on the mesh path re-serves what
    /// it pulled and verified, advertised as a cache holder once it holds something — so when the
    /// librarian is gone, a late joiner installs from the peer. Seen failing first: with no
    /// re-serving, the late stem found no holder and never installed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_hosting_stem_re_serves_its_verified_cache_to_a_late_joiner() {
        let lib_dir = scratch("cache-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(8);
        let artifact = lib.store(ECHO_COMPONENT).unwrap();
        let entry = InstallableEntry::new(Capability::new("route", "optimize"), artifact)
            .with_cost(ECHO_COMPONENT.len() as u64, 1)
            .signed_for_test(&key);
        Manifest::from_entries(vec![entry]).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let seed = agent(alloc_port(), None).await;
        let librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        let publisher_hex: String = key.id().to_string();
        let unit = |floor: u32| NodeCapabilityConfig::from_toml_str(&format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"wasm-component\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\n\
             [[presence]]\nns=\"route\"\nname=\"optimize\"\nmin_providers={floor}\n"
        )).unwrap();
        let opts = StemOptions {
            source: StemSource::Mesh { timeout: Duration::from_secs(5) },
            tick: Duration::from_millis(300),
            self_elect_p: 1.0,
            declare_interval: Duration::from_secs(2),
            reprobe_every: Duration::from_secs(1),
            trace: None,
            stage_dir: None,
            max_stage_bytes: crate::DEFAULT_MAX_STAGE_BYTES,
            max_stage_total_bytes: crate::DEFAULT_MAX_STAGE_TOTAL_BYTES,
            least_pull_bytes_per_sec: crate::DEFAULT_LEAST_PULL_BYTES_PER_SEC,
        };

        // The installer: pulls from the librarian, hosts, and — once its cache holds the bytes —
        // advertises itself as a cache holder.
        let installer = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let installer_stem = Stem::start(Arc::clone(&installer), &unit(1), opts.clone()).unwrap();
        assert!(wait_until(60, || installer_stem.hosted_count() == 1).await, "the installer hosts from the librarian");
        let holders = |a: &Arc<GossipAgent>| a.capabilities().resolve(&librarian_filter()).len();
        assert!(wait_until(30, || holders(&installer) == 2).await, "two holders: the librarian and the installer's cache");

        // The librarian dies with its node.
        drop(librarian);
        seed.shutdown().await;

        // A late joiner, bootstrapping from the installer, wants a second provider: the only
        // holder left is the installer's cache.
        let late = agent(alloc_port(), Some(installer.node_id().to_socket_addr().port())).await;
        let late_stem = Stem::start(Arc::clone(&late), &unit(2), opts.clone()).unwrap();
        assert!(wait_until(90, || late_stem.hosted_count() == 1).await, "the late joiner installed from the peer's cache");
        let reply = late.service()
            .rpc_call(late.node_id().clone(), crate::runtime::cap_invoke_kind("route", "optimize"),
                b"late".to_vec(), Duration::from_secs(5))
            .await.expect("the late joiner serves");
        assert_eq!(reply.as_ref(), b"late");

        late_stem.stop().await;
        installer_stem.stop().await;
        late.shutdown().await;
        installer.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 6)]
    async fn the_stem_fleet_fills_a_presence_floor_and_reheals() {
        // ── the library and its librarian ───────────────────────────────────────
        let lib_dir = scratch("fleet-lib");
        let lib = Arc::new(FsLibrarySource::open(&lib_dir).unwrap());
        let key = PairKey::for_demo(7);
        let artifact = lib.store(ECHO_COMPONENT).unwrap();
        let entry = InstallableEntry::new(Capability::new("route", "optimize"), artifact)
            .with_cost(ECHO_COMPONENT.len() as u64, 1)
            .signed_for_test(&key);
        Manifest::from_entries(vec![entry]).save(&lib_dir.join(MANIFEST_FILE)).unwrap();
        let seed = agent(alloc_port(), None).await;
        let _librarian = spawn_librarian(
            Arc::clone(&seed),
            Arc::clone(&lib) as Arc<_>,
            LibrarianConfig {
                manifest_path: lib_dir.join(MANIFEST_FILE),
                publisher:     key.id(),
                sync_interval: Duration::from_millis(200),
                manifest_source: None,
            },
        );
        let publisher_hex: String = key.id().to_string();

        // ── one unit file, three stems ──────────────────────────────────────────
        let units_toml = format!(
            "principal=\"stem\"\n[hosts]\nkinds=[\"wasm-component\"]\ntrusted_publishers=[\"pair:{publisher_hex}\"]\npublisher_namespaces={{\"pair:{publisher_hex}\"=[\"data\", \"route\", \"units\", \"llm\"]}}\n\
             [[presence]]\nns=\"route\"\nname=\"optimize\"\nmin_providers=2\nmax_providers=2\n"
        );
        let units = NodeCapabilityConfig::from_toml_str(&units_toml).unwrap();
        let opts = StemOptions {
            source: StemSource::Mesh { timeout: Duration::from_secs(5) },
            tick: Duration::from_millis(300),
            self_elect_p: 1.0,
            declare_interval: Duration::from_secs(2),
            reprobe_every: Duration::from_secs(1),
            trace: None,
            stage_dir: None,
            max_stage_bytes: crate::DEFAULT_MAX_STAGE_BYTES,
            max_stage_total_bytes: crate::DEFAULT_MAX_STAGE_TOTAL_BYTES,
            least_pull_bytes_per_sec: crate::DEFAULT_LEAST_PULL_BYTES_PER_SEC,
        };
        // Three stems, started so that the fleet is **deterministic**: with `self_elect_p: 1.0`
        // (no herd damping) three stems started together can all elect in one round — three hosts
        // over a band of two, trimmed back by the ranked shed (before #547 all three shed at once and
        // the band oscillated, seen under a loaded run on 2026-10-03). The staggered start keeps
        // which two host predictable: the first two come up and host, then the third stands by.
        let filter = CapFilter::new("route", "optimize");
        let live = |n: &Arc<GossipAgent>| n.capabilities().resolve(&filter).len();
        let hosts_of = |fleet: &Vec<(Arc<GossipAgent>, Stem)>| -> Vec<usize> {
            fleet.iter().enumerate().filter(|(_, (_, s))| s.hosted_count() > 0).map(|(i, _)| i).collect()
        };
        let mut fleet: Vec<(Arc<GossipAgent>, Stem)> = Vec::new();
        for i in 0..2 {
            let a = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
            let s = Stem::start(Arc::clone(&a), &units, opts.clone()).unwrap();
            fleet.push((a, s));
            assert!(wait_until(90, || live(&seed) == i + 1 && hosts_of(&fleet).len() == i + 1).await,
                "stem {i} hosts: {} live, hosting {:?}", live(&seed), hosts_of(&fleet));
        }
        let standby = agent(alloc_port(), Some(seed.node_id().to_socket_addr().port())).await;
        let standby_stem = Stem::start(Arc::clone(&standby), &units, opts.clone()).unwrap();
        fleet.push((standby, standby_stem));
        // The standby sees the floor met: a few of its ticks pass and it does not install.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(hosts_of(&fleet), vec![0, 1], "the floor is met, the third stem stands by");
        assert_eq!(live(&seed), 2, "the fleet holds the presence floor");
        let hosting = hosts_of(&fleet);

        // ── the declared-versus-observed comparison ─────────────────────────────
        let description = mycelium::wire_check::ArtifactDescription::from_toml_str(
            "kind=\"wasm-component\"\n[provides]\nns=\"route\"\nname=\"optimize\"\n",
        )
        .unwrap();
        let declared: Vec<mycelium::wire_check::Unit> = (0..3)
            .map(|i| mycelium::wire_check::Unit { name: format!("stem-{i}"), config: units.clone() })
            .collect();
        let report = mycelium::wire_check::check(
            &declared,
            &[("route-optimizer".to_string(), description)],
            &mycelium::wire_check::CheckOptions::default(),
        );
        assert_eq!(report.exit_code(), 0, "the declarations say the floor is hostable: {}", report.render_text());
        for (node, _cap) in seed.capabilities().resolve(&filter) {
            let (i, _) = fleet.iter().enumerate().find(|(_, (a, _))| a.node_id() == &node).expect("a provider is one of the stems");
            assert!(report.units[i].hosts_kinds.contains(&"wasm-component".to_string()), "what bound was declared hostable");
        }

        // ── kill one host: the standby brings the floor back ────────────────────
        let victim = hosting[0];
        let (dead_agent, dead_stem) = fleet.remove(victim);
        let dead_id = dead_agent.node_id().clone();
        dead_stem.stop().await;
        dead_agent.shutdown().await;
        // The dead host's advertisement evaporates (its 5 s TTL) and the standby re-provisions
        // within a tick of that — so `live < 2` can hold for less than one poll interval and a
        // count-based wait could miss it (seen twice under a loaded full run, 2026-10-03). The
        // structural conditions: the victim is gone from the seed's providers for good, and the
        // floor is back with two providers neither of which is the victim.
        let providers = |n: &Arc<GossipAgent>| n.capabilities().resolve(&filter).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        let gone = wait_until(60, || !providers(&seed).contains(&dead_id)).await;
        assert!(gone, "the dead host's advertisement evaporates: {:?}", providers(&seed));
        let rehealed = wait_until(90, || { let p = providers(&seed); p.len() == 2 && !p.contains(&dead_id) }).await;
        assert!(rehealed, "the standby re-provisions: {:?}", providers(&seed));
        assert!(wait_until(30, || hosts_of(&fleet).len() == 2).await, "both remaining stems now host: {:?}", hosts_of(&fleet));

        for (a, s) in fleet {
            s.stop().await;
            a.shutdown().await;
        }
        seed.shutdown().await;
        let _ = std::fs::remove_dir_all(&lib_dir);
    }

    // ── SR3: what a stem attaches before start, and what its report and its host then read ────────────────────────

    /// A `[hosts]` table for the SR3 tests: a wasm host that trusts one agent publisher, with `extra` appended.
    fn sr3_units(extra: &str) -> NodeCapabilityConfig {
        let key = format!("pair:{}", "ab".repeat(32));
        NodeCapabilityConfig::from_toml_str(&format!("[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{key}\"]\n{extra}")).unwrap()
    }

    fn unstarted() -> Arc<GossipAgent> {
        let port = alloc_port();
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg))
    }

    fn state(agent: &GossipAgent, id: &str) -> (String, String) {
        let r = agent.guarantee_report();
        let e = r.entry(id).unwrap_or_else(|| panic!("{id} is reported"));
        (e.resolution.state().to_string(), format!("{:?}", e.resolution))
    }

    /// SR3, planned test: **the stem's start path attaches the host policy from `[hosts]` before `start()`**, and the
    /// report reads it before the first install — at the boundary and after it, with a stem running. The same
    /// attachment after `start()` is refused. Seen failing first with `attach_before_start`'s host-policy attachment
    /// removed: `host.component_bounded` read `not_applicable` ("no capability host attached").
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stem_attaches_its_host_policy_from_hosts_before_start() {
        let units = sr3_units("fuel_per_call = 1000000\n");
        let agent = unstarted();
        attach_before_start(&agent, &units).expect("attached before start");
        for id in ["host.component_bounded", "host.component_no_ambient", "host.install_signed"] {
            assert_eq!(state(&agent, id).0, "enforced", "{id}: {:?}", state(&agent, id));
        }
        assert_eq!(state(&agent, "host.os_bounded").0, "not_verifiable_here");
        agent.start().await.expect("start");
        let lib = scratch("sr3-attach");
        std::fs::create_dir_all(&lib).unwrap();
        let stem = Stem::start(Arc::clone(&agent), &units, stem_opts(&lib)).expect("the stem starts on the attached node");
        assert_eq!(agent.late_attachments(), 0, "nothing was late: the provisioner found the policy attached");
        assert_eq!(state(&agent, "host.component_bounded").0, "enforced", "the running stem's report, before any install");
        assert!(attach_before_start(&agent, &units).is_err(), "after start() the attachment is refused");
        drop(stem);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&lib);
    }

    /// SR3, planned test: **the guarantee and the host's behaviour read one policy.** The host the stem configures its
    /// provisioner from (`wasm_host_for`) is the host the policy is read from: a change of `[hosts]` moves both. A
    /// deadline of 70 s is the host's and reads `not_configured` naming `hosts.call_deadline_ms`; no `fuel_per_call` is
    /// an unmetered host and reads `not_configured` naming it; a blob-only `[hosts]` reads the component ids
    /// `not_applicable` and its provisioner runs no wasm component. Seen failing first with the deadline read from a
    /// constant in `WasmHost::host_policy` instead of the host: the 70 s host read `enforced`.
    #[tokio::test]
    async fn the_guarantee_and_the_hosts_behaviour_read_one_policy() {
        for (extra, host_deadline_ms, metered, bounded) in [
            ("fuel_per_call = 1000\ncall_deadline_ms = 7000\n", 7_000, true, Ok(())),
            ("fuel_per_call = 1000\ncall_deadline_ms = 70000\n", 70_000, true, Err("hosts.call_deadline_ms")),
            ("", 5_000, false, Err("hosts.fuel_per_call")),
        ] {
            let units = sr3_units(extra);
            let h = units.hosts.as_ref().unwrap();
            let host = wasm_host_for(h).unwrap();
            assert_eq!(host.call_deadline().map(|d| d.as_millis() as u64), Some(host_deadline_ms), "{extra}");
            assert_eq!(host.is_metered(), metered, "{extra}");
            let agent = unstarted();
            attach_before_start(&agent, &units).unwrap();
            let policy = agent.host_policy().expect("attached");
            assert_eq!(policy.call_deadline_ms, host.call_deadline().map(|d| d.as_millis() as u64), "the report's deadline is the host's");
            assert_eq!(policy.fuel_per_call, h.fuel_per_call);
            let (st, why) = state(&agent, "host.component_bounded");
            match bounded {
                Ok(()) => assert_eq!(st, "enforced", "{extra}: {why}"),
                Err(setting) => assert!(st == "not_configured" && why.contains(setting), "{extra}: {why}"),
            }
        }
        // Kinds: a blob-only host runs no component — in the report and in the provisioner.
        let key = format!("pair:{}", "ab".repeat(32));
        let units = NodeCapabilityConfig::from_toml_str(&format!("[hosts]\nkinds = [\"blob\"]\ntrusted_publishers = [\"{key}\"]\n")).unwrap();
        let agent = unstarted();
        attach_before_start(&agent, &units).unwrap();
        assert_eq!(state(&agent, "host.component_bounded").0, "not_applicable");
        let host = Arc::new(wasm_host_for(units.hosts.as_ref().unwrap()).unwrap());
        let prov = Provisioner::new(Arc::clone(&agent), host, InstallableCatalog::new(), Arc::new(crate::InMemorySource::new()), 1.0).unwrap();
        let entry = InstallableEntry::new(Capability::new("text", "echo"), crate::artifact::ArtifactId::of(ECHO_COMPONENT));
        assert_eq!(prov.eligibility(&entry), Err("kind_not_declared"), "the provisioner runs only the policy's kinds");
    }

    /// SR9 review round 1, L1: **a stem's mesh staging pulls no line the provisioner refuses by name.** Staging ran over
    /// every catalogue line of a declared kind, regardless of eligibility, so a line in a substrate namespace or claiming
    /// a plumbing mark had its bytes pulled and re-served though it can never be installed. Seen failing first: with
    /// the kind-only filter `stageable` held for every line below.
    #[tokio::test]
    async fn a_stem_stages_no_line_the_provisioner_refuses_by_name() {
        let prov = Provisioner::new(unstarted(), Arc::new(WasmHost::new().unwrap()), InstallableCatalog::new(),
            Arc::new(crate::InMemorySource::new()), 1.0).unwrap();
        let id = crate::artifact::ArtifactId::of(ECHO_COMPONENT);
        assert!(stageable(&prov, &InstallableEntry::new(Capability::new("text", "echo"), id)), "no key is trusted: an unsigned line installs, and stages");
        for (ns, name) in [("schedule", "nightly"), ("artifact", "librarian"), ("locality", "x"), ("tuple", "orders.primary"),
                           ("blackboard", "x.curator"), ("text", "loading"), ("reason", "blob-cache")] {
            assert!(!stageable(&prov, &InstallableEntry::new(Capability::new(ns, name), id)), "{ns}/{name} is not staged");
        }
        // SR5: nor a line whose verified signer is bound to other namespaces, nor (#1060, §243) one whose trusted signer
        // no binding names. The
        // unbound key's assertion seen failing first with `PublisherStanding::refuses` planted to read only `NotBound`.
        let (bound, unbound) = (PairKey::for_demo(76), PairKey::for_demo(77));
        let mut prov = prov;
        prov.require_provenance(vec![bound.id(), unbound.id()]).unwrap();
        let mut bindings = crate::catalog::PublisherBindings::new();
        bindings.bind(bound.id(), vec![mycelium::capability::NamespacePattern::parse("text").unwrap()]).unwrap();
        prov.bind_publishers(bindings).unwrap();
        let line = |ns: &str, key: &PairKey| InstallableEntry::new(Capability::new(ns, "echo"), id).signed_for_test(key);
        assert!(stageable(&prov, &line("text", &bound)), "a bound key's own namespace stages");
        assert!(!stageable(&prov, &line("route", &bound)), "a bound key's line outside its namespaces is not staged");
        assert!(!stageable(&prov, &line("route", &unbound)), "an unbound key's line is not staged");
        assert!(!stageable(&prov, &line("text", &unbound)), "in no namespace: an unbound key provides nothing here");
        let expired = InstallableEntry::new(Capability::new("text", "echo"), id).with_validity(1, 1, 1).signed_by(&bound).unwrap();
        assert!(!stageable(&prov, &expired), "an expired line is not staged: nothing installs from it");
    }

    /// Whether a stem that trusts key 76 for `text` stages `line`, a line for `text/echo`.
    fn staged_by_a_trusting_stem(line: impl FnOnce(InstallableEntry) -> InstallableEntry) -> bool {
        let mut prov = Provisioner::new(unstarted(), Arc::new(WasmHost::new().unwrap()), InstallableCatalog::new(),
            Arc::new(crate::InMemorySource::new()), 1.0).unwrap();
        let publisher = PairKey::for_demo(76).id();
        let mut bindings = crate::catalog::PublisherBindings::new();
        bindings.bind(publisher, vec![mycelium::capability::NamespacePattern::parse("text").unwrap()]).unwrap();
        prov.require_provenance(vec![publisher]).unwrap();
        prov.bind_publishers(bindings).unwrap();
        stageable(&prov, &line(InstallableEntry::new(Capability::new("text", "echo"), crate::artifact::ArtifactId::of(ECHO_COMPONENT))))
    }

    /// Any member can gossip a line. Seen failing first: its bytes were pulled and served.
    #[tokio::test]
    async fn a_stem_does_not_stage_an_unsigned_line() {
        assert!(staged_by_a_trusting_stem(|e| e.signed_for_test(&PairKey::for_demo(76))), "plant: the trusted publisher's line stages");
        assert!(!staged_by_a_trusting_stem(|e| e));
    }

    /// Seen failing first, as the unsigned one.
    #[tokio::test]
    async fn a_stem_does_not_stage_a_strangers_line() {
        assert!(!staged_by_a_trusting_stem(|e| e.signed_for_test(&PairKey::for_demo(78))));
    }

    /// Seen failing first, as the unsigned one: the trusted publisher's line, changed after it was signed.
    #[tokio::test]
    async fn a_stem_does_not_stage_an_altered_line() {
        assert!(!staged_by_a_trusting_stem(|e| {
            let mut e = e.signed_for_test(&PairKey::for_demo(76));
            e.requires.disk_bytes += 1;
            e
        }));
    }

    /// SR3, planned test: **`stem.activation_confined` and `stem.activation_egress` are core guarantees**, and the stem
    /// no longer registers them: a node with nothing attached reports both `not_applicable` (no stem); a registration
    /// of either is refused as a core id; after the stem's attachment the registry holds no more guarantees than a
    /// bare node's, and the two read the stem's assessment. Seen failing first against B1's head: the ids were absent
    /// from a bare node's report.
    #[test]
    fn the_activation_ids_are_core_declared_and_the_stem_no_longer_registers_them() {
        let bare = unstarted();
        for id in mycelium::STEM_ACTIVATION_GUARANTEE_IDS {
            let (st, why) = state(&bare, id);
            assert!(st == "not_applicable" && why.contains("no stem activation policy attached"), "{id}: {why}");
            let err = bare
                .register_guarantee(mycelium::GuaranteeDescriptor::new(
                    id, 9, "stem", mycelium::GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None,
                    |_| mycelium::GuaranteeResolution::Enforced,
                ))
                .unwrap_err()
                .to_string();
            assert!(err.contains("core guarantee"), "{id}: {err}");
        }
        let units = NodeCapabilityConfig::from_toml_str(
            "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"true\"]\n",
        )
        .unwrap();
        let stem = unstarted();
        attach_before_start(&stem, &units).unwrap();
        assert_eq!(stem.guarantee_report().entries.len(), unstarted().guarantee_report().entries.len(), "the stem registers nothing");
        let (st, why) = state(&stem, "stem.activation_confined");
        assert!(st == "not_configured" && why.contains("unconfined"), "the stem's assessment: {why}");
        assert_eq!(state(&stem, "stem.activation_egress").0, "not_configured");
    }

    /// SR3 (#1044's review, M2): **the stem's doctor reads what the stem's start would.** `stem_doctor` runs
    /// `doctor::run_attached` with `attach_before_start`; its report's `host.*` and `stem.activation_*` states are those
    /// of a node the start path attached, and it says it saw the attachment. Seen failing first with the doctor's
    /// attachment removed (`run`, not `run_attached`): `host.component_bounded` read `not_applicable`.
    #[tokio::test]
    async fn the_stem_doctor_reads_what_the_stems_start_would() {
        let units = sr3_units("");
        let d = stem_doctor(None, &units);
        assert!(d.attached, "the doctor saw the stem's attachment");
        let report = d.report.as_ref().expect("a report");
        let started = unstarted();
        attach_before_start(&started, &units).unwrap();
        let mut ids: Vec<&str> = mycelium::HOST_GUARANTEE_IDS.to_vec();
        ids.extend(mycelium::STEM_ACTIVATION_GUARANTEE_IDS);
        for id in ids {
            assert_eq!(report.entry(id).map(|e| e.resolution.state()), Some(state(&started, id).0.as_str()), "{id}");
        }
        assert_eq!(report.entry("host.component_bounded").unwrap().resolution.state(), "not_configured", "no fuel_per_call");
    }

    /// #1047's review, M1: **a stem that runs `[[activation]]`s on a node with no activation assessor is warned and
    /// counted** (refused under a profile requiring the ids: `activations_without_an_assessor_are_refused_under_a_
    /// requiring_profile`, in `mycelium`); with the stem's attachment, nothing is counted. Seen failing first with the
    /// check removed from `Stem::start`: the count stayed 0.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stem_with_activations_and_no_assessor_is_warned_and_counted() {
        let place = scratch("sr3-m1");
        let units = NodeCapabilityConfig::from_toml_str(&format!(
            "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\nplacement_root = \"{}\"\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"true\"]\n",
            place.display()
        ))
        .unwrap();
        let lib = scratch("sr3-m1-lib");
        std::fs::create_dir_all(&lib).unwrap();
        let h = units.hosts.as_ref().unwrap();
        // Only the host policy, not the stem's whole attachment.
        let bare = unstarted();
        bare.attach_host_policy(wasm_host_for(h).unwrap().host_policy(h)).unwrap();
        bare.start().await.unwrap();
        let stem = Stem::start(Arc::clone(&bare), &units, stem_opts(&lib)).expect("dev: warned, not refused");
        assert_eq!(bare.late_attachments(), 1, "counted, once");
        assert_eq!(state(&bare, "stem.activation_confined").0, "not_applicable");
        drop(stem);
        bare.shutdown().await;

        let attached = unstarted();
        attach_before_start(&attached, &units).unwrap();
        attached.start().await.unwrap();
        let stem = Stem::start(Arc::clone(&attached), &units, stem_opts(&lib)).expect("starts");
        assert_eq!(attached.late_attachments(), 0, "the assessor was attached: nothing late");
        drop(stem);
        attached.shutdown().await;
        let _ = std::fs::remove_dir_all(&lib);
        let _ = std::fs::remove_dir_all(&place);
    }

    /// #1047's review, M2: **a stem whose `[hosts]` differs from the attached policy is refused**, naming what differs,
    /// before anything is declared; the unit the policy was read from starts. Seen failing first with the comparison
    /// removed: the 70 s unmetered stem started while the report read `enforced` for the 7 s metered one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stem_whose_hosts_differ_from_the_attached_policy_is_refused() {
        let attached_units = sr3_units("fuel_per_call = 1000\ncall_deadline_ms = 7000\n");
        let other_units = sr3_units("call_deadline_ms = 70000\n");
        let lib = scratch("sr3-m2");
        std::fs::create_dir_all(&lib).unwrap();
        let agent = unstarted();
        attach_before_start(&agent, &attached_units).unwrap();
        agent.start().await.unwrap();
        let err = Stem::start(Arc::clone(&agent), &other_units, stem_opts(&lib)).err().expect("refused").to_string();
        assert!(err.contains("fuel_per_call") && err.contains("does not describe"), "{err}");
        let stem = Stem::start(Arc::clone(&agent), &attached_units, stem_opts(&lib)).expect("the unit the policy describes");
        drop(stem);
        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&lib);
    }

    /// #1048's review, M1: **a stem whose `[[activation]]`s differ from the ones the attached assessor was built from
    /// is refused**, by name, before anything is declared — in both directions: attached from a unit with no activation
    /// and started with an unconfined one (the report would read `not_applicable` while it runs unconfined), and
    /// attached from an unconfined activation and started with a confined one in its place. The unit the assessor was
    /// built from starts. Seen failing first on #1048's head (`4d3a7092`): both mismatched stems started.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stem_whose_activations_differ_from_the_attached_assessor_is_refused() {
        let place = scratch("sr3-r1-m1");
        let hosts = format!("[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\nplacement_root = \"{}\"\n", place.display());
        let none = NodeCapabilityConfig::from_toml_str(&hosts).unwrap();
        let unconfined = NodeCapabilityConfig::from_toml_str(&format!(
            "{hosts}[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"true\"]\n"
        ))
        .unwrap();
        let confined = NodeCapabilityConfig::from_toml_str(&format!(
            "{hosts}[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"true\"]\n[activation.confine]\n"
        ))
        .unwrap();
        let lib = scratch("sr3-r1-m1-lib");
        std::fs::create_dir_all(&lib).unwrap();
        for (attached, started) in [(&none, &unconfined), (&unconfined, &confined)] {
            let agent = unstarted();
            attach_before_start(&agent, attached).unwrap();
            agent.start().await.unwrap();
            let err = Stem::start(Arc::clone(&agent), started, stem_opts(&lib)).err().expect("refused").to_string();
            assert!(err.contains("[[activation]]") && err.contains("does not describe"), "{err}");
            let stem = Stem::start(Arc::clone(&agent), attached, stem_opts(&lib)).expect("the unit the assessor describes");
            drop(stem);
            agent.shutdown().await;
        }
        let _ = std::fs::remove_dir_all(&lib);
        let _ = std::fs::remove_dir_all(&place);
    }
}
