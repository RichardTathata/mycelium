//! `mycelium doctor` — the readiness report without a node (docs/plans/adopter-surface.md, X1).
//!
//! What `start()` would print and whether it would refuse, from a configuration file and the
//! environment alone. It calls the node's own functions — `preflight()` and `profile_check()` in
//! `agent/lifecycle.rs`, the guarantee report, the confinement report — over a node that is built and
//! never started, so it binds no port, creates no persistence directory and attaches nothing. The
//! words are `start()`'s because the code is.
//!
//! **What it cannot see.** A guarantee that depends on an attachment made in code — an action
//! evaluator, an evidence journal, an audit sink — reads here as it reads for the `mycelium` binary,
//! which attaches none before `start()`. An embedder that attaches them reads its own
//! `guarantee_report()` after attaching. Unreadable persisted state is found only by opening the
//! directory, which `doctor` does not do; that refusal stays with `start()` (R7, 2.20.0).
//!
//! **The effective configuration.** Every field after defaults, the file and the environment, with
//! its source named — `default`, `file` or `env` — in the configuration's own key order (the JSON
//! form's, alphabetical), nested tables flattened to dotted keys. The source is the layer that **set** the field, read
//! from the file's own keys and the `GOSSIP_*` variables that are set ([`Presence`]), not a comparison of values: a
//! field written at its default value is the file's, and an override equal to the file's value is the environment's
//! (engineering review ER46). It is the configuration as loaded:
//! a tuning field left at its auto value prints that value, and the node derives the running one at
//! construction. A secret — `gateway_auth_token`, a `token` in either table, and a credential binding's
//! `value_env`, `value_file` and `username`, which post-360 row L keeps out of every `Debug` — is shown as
//! `set` or `unset`, never as its value, in the text and the JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::agent::confinement::ConfinementReport;
use crate::agent::guarantee::{GuaranteeReport, Resolution};
use crate::{GossipAgent, GossipConfig, GossipError, NodeId};

/// Where an effective field's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// `GossipConfig::default()`.
    Default,
    /// The configuration file.
    File,
    /// A `GOSSIP_*` environment override.
    Env,
}

/// One effective field: its dotted key, its value as the JSON form carries it (a secret reads `"set"` or
/// `"unset"`, an absent `Option` is `null`), its source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Field {
    pub key: String,
    pub value: serde_json::Value,
    pub source: Source,
}

/// Why `start()` would refuse, in its words: the stage that refused (`load`, `environment`, `node`,
/// `preflight` — which begins with `validate()`, as `start()` does — or `profile`), the field it named,
/// and the reason as `start()` would print it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refusal {
    pub stage: &'static str,
    pub field: String,
    pub reason: String,
}

/// The persistence directory as it is, never as it would be: `doctor` creates nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Persistence {
    pub base_path: PathBuf,
    pub exists: bool,
    pub is_dir: bool,
    /// The read-only bit of the path's mode when it exists; absent when it does not. The mode, not an
    /// access check: a directory another user owns can read writable here and refuse this one.
    pub mode_readonly: Option<bool>,
    /// What the node could not read of a journal it starts without, and what that costs: the calls a gateway issued.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_calls: Option<String>,
}

/// When a node's certificate ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CertificateEnd {
    /// `ok`, `ending` (60 days or fewer to go) or `ended`.
    pub state: &'static str,
    /// ms since the epoch.
    pub ends_ms: u64,
    /// Whole days; negative once it has ended.
    pub days_left: i64,
}

/// The report. `report` and `confinement` are present whenever a node could be built from the
/// configuration, even when `preflight` refused — a reader sees what the node would have said.
/// `#[non_exhaustive]` since `unknown_keys` (`deprecations.md` §221): built only by [`run`] and [`run_attached`], so a
/// field added later breaks no one.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Doctor {
    /// The JSON form's schema id; a field added later keeps the id, a field removed or renamed bumps it.
    pub schema: &'static str,
    pub config_path: Option<PathBuf>,
    /// Whether the node was built by [`run_attached`], with the embedder's code attachments, rather
    /// than from the file alone. In the JSON form (`mycelium.doctor/1`) the `attached` field; `false` from
    /// `mycelium doctor`, which only ever builds from the file.
    pub attached: bool,
    pub effective: Vec<Field>,
    /// The configuration file's keys the node does not read, dotted (`swim_probe_intervall_ms`,
    /// `persistence.snapshot_intervall_secs`): misspelt, or a newer release's. The node warns about each and loads
    /// (`deprecations.md` §221); empty with no file. In the JSON form, `unknown_keys`.
    pub unknown_keys: Vec<String>,
    /// The set `GOSSIP_*` environment variables no reader consumes (`GossipConfig::unknown_env_vars`): misspelt
    /// (`GOSSIP_BIND_PROT`), or a newer release's. The node warns about each and loads (`deprecations.md` §221). In
    /// the JSON form, `unknown_env_vars`.
    pub unknown_env_vars: Vec<String>,
    pub refusal: Option<Refusal>,
    pub report: Option<GuaranteeReport>,
    pub confinement: Option<ConfinementReport>,
    pub persistence: Option<Persistence>,
    /// What `start()` would warn about in the configuration as a whole, though it would start: an audit log with neither `[persistence]` nor a
    /// peer to find it with after a restart; a gateway whose `gateway_identity_issuer` is another node's id; provider
    /// enforcement without `gateways`. In the JSON form, `warnings`.
    pub warnings: Vec<String>,
    /// When the certificate a start would run with ends (`tls`): absent where a start would make the node its first one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate: Option<CertificateEnd>,
    /// Each reported guarantee's row of the shared-responsibility matrix ([`matrix_row`]), by id.
    pub matrix: BTreeMap<&'static str, &'static str>,
}

/// Each core guarantee's row of the shared-responsibility matrix (`docs/operations/shared-responsibility-matrix.md`
/// § From a `doctor` line to its row): who holds the control a `doctor` line reports on, so an auditor goes from a
/// state to a responsibility without the code (adopter-surface Y10). A guarantee the matrix has no row for reads
/// `no row` with the reason. `scripts/check-pilot-kit.py` holds this table and the page's equal, cell for cell (links
/// and emphasis stripped); `every_core_guarantee_names_its_matrix_row` holds it complete over the catalogue.
pub const MATRIX_ROWS: &[(&str, &str)] = &[
    ("gw.not_open", "Gateway access control (CC6)"),
    ("gw.exposed_closed", "Gateway access control (CC6)"),
    ("gw.extra_routes_auth", "Gateway access control (CC6)"),
    ("gw.token_tables", "Gateway access control (CC6)"),
    ("gw.oidc", "Operator authentication (SSO) (CC6)"),
    ("id.oidc_exchange", "Operator authentication (SSO) (CC6)"),
    ("id.oidc_exchanged_token", "Operator authentication (SSO) (CC6)"),
    ("gw.tls", "Encryption in transit (gateway) (CC6)"),
    ("gw.caller_profile", "Capability authorization (CC6)"),
    ("mesh.tls", "Node authentication (CC6) · Encryption in transit (gossip) (CC6)"),
    ("mesh.signed_writes", "Peer-identity integrity (CC6)"),
    ("id.proofs_required", "Peer-identity integrity (CC6)"),
    ("id.ca_key_off_node", "Key custody (CA, at-rest KMS) (CC6)"),
    ("id.revocation_authority", "Key management — compromise (CC6)"),
    ("id.removal_authority", "Key management — compromise (CC6)"),
    ("cap.provider_policy", "Capability authorization (CC6)"),
    ("ae.authorised_at_seam", "Capability authorization (CC6)"),
    ("ae.recorded_before_dispatch", "Capability authorization (CC6) · Audit trail (CC7)"),
    ("prov.enforcement", "Capability authorization (CC6)"),
    ("prov.gateways_named", "Capability authorization (CC6)"),
    ("a2a.admission", "Gateway access control (CC6)"),
    ("authz.execution_authority", "Scoped authority over a resource (mandates) (CC6)"),
    ("authz.durable_epochs", "Scoped authority over a resource (mandates) (CC6)"),
    ("audit.chain", "Audit trail (CC7)"),
    ("audit.sink", "Audit export (CC7)"),
    ("egress.allow_list", "Egress control (Confidentiality & Availability)"),
    ("egress.credentials", "Egress control (Confidentiality & Availability)"),
    ("persist.configured", "Availability (Confidentiality & Availability)"),
    ("persist.sync_mode", "Availability (Confidentiality & Availability)"),
    ("persist.unreadable_refused", "Availability (Confidentiality & Availability)"),
    ("at_rest.cipher", "Encryption at rest (CC6)"),
    ("cons.safety_profile", "no row — an exclusive outcome decided once is processing integrity, a category this matrix does not cover; guide 04 is its record"),
    ("fed.domain_enforced", "Cross-domain access (federated domains) (CC6)"),
    ("fed.pinned", "Cross-domain access (federated domains) (CC6)"),
    ("fed.body_bound", "Cross-domain access (federated domains) (CC6)"),
    ("fed.partner_slots", "Cross-domain access (federated domains) (CC6)"),
    ("fed.caller_named", "Cross-domain access (federated domains) (CC6)"),
    ("fed.catalogue_signed", "Cross-domain access (federated domains) (CC6)"),
    ("fed.partner_egress", "Cross-domain access (federated domains) (CC6)"),
    ("fed.partner_posture", "Cross-domain access (federated domains) (CC6)"),
    ("fed.non_merger", "Cross-domain access (federated domains) (CC6)"),
    ("fed.clock_agreement", "Cross-domain access (federated domains) (CC6)"),
    ("trace.spans_not_evidence", "Metrics / observability (CC7)"),
    ("host.component_bounded", "Hosted component confinement (CC6)"),
    ("host.component_no_ambient", "Hosted component confinement (CC6)"),
    ("host.install_signed", "Hosted component confinement (CC6)"),
    ("host.install_namespaced", "Hosted component confinement (CC6)"),
    ("host.os_bounded", "Hosted component confinement (CC6)"),
    ("stem.activation_confined", "Stem activation commands (`[[activation]]`) (CC8)"),
    ("stem.activation_egress", "Stem activation commands (`[[activation]]`) (CC8)"),
    ("net.confinement", "Egress control (Confidentiality & Availability)"),
    ("clock.sync", "Metrics / observability (CC7)"),
];

/// What a guarantee this table does not name reads — a companion's, registered at run time.
pub const NO_MATRIX_ROW: &str = "no row (not a core guarantee: the matrix covers the core catalogue)";

/// The matrix row a guarantee's `doctor` line names.
pub fn matrix_row(id: &str) -> &'static str {
    MATRIX_ROWS.iter().find(|(g, _)| *g == id).map(|(_, row)| *row).unwrap_or(NO_MATRIX_ROW)
}

/// Run the doctor over `config_path` (or, with none, the defaults and the environment, as
/// `mycelium` with no `-c` does). Call it inside a tokio runtime context: the node's constructor
/// registers with the runtime as the binary's does, though nothing is started.
pub fn run(config_path: Option<&Path>) -> Doctor {
    run_inner(config_path, None)
}

/// The doctor over a node an embedder builds: the same load, `preflight()`, report and
/// `profile_check()` as [`run`], with `attach` applied to the node between its construction and
/// `preflight()` — the function the embedder's own program runs before `start()`, so what it attaches
/// in code (an action evaluator, an evidence journal, a federation edge or clients) is what the report
/// reads, and the refusal is the one that program's `start()` would give (adopter-surface Y8). The node
/// is still never started: no port is bound and no persistence directory is created by the doctor —
/// but `attach` runs as written, so an evidence journal it opens is opened. [`Doctor::attached`] is
/// `true`, and the text no longer says the doctor cannot see code attachments.
pub fn run_attached(config_path: Option<&Path>, attach: impl FnOnce(GossipAgent) -> GossipAgent) -> Doctor {
    run_inner(config_path, Some(Box::new(attach)))
}

type Attach<'a> = Box<dyn FnOnce(GossipAgent) -> GossipAgent + 'a>;

fn run_inner(config_path: Option<&Path>, attach: Option<Attach<'_>>) -> Doctor {
    let mut d = Doctor {
        schema: SCHEMA,
        config_path: config_path.map(Path::to_path_buf),
        attached: attach.is_some(),
        effective: Vec::new(),
        unknown_keys: Vec::new(),
        unknown_env_vars: GossipConfig::unknown_env_vars(),
        refusal: None,
        report: None,
        confinement: None,
        persistence: None,
        warnings: Vec::new(),
        certificate: None,
        matrix: BTreeMap::new(),
    };
    let defaults = GossipConfig::default();
    // The file layer, parsed without the environment, so the two can be told apart below. The node
    // binary does the same in `load_from_file` and then applies the environment. The file's own keys
    // are kept too: they, not the values, say what the file set (ER46).
    let mut presence = Presence::from_env(|var| std::env::var(var).is_ok());
    let file_layer: GossipConfig = match config_path {
        Some(path) => {
            let parsed = std::fs::read_to_string(path).map_err(GossipError::Io).and_then(|text| {
                let (config, unknown) = GossipConfig::parse_file_text(&text)?;
                presence.file = file_keys(&text);
                d.unknown_keys = unknown;
                Ok(config)
            });
            match parsed {
                Ok(c) => c,
                Err(e) => {
                    d.refusal = Some(Refusal { stage: "load", field: path.display().to_string(), reason: e.to_string() });
                    return d;
                }
            }
        }
        None => defaults.clone(),
    };
    let mut cfg = file_layer.clone();
    if let Err(e) = cfg.apply_env_overrides() {
        d.refusal = Some(refusal("environment", &e));
        return d;
    }
    d.effective = effective_fields_present(&defaults, &file_layer, &cfg, &presence);
    // `validate()` is not called here: `preflight()` begins with it, as `start()` does, so calling it
    // twice printed its warnings twice (#665's review, D3). A configuration that fails it is refused
    // at the `preflight` stage, naming its field.
    d.persistence = cfg.persistence.as_ref().map(|p| inspect_persistence(&p.base_path));
    // Where the configuration gives the node no name of its own `preflight()` refuses, in its order.
    let node = match cfg.node_id().or_else(|_| NodeId::new(&cfg.bind_address, cfg.bind_port)) {
        Ok(n) => n,
        Err(e) => {
            d.refusal = Some(refusal("node", &e));
            return d;
        }
    };
    #[cfg(feature = "compliance")]
    d.warnings.extend(crate::agent::audit_start::no_memory(&cfg, &node).map(str::to_string));
    #[cfg(feature = "gateway")]
    d.warnings.extend(crate::agent::gateway_caller::issuer_of_another_node(&cfg, &node));
    #[cfg(feature = "tls")]
    if let Some(ends_ms) = cfg.tls.as_ref().and_then(|tls| mycelium_core::tls::configured_certificate_end(tls, &node)) {
        use crate::agent::renewal::{days_left, End};
        let now = mycelium_core::sim_seam::wall_now_ms();
        d.certificate = Some(CertificateEnd { state: End::at(ends_ms, now).as_str(), ends_ms, days_left: days_left(ends_ms, now) });
    }
    // Built, never started: no port and no directory — and no attachment, unless `run_attached` was given one, which
    // then runs as the embedder wrote it (a journal it opens is opened). The same `preflight()` and `profile_check()`
    // that `start()` runs, in its order; the report taken between them as `start()` takes it — except that `started`
    // reads false here, which the report records.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    if cfg.gateway_mint_call_mandates
        && let Some(p) = &mut d.persistence
    {
        p.issued_calls = crate::agent::call_journal::finding(&crate::agent::call_journal::path(&p.base_path, &node));
    }
    let agent = GossipAgent::new(node, cfg);
    let agent = match attach {
        Some(attach) => attach(agent),
        None => agent,
    };
    if let Err(e) = agent.preflight() {
        d.refusal = Some(refusal("preflight", &e));
    }
    d.warnings.extend(crate::agent::guarantee::may_need_memory(&agent.task_ctx).map(str::to_string));
    // `[authority]` (identity-and-lifecycle I0): what `start()` would attach from the declaration, set here in memory —
    // no journal or epochs opened, no task spawned; `preflight()` has checked the journal's path. The report reads the
    // journal and the epochs as `start()` would leave them.
    #[cfg(feature = "compliance")]
    if let Some(planned) = agent.task_ctx.declared_authority.get().cloned()
        && !agent.task_ctx.declared_attached.load(std::sync::atomic::Ordering::Acquire)
    {
        crate::agent::declared_authority::attach_for_report(&agent, &planned);
    }
    d.warnings.extend(crate::agent::gateway_caller::no_gateways_named(&agent.task_ctx));
    let report = agent.guarantee_report();
    d.confinement = Some(agent.confinement_report());
    if d.refusal.is_none()
        && let Err(e) = agent.profile_check(&report)
    {
        d.refusal = Some(refusal("profile", &e));
    }
    d.matrix = report.entries.iter().map(|e| (e.id, matrix_row(e.id))).collect();
    d.report = Some(report);
    d
}

/// Which keys each layer **set**, as opposed to which values differ (engineering review ER46): the file's keys,
/// flattened as the JSON form flattens a configuration, and the fields of every `GOSSIP_*` variable that is set
/// ([`GossipConfig::ENV_OVERRIDES`] — a set variable is applied, whatever its value).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Presence {
    /// The configuration file's keys, dotted (`persistence.base_path`, `egress_credentials[0].name`).
    pub file: BTreeSet<String>,
    /// The fields an environment variable that is set overrides (`bind_port`, `egress_credentials`).
    pub env: BTreeSet<String>,
}

impl Presence {
    /// The fields of the `GOSSIP_*` variables `is_set` says are set; the file's keys empty.
    pub fn from_env(is_set: impl Fn(&str) -> bool) -> Self {
        let env = GossipConfig::ENV_OVERRIDES.iter().filter(|(var, _)| is_set(var)).map(|(_, field)| (*field).to_string()).collect();
        Presence { file: BTreeSet::new(), env }
    }
}

/// The keys a configuration file's text sets, flattened as [`effective_fields`] flattens the JSON form: a table's
/// keys dotted, an array of tables indexed (`[0]`), any other value a leaf. Empty when the text does not parse.
pub fn file_keys(text: &str) -> BTreeSet<String> {
    fn walk(prefix: &str, v: &toml::Value, out: &mut BTreeSet<String>) {
        match v {
            toml::Value::Table(t) if !prefix.is_empty() && t.is_empty() => {
                out.insert(prefix.to_string());
            }
            toml::Value::Table(t) => {
                for (k, v) in t {
                    walk(&if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") }, v, out);
                }
            }
            toml::Value::Array(a) if a.iter().any(toml::Value::is_table) => {
                for (i, x) in a.iter().enumerate() {
                    walk(&format!("{prefix}[{i}]"), x, out);
                }
            }
            _ => {
                out.insert(prefix.to_string());
            }
        }
    }
    let mut out = BTreeSet::new();
    if let Ok(v) = text.parse::<toml::Value>() {
        walk("", &v, &mut out);
    }
    out
}

/// Whether `key` lies on the same path as one of `set`: equal to it, under it (`persistence.base_path` under
/// `persistence`), or above it (a JSON leaf the file writes as a table).
fn covered(key: &str, set: &BTreeSet<String>) -> bool {
    let under = |a: &str, b: &str| a.len() > b.len() && a.starts_with(b) && matches!(a.as_bytes()[b.len()], b'.' | b'[');
    set.iter().any(|p| p == key || under(key, p) || under(p, key))
}

/// The effective fields of `env` with each one's source, by comparing the three layers' values only: a key whose
/// value differs between `env` and `file` came from the environment; between `file` and `defaults`, from the file;
/// otherwise it is the default. Flattened to dotted keys; a secret's value redacted. **It cannot see a layer that set
/// a field to the value it already had** — a file key at its default, an override equal to the file's value — and
/// calls that field the lower layer's; [`effective_fields_present`] with the layers' [`Presence`] can, and is what
/// [`run`] uses (ER46).
pub fn effective_fields(defaults: &GossipConfig, file: &GossipConfig, env: &GossipConfig) -> Vec<Field> {
    effective_fields_present(defaults, file, env, &Presence::default())
}

/// The effective fields of `env` with each one's source named by the layer that set it (engineering review ER46): the
/// environment when a set variable overrides the field ([`Presence::env`]), else the file when the file writes it
/// ([`Presence::file`]), else the default. A value that differs between layers is attributed as [`effective_fields`]
/// attributes it, so a layer the presence sets do not name is never hidden.
pub fn effective_fields_present(defaults: &GossipConfig, file: &GossipConfig, env: &GossipConfig, presence: &Presence) -> Vec<Field> {
    let layer = |c: &GossipConfig| -> BTreeMap<String, serde_json::Value> {
        let mut out = BTreeMap::new();
        if let Ok(v) = serde_json::to_value(c) {
            flatten("", &v, &mut out);
        }
        out
    };
    let (d, f, e) = (layer(defaults), layer(file), layer(env));
    let null = serde_json::Value::Null;
    e.iter()
        .map(|(key, value)| {
            let in_file = f.get(key).unwrap_or(&null);
            let in_default = d.get(key).unwrap_or(&null);
            let source = if covered(key, &presence.env) || value != in_file {
                Source::Env
            } else if covered(key, &presence.file) || in_file != in_default {
                Source::File
            } else {
                Source::Default
            };
            Field { key: key.clone(), value: redacted(key, value), source }
        })
        .collect()
}

/// The JSON form's schema id.
pub const SCHEMA: &str = "mycelium.doctor/1";

/// A key whose value is never shown: the gateway token, a `token` in either table, and a credential
/// binding's `value_env`, `value_file` and `username` — the names row L's `Debug` keeps out of every
/// print, kept out of this one too (#665's review, D5) — plus the generic spellings of a secret.
fn is_secret(key: &str) -> bool {
    if key == "gateway_auth_token" {
        return true;
    }
    matches!(
        key.rsplit('.').next().map(|s| s.trim_end_matches(|c: char| c == ']' || c.is_ascii_digit() || c == '[')),
        Some("token" | "value_env" | "value_file" | "username" | "password" | "secret" | "api_key" | "api_key_env")
    )
}

/// The value the JSON form carries: a secret collapses to `"set"`/`"unset"`; everything else is itself.
fn redacted(key: &str, v: &serde_json::Value) -> serde_json::Value {
    if is_secret(key) {
        return match v {
            serde_json::Value::Null => "unset".into(),
            serde_json::Value::String(s) if s.is_empty() => "unset".into(),
            _ => "set".into(),
        };
    }
    v.clone()
}

/// The text form of a value: a string quoted, an absent `Option` as `unset`, a secret as its marker bare.
fn render_value(key: &str, v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => "unset".into(),
        serde_json::Value::String(s) if is_secret(key) => s.clone(),
        serde_json::Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

fn flatten(prefix: &str, v: &serde_json::Value, out: &mut BTreeMap<String, serde_json::Value>) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, v) in m {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten(&key, v, out);
            }
        }
        serde_json::Value::Array(a) if a.iter().any(serde_json::Value::is_object) => {
            for (i, x) in a.iter().enumerate() {
                flatten(&format!("{prefix}[{i}]"), x, out);
            }
        }
        other => {
            out.insert(prefix.to_string(), other.clone());
        }
    }
}

fn refusal(stage: &'static str, e: &GossipError) -> Refusal {
    let field = match e {
        GossipError::InvalidField { field, .. } => (*field).to_string(),
        _ => "configuration".to_string(),
    };
    Refusal { stage, field, reason: e.to_string() }
}

fn inspect_persistence(base: &Path) -> Persistence {
    let meta = std::fs::metadata(base).ok();
    Persistence {
        base_path: base.to_path_buf(),
        exists: meta.is_some(),
        is_dir: meta.as_ref().is_some_and(|m| m.is_dir()),
        mode_readonly: meta.map(|m| m.permissions().readonly()),
        issued_calls: None,
    }
}

fn state_of(r: &Resolution) -> (&'static str, &'static str) {
    match r {
        Resolution::Enforced => ("enforced", ""),
        Resolution::NotConfigured { missing } => ("not_configured", missing),
        Resolution::NotInBuild { feature } => ("not_in_build", feature),
        Resolution::NotApplicable { because } => ("not_applicable", because),
        Resolution::NotVerifiableHere { evidence } => ("not_verifiable_here", evidence),
    }
}

impl Doctor {
    /// The text form: the verdict first, then the guarantees that are not enforced, the confinement
    /// report's unmet settings, the persistence directory as found, and the effective configuration.
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let _ = writeln!(s, "mycelium doctor — {}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(
            s,
            "configuration: {}",
            self.config_path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "defaults + environment (no file)".into())
        );
        if let Some(r) = &self.report {
            let _ = writeln!(s, "build features: {}", r.features.join(", "));
            if let Some(p) = &r.profile {
                let _ = writeln!(s, "profile: {} rev {}{}", p.name, p.revision, if p.selected { "" } else { " (none set: dev requires nothing)" });
            }
        }
        match &self.refusal {
            Some(r) => {
                let _ = writeln!(s, "start(): WOULD REFUSE at {} on `{}`:", r.stage, r.field);
                let _ = writeln!(s, "  {}", r.reason);
            }
            None => {
                let _ = writeln!(s, "start(): would start");
            }
        }
        #[cfg(feature = "tls")]
        if let Some(c) = self.certificate.as_ref().filter(|c| c.state != "ok") {
            let when = mycelium_core::tls::utc(c.ends_ms);
            let _ = if c.state == "ended" {
                writeln!(s, "certificate: ENDED {when}: no peer believes what this node signs. Renew it (`mycelium tls renew`)")
            } else {
                writeln!(s, "certificate: ends {when}, in {} days. Renew it (`mycelium tls renew`)", c.days_left)
            };
        }
        if let Some(r) = &self.report {
            let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
            for e in &r.entries {
                *counts.entry(state_of(&e.resolution).0).or_default() += 1;
            }
            let summary: Vec<String> = counts.iter().map(|(k, v)| format!("{k} {v}")).collect();
            let _ = writeln!(s, "guarantees: {}", summary.join(" · "));
            // What is met is named too, not only counted: a count says how many, not which.
            let enforced: Vec<&str> = r.entries.iter().filter(|e| state_of(&e.resolution).0 == "enforced").map(|e| e.id).collect();
            let _ = writeln!(s, "enforced: {}", if enforced.is_empty() { "none".to_string() } else { enforced.join(", ") });
            // Who holds each enforced one, grouped by its matrix row in the order the guarantees were named.
            let mut by_row: Vec<(&str, Vec<&str>)> = Vec::new();
            for id in &enforced {
                let row = matrix_row(id);
                match by_row.iter_mut().find(|(r, _)| *r == row) {
                    Some((_, ids)) => ids.push(id),
                    None => by_row.push((row, vec![id])),
                }
            }
            for (row, ids) in by_row {
                let _ = writeln!(s, "  enforced → matrix: {row}: {}", ids.join(", "));
            }
            if r.profile.as_ref().is_some_and(|p| p.name == "secure-multi-domain") && r.faces_no_partner() {
                // `doctor` builds a node from a file, which never has an edge or a client attached: say what
                // that means here rather than leave six `not_applicable` lines to be read as a pass. Over an
                // embedder's attachments (`run_attached`) the line is a fact about the node, not the doctor.
                let why = if self.attached { "" } else { " (doctor cannot see an edge or clients attached in code)" };
                let _ = writeln!(s, "federation: {}{why}", crate::agent::guarantee::FACES_NO_PARTNER);
            }
            for e in &r.entries {
                let (state, detail) = state_of(&e.resolution);
                if state != "enforced" {
                    let _ = writeln!(s, "  {}: {state} — {detail} → {} → matrix: {}", e.id, e.docs, matrix_row(e.id));
                }
            }
        }
        if !self.unknown_keys.is_empty() {
            let _ = writeln!(s, "unknown keys ({}, ignored — misspelt, or a newer release's): {}", self.unknown_keys.len(), self.unknown_keys.join(", "));
        }
        if !self.unknown_env_vars.is_empty() {
            let _ = writeln!(s, "unknown environment variables ({}, ignored — misspelt, or a newer release's): {}", self.unknown_env_vars.len(), self.unknown_env_vars.join(", "));
        }
        if let Some(c) = &self.confinement {
            let unmet = c.unmet();
            let _ = writeln!(s, "confinement: {}", if unmet.is_empty() { "every node-level setting met".to_string() } else { format!("unmet: {}", unmet.join(", ")) });
        }
        for w in &self.warnings {
            let _ = writeln!(s, "warning: {w}");
        }
        if let Some(p) = &self.persistence {
            let _ = writeln!(
                s,
                "persistence: {} — {}{}",
                p.base_path.display(),
                if !p.exists { "absent (doctor creates nothing it keeps — a probe file is created and removed to test writability; start() would)" } else if !p.is_dir { "exists and is not a directory (start() would refuse)" } else { "exists" },
                match p.mode_readonly { Some(true) => ", read-only by its mode bits", _ => "" }
            );
            if let Some(finding) = &p.issued_calls {
                let _ = writeln!(s, "  {finding}");
            }
        }
        let _ = writeln!(s, "effective configuration ({} fields):", self.effective.len());
        for f in &self.effective {
            let src = match f.source { Source::Default => "default", Source::File => "file", Source::Env => "env" };
            let _ = writeln!(s, "  {} = {}   # {src}", f.key, render_value(&f.key, &f.value));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_cfg(name: &str, body: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mycelium-doctor-{name}-{}.toml", std::process::id()));
        std::fs::write(&p, body).expect("write");
        p
    }

    /// X1's first exit: for a configuration `start()` refuses under `secure-single-domain`, `doctor`
    /// names the same unmet guarantees in the same words — shown by running both in one test.
    #[tokio::test]
    async fn doctor_names_the_refusal_start_would_give() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg("profile", &format!("bind_port = {port}\nprofile = \"secure-single-domain\"\n"));
        let d = run(Some(&path));
        let refusal = d.refusal.clone().expect("secure-single-domain over a bare configuration refuses");
        assert_eq!(refusal.stage, "profile", "{refusal:?}");
        assert!(refusal.reason.contains("requirement(s) unmet"), "{}", refusal.reason);
        let cfg = GossipConfig::load_from_file(&path).expect("loads");
        let node = NodeId::new(&cfg.bind_address, cfg.bind_port).expect("node");
        let agent = GossipAgent::new(node, cfg);
        let err = agent.start().await.expect_err("start refuses under the profile");
        assert_eq!(refusal.reason, err.to_string(), "doctor and start() say the same thing");
        assert!(d.report.is_some() && d.confinement.is_some(), "the report is still taken");
    }

    /// Y7's exit: `doctor` prints the federation family. Under `secure-multi-domain` over a bare
    /// configuration it names the profile and its revision, lists every `fed.*` id, and gives the same
    /// refusal `start()` would — including `fed.domain_enforced`, the one federation fact a
    /// configuration alone decides. The edge's and the clients' facts read `not_applicable`: they are
    /// code attachments, which a node `doctor` builds from a file never has. Seen failing first: the
    /// profile name was refused by `validate()` (stage `preflight`).
    #[tokio::test]
    async fn doctor_prints_the_federation_family_under_the_multi_domain_profile() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg("multi-domain", &format!("bind_port = {port}\nprofile = \"secure-multi-domain\"\n"));
        let d = run(Some(&path));
        let refusal = d.refusal.clone().expect("secure-multi-domain over a bare configuration refuses");
        assert_eq!(refusal.stage, "profile", "{refusal:?}");
        assert!(refusal.reason.contains("profile `secure-multi-domain` rev 5"), "{}", refusal.reason);
        assert!(refusal.reason.contains("[fed.domain_enforced: not_configured"), "{}", refusal.reason);
        let text = d.render();
        assert!(text.contains("profile: secure-multi-domain rev 5"), "{text}");
        for id in ["fed.domain_enforced", "fed.pinned", "fed.body_bound", "fed.partner_slots", "fed.caller_named",
                   "fed.catalogue_signed", "fed.partner_egress", "fed.partner_posture", "fed.non_merger", "fed.clock_agreement"] {
            assert!(text.contains(&format!("  {id}: ")), "{id} is printed: {text}");
        }
        assert!(text.contains("fed.pinned: not_applicable"), "{text}");
        assert!(text.contains("federation: this node faces no federation partner"), "said in one line: {text}");
        let cfg = GossipConfig::load_from_file(&path).expect("loads");
        let agent = GossipAgent::new(NodeId::new(&cfg.bind_address, cfg.bind_port).expect("node"), cfg);
        let err = agent.start().await.expect_err("start refuses under the profile");
        assert_eq!(refusal.reason, err.to_string(), "doctor and start() say the same thing");
    }

    /// Adopter-surface Y8: the doctor over a node an embedder builds sees what it attaches in code. Over the same
    /// file, `run` reads the client-side `fed.*` guarantees `not_applicable` — a node from a file has no client —
    /// and `run_attached`, given the attachment the program makes, reads them as that client makes them: here
    /// unpinned, so `fed.pinned` is `not_configured` and the profile refuses naming it, as that program's `start()`
    /// would. Seen failing first with `run_inner` ignoring `attach` (`fed.pinned` read `not_applicable`).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn the_doctor_over_an_attached_node_reads_its_attachments_and_starts_refusal() {
        use crate::federation::{client::{FederationClient, GatewayEndpoint}, DomainId};
        let port = crate::test_util::alloc_port();
        let path = write_cfg("attached", &format!("bind_port = {port}\nprofile = \"secure-multi-domain\"\n"));
        let client = || std::sync::Arc::new(FederationClient::new(
            DomainId::new("a.example").unwrap(), "node:x", ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
            crate::federation::PartnerTrust::new(DomainId::new("b.example").unwrap(), ed25519_dalek::SigningKey::from_bytes(&[90; 32]).verifying_key().to_bytes()), vec![GatewayEndpoint { id: "b#0".into(), base_url: "https://127.0.0.1:1".into() }],
            1, std::time::Duration::from_secs(60),
        ).unwrap());
        let state = |d: &Doctor, id: &str| d.report.as_ref().and_then(|r| r.entry(id)).map(|e| state_of(&e.resolution).0);
        let plain = run(Some(&path));
        assert!(!plain.attached);
        assert_eq!(state(&plain, "fed.pinned"), Some("not_applicable"));
        assert!(plain.render().contains("doctor cannot see an edge or clients attached in code"));
        let attached = run_attached(Some(&path), |agent| agent.with_federation_clients([client()]));
        assert!(attached.attached);
        assert_eq!(state(&attached, "fed.pinned"), Some("not_configured"), "the doctor reads the attached client");
        let refusal = attached.refusal.clone().expect("an unpinned client under the profile refuses");
        assert!(refusal.reason.contains("fed.pinned: not_configured"), "{}", refusal.reason);
        assert!(!attached.render().contains("doctor cannot see"), "the doctor no longer says it cannot see attachments");
        // The same node, started: the same refusal in the same words.
        let cfg = GossipConfig::load_from_file(&path).expect("loads");
        let agent = GossipAgent::new(NodeId::new(&cfg.bind_address, cfg.bind_port).expect("node"), cfg).with_federation_clients([client()]);
        let err = agent.start().await.expect_err("start refuses under the profile");
        assert_eq!(refusal.reason, err.to_string(), "doctor and the embedder's start() say the same thing");
    }

    /// X1's second exit: a table a build cannot enforce is reported as `start()` reports it — the
    /// v2.18.1 refusal naming the feature — without starting. Runs in the default build, which has
    /// `gateway` and not `compliance`.
    #[cfg(all(feature = "gateway", not(feature = "compliance")))]
    #[tokio::test]
    async fn a_table_this_build_cannot_enforce_is_a_refusal_naming_the_feature() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg("tokens", &format!("bind_port = {port}\n[[gateway_scoped_tokens]]\ntoken = \"t\"\nscopes = [\"kv:read\"]\n"));
        let d = run(Some(&path));
        let r = d.refusal.clone().expect("a token table without compliance refuses");
        assert_eq!(r.stage, "preflight", "{r:?}");
        assert_eq!(r.field, "gateway_scoped_tokens");
        assert!(r.reason.contains("`compliance` feature"), "{}", r.reason);
        assert!(d.report.is_some(), "the report is still taken after a preflight refusal");
    }

    /// Identity-and-lifecycle I0: over a configuration with `[authority]` the doctor reports what `start()` would
    /// attach — the evaluator, the provider's enforcement, the execution authority with its durable epochs, and the
    /// journal — and opens neither the journal nor the epochs. A journal path `start()` could not open is the refusal
    /// `start()` would give (#733's review, finding 4). Seen failing first: with `attach` skipped in the doctor, every
    /// `ae.*` and `prov.enforcement` read `not_configured`; without the path check, a directory as the journal read
    /// `enforced`.
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn the_doctor_reports_what_authority_would_attach_and_opens_no_journal() {
        let port = crate::test_util::alloc_port();
        let dir = std::env::temp_dir().join(format!("mycelium-doctor-authority-{port}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("units")).unwrap();
        std::fs::write(dir.join("units/purchaser.toml"), include_str!("../templates/governed-call/units/purchaser.toml")).unwrap();
        let journal = dir.join("evidence.log");
        let body = |journal: &std::path::Path| {
            format!(
                "bind_port = {port}\nhttp_port = {}\n[tls]\nauto_cert_dir = \"{}\"\n[persistence]\nbase_path = \"{}\"\n[authority]\ndeclarations = \"{}\"\nunit = \"purchaser\"\njournal = \"{}\"\n",
                crate::test_util::alloc_port(),
                dir.join("tls").display(),
                dir.join("persist").display(),
                dir.join("units").display(),
                journal.display()
            )
        };
        let path = write_cfg("authority", &body(&journal));
        let d = run(Some(&path));
        if std::env::var_os("GOSSIP_PROFILE").is_none() {
            assert!(d.refusal.is_none(), "{:?}", d.refusal);
        }
        let report = d.report.clone().expect("a report");
        for id in ["ae.authorised_at_seam", "ae.recorded_before_dispatch", "prov.enforcement", "authz.execution_authority", "authz.durable_epochs"] {
            let e = report.entries.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("{id} reported"));
            assert!(matches!(e.resolution, Resolution::Enforced), "{id}: {:?}", e.resolution);
        }
        assert!(!journal.exists(), "the doctor opens no journal");
        assert!(!dir.join("persist").exists(), "and no epochs: nothing under the persistence directory");
        // A journal path that is a directory: `start()` could not open it, so the doctor says so.
        std::fs::create_dir_all(dir.join("journal-dir")).unwrap();
        let r = run(Some(&write_cfg("authority-dir", &body(&dir.join("journal-dir"))))).refusal.expect("an unopenable journal is refused");
        assert!(r.reason.contains("is a directory"), "{}", r.reason);
        // A journal that does not exist yet under a directory this process cannot write — `start()` could not create
        // it, so neither does the doctor say it would (`readonly()` on the file alone saw nothing to refuse).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = dir.join("locked");
            std::fs::create_dir_all(&locked).unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
            let r = run(Some(&write_cfg("authority-locked", &body(&locked.join("sub").join("evidence.log"))))).refusal.expect("an unwritable parent is refused");
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(r.reason.contains("cannot hold it"), "{}", r.reason);
        }
        // An epochs journal that exists and does not read: `start()` would refuse to open it, so `authz.durable_epochs`
        // is not reported enforced.
        let node = std::fs::read_to_string(&path).unwrap();
        let bound: u16 = node.lines().find_map(|l| l.strip_prefix("bind_port = ")).unwrap().trim().parse().unwrap();
        let epochs = dir.join("persist").join(format!("127.0.0.1:{bound}")).join("authority").join("epochs.journal");
        std::fs::create_dir_all(epochs.parent().unwrap()).unwrap();
        let j = crate::agent::journal::Journal::open(&epochs, "mandate/epochs").unwrap();
        j.append(b"not an epoch entry".to_vec()).await.unwrap();
        drop(j);
        let r = run(Some(&path)).refusal.expect("an unreadable epochs journal is refused");
        assert!(r.reason.contains("epochs") && r.reason.contains("does not read"), "{}", r.reason);
        std::fs::remove_dir_all(dir.join("persist")).unwrap();
        // An undeclared unit is the refusal `start()` would give, at the same stage.
        let bad = write_cfg("authority-bad", &std::fs::read_to_string(&path).unwrap().replace("unit = \"purchaser\"", "unit = \"nobody\""));
        let r = run(Some(&bad)).refusal.expect("refused");
        assert_eq!((r.stage, r.field.as_str()), ("preflight", "authority"), "{r:?}");
        assert!(r.reason.contains("no unit in"), "{}", r.reason);
    }

    /// **A node whose grant journals Mycelium 2.x wrote does not start, and the doctor says so first**: the file is named, with
    /// what to do, each of the two on its own, through both doors, and is left as it was. The same directory with 3.0's entries,
    /// with an entry nothing understands, or empty, is no refusal of this kind.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn a_grant_journal_of_2_x_refuses_the_start_and_the_doctor_names_it() {
        let port = crate::test_util::alloc_port();
        let root = std::env::temp_dir().join(format!("mycelium-doctor-grant-journals-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        let grants = root.join(format!("127.0.0.1:{port}")).join("grants");
        std::fs::create_dir_all(&grants).unwrap();
        let journal = |entries: &[&str]| entries.iter().flat_map(|e| crate::agent::journal::frame(e.as_bytes()).unwrap()).collect::<Vec<u8>>();
        let laid_out_by_2_x = |entries: &[&str]| entries.iter().flat_map(|e| [&(e.len() as u32).to_le_bytes()[..], e.as_bytes()].concat()).collect::<Vec<u8>>();
        let used = include_str!("../tests/fixtures/grant-use-journal/2.x.jsonl").lines().next().unwrap();
        let answered = r#"{"e":"answered","key":"grant/node:127.0.0.1:7000/r1","answer":"issued","until_ms":1794872800000,"at_ms":1794700000000}"#;
        let ours = include_str!("../tests/fixtures/grant-use-journal/entries.jsonl").lines().next().unwrap();
        let path = write_cfg("grant-journals", &format!("bind_port = {port}\n[persistence]\nbase_path = \"{}\"\n", root.display()));
        let agent = || {
            let cfg = GossipConfig::load_from_file(&path).expect("loads");
            GossipAgent::new(NodeId::new(&cfg.bind_address, cfg.bind_port).expect("node"), cfg)
        };
        // As 2.x wrote it, and behind an entry of 3.0's: one of 2.x anywhere in it is enough.
        for (file, written) in [
            ("uses.journal", laid_out_by_2_x(&[used])), ("decisions.journal", laid_out_by_2_x(&[answered, answered])),
            ("uses.journal", journal(&[ours, used])), ("decisions.journal", journal(&[ours, answered])),
        ] {
            std::fs::write(grants.join(file), &written).unwrap();
            let refusal = run(Some(&path)).refusal.unwrap_or_else(|| panic!("{file}: the doctor names no refusal"));
            assert_eq!((refusal.stage, refusal.field.as_str()), ("preflight", "persistence"), "{refusal:?}");
            for says in [grants.join(file).display().to_string().as_str(), "§280", "keep the certificates", root.join(format!("127.0.0.1:{port}")).display().to_string().as_str()] {
                assert!(refusal.reason.contains(says), "{file}: {says:?} is not in {}", refusal.reason);
            }
            assert_eq!(run_attached(Some(&path), |a| a).refusal.as_ref(), Some(&refusal), "both doors say the same thing");
            let a = agent();
            let err = a.start().await.expect_err("STARTED over a journal of 2.x");
            a.shutdown().await;
            assert_eq!(refusal.reason, err.to_string());
            assert_eq!(std::fs::read(grants.join(file)).unwrap(), written, "left as it was");
            std::fs::remove_file(grants.join(file)).unwrap();
        }
        // An entry of a later form, or of a kind this version does not know: the uses it records count, so the node is not to
        // start without them.
        for later in [ours.replace("\"v\":3", "\"v\":4"), ours.replace("\"e\":\"used\"", "\"e\":\"lent\"")] {
            assert_ne!(later, ours);
            std::fs::write(grants.join("uses.journal"), journal(&[ours, &later])).unwrap();
            let refusal = run(Some(&path)).refusal.unwrap_or_else(|| panic!("the doctor passes over {later}"));
            assert!(refusal.reason.contains("a later version") && !refusal.reason.contains("Move "), "{refusal:?}");
            let a = agent();
            assert_eq!(refusal.reason, a.start().await.expect_err("STARTED over a journal of a later form").to_string());
            a.shutdown().await;
        }
        std::fs::remove_file(grants.join("uses.journal")).unwrap();
        // One that cannot be read: a directory in its place.
        std::fs::create_dir(grants.join("decisions.journal")).unwrap();
        let refusal = run(Some(&path)).refusal.expect("the doctor names a journal that cannot be read");
        assert!(refusal.reason.contains("decisions.journal") && refusal.reason.contains("cannot be read"), "{refusal:?}");
        let a = agent();
        assert_eq!(refusal.reason, a.start().await.expect_err("STARTED over a journal that cannot be read").to_string());
        a.shutdown().await;
        std::fs::remove_dir(grants.join("decisions.journal")).unwrap();
        for entries in [&[ours][..], &["not an entry"], &[]] {
            std::fs::write(grants.join("uses.journal"), journal(entries)).unwrap();
            let refusal = run(Some(&path)).refusal;
            assert!(refusal.as_ref().is_none_or(|r| !r.reason.contains("§280")), "{entries:?}: {refusal:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1074: an audit head journal (#995) holding an entry that does not read is the refusal `start()` would give —
    /// stage `preflight`, field `persistence`, `start()`'s words — through both doors (`run`, `run_attached`), and the
    /// file is left as it was. Without `[tls]` `start()` does not read the journal, so neither does the doctor; a
    /// journal that reads is no refusal. Seen failing first: before the read moved into `preflight()` the doctor
    /// reported no refusal over the corrupt journal that `start()` refused.
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn the_doctor_names_an_unreadable_audit_head_journal_and_opens_nothing() {
        let port = crate::test_util::alloc_port();
        let root = std::env::temp_dir().join(format!("mycelium-doctor-head-journal-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        let base = root.join("persist");
        let head = base.join(format!("127.0.0.1:{port}")).join("audit").join("head.journal");
        std::fs::create_dir_all(head.parent().unwrap()).unwrap();
        let frame = |body: &[u8]| crate::agent::journal::frame(body).unwrap();
        let corrupt = frame(b"not a head entry");
        std::fs::write(&head, &corrupt).unwrap();
        let tls = format!("[tls]\nauto_cert_dir = \"{}\"\n", root.join("tls").display());
        let persistence = format!("[persistence]\nbase_path = \"{}\"\n", base.display());
        let path = write_cfg("head-journal", &format!("bind_port = {port}\n{tls}{persistence}"));

        let refusal = run(Some(&path)).refusal.expect("an unreadable audit head journal is refused");
        assert_eq!((refusal.stage, refusal.field.as_str()), ("preflight", "persistence"), "{refusal:?}");
        assert!(refusal.reason.contains("audit head journal cannot be read"), "{}", refusal.reason);
        assert!(refusal.reason.contains(&head.display().to_string()) && refusal.reason.contains("entry 0"), "{}", refusal.reason);
        let attached = run_attached(Some(&path), |a| a).refusal.expect("the attached door refuses it too");
        assert_eq!(attached, refusal, "both doors say the same thing");
        assert_eq!(std::fs::read(&head).unwrap(), corrupt, "the doctor leaves the journal as it was");
        assert!(!root.join("tls").exists(), "and loads no identity");

        let cfg = GossipConfig::load_from_file(&path).expect("loads");
        let agent = GossipAgent::new(NodeId::new(&cfg.bind_address, cfg.bind_port).expect("node"), cfg);
        let err = agent.start().await.expect_err("start refuses the unreadable journal");
        assert_eq!(refusal.reason, err.to_string(), "doctor and start() say the same thing");
        agent.shutdown().await;
        assert_eq!(std::fs::read(&head).unwrap(), corrupt, "the refused start leaves it too");

        if std::env::var_os("GOSSIP_PROFILE").is_none() {
            // No `[tls]`: `start()` reads no head journal (it needs the node's identity), so the doctor names none.
            let bare = write_cfg("head-journal-no-tls", &format!("bind_port = {port}\n{persistence}"));
            assert!(run(Some(&bare)).refusal.is_none(), "without [tls] the journal is not read");
            // A journal that reads is no refusal.
            let entry = serde_json::json!({ "v": 1, "seq": 3, "hash": vec![0u8; 32] });
            std::fs::write(&head, frame(&serde_json::to_vec(&entry).unwrap())).unwrap();
            let d = run(Some(&path));
            assert!(d.refusal.is_none(), "{:?}", d.refusal);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// X1's third exit: a persistence directory that does not exist is reported, not created.
    #[tokio::test]
    async fn a_missing_persistence_directory_is_reported_and_not_created() {
        let port = crate::test_util::alloc_port();
        let dir = std::env::temp_dir().join(format!("mycelium-doctor-absent-{port}"));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_cfg("persist", &format!("bind_port = {port}\n[persistence]\nbase_path = \"{}\"\n", dir.display()));
        let d = run(Some(&path));
        let p = d.persistence.clone().expect("persistence configured");
        assert!(!p.exists && !p.is_dir && p.mode_readonly.is_none(), "{p:?}");
        assert!(!dir.exists(), "doctor creates nothing");
        if std::env::var_os("GOSSIP_PROFILE").is_none() {
            assert!(d.refusal.is_none(), "{:?}", d.refusal);
        }
        assert!(d.render().contains("absent (doctor creates nothing"));
    }

    /// The effective configuration: one field three ways — untouched, set by the file, set by the
    /// environment layer — each with its source named. The layers are built directly, since the
    /// crate's tests hold no lock over the process environment.
    #[test]
    fn the_effective_configuration_names_each_fields_source() {
        let defaults = GossipConfig::default();
        let mut file = defaults.clone();
        file.bind_port = 7001;
        let mut env = file.clone();
        env.http_port = Some(7002);
        let fields = effective_fields(&defaults, &file, &env);
        let src = |k: &str| fields.iter().find(|f| f.key == k).unwrap_or_else(|| panic!("no field {k}")).source;
        assert_eq!(src("bind_port"), Source::File);
        assert_eq!(src("http_port"), Source::Env);
        assert_eq!(src("bind_address"), Source::Default);
        assert_eq!(fields.iter().find(|f| f.key == "bind_port").unwrap().value, serde_json::json!(7001));
        assert_eq!(fields.iter().find(|f| f.key == "bind_address").unwrap().value, serde_json::json!("127.0.0.1"), "a string is a JSON string, not a quoted string");
    }

    /// Row L's names stay out of the print: a credential binding's `value_env`, `value_file` and
    /// `username` read `set`, in both forms (#665's review, D5).
    #[test]
    fn a_credential_bindings_source_names_are_redacted() {
        let defaults = GossipConfig::default();
        let with: GossipConfig = toml::from_str(
            "[[egress_credentials]]\nname = \"openai\"\nhost = \"api.openai.com\"\nform = \"bearer\"\nvalue_env = \"MY_SECRET_VAR\"\n",
        )
        .expect("parses");
        let fields = effective_fields(&defaults, &with, &with);
        let f = fields.iter().find(|f| f.key == "egress_credentials[0].value_env").expect("the field");
        assert_eq!(f.value, serde_json::json!("set"));
        assert!(!serde_json::to_string(&fields).unwrap().contains("MY_SECRET_VAR"));
        assert!(!fields.iter().map(|f| render_value(&f.key, &f.value)).collect::<String>().contains("MY_SECRET_VAR"));
    }

    /// The guarantees a configuration enforces are named, not only counted (a walk-through of tutorial 7: the reader
    /// could not see which were met; the summary prints only the states it holds, so `enforced 0` never appears).
    #[tokio::test]
    async fn doctor_names_what_it_enforces() {
        let port = crate::test_util::alloc_port();
        let http = crate::test_util::alloc_port();
        let path = write_cfg("named-enforced", &format!(
            "bind_port = {port}\nhttp_port = {http}\n[[gateway_named_tokens]]\nname = \"a\"\ntoken = \"a-token\"\nscopes = [\"kv:read\"]\n"));
        let d = run(Some(&path));
        let text = d.render();
        let line = text.lines().find(|l| l.starts_with("enforced: ")).unwrap_or_else(|| panic!("an `enforced:` line: {text}"));
        let named: Vec<&str> = line["enforced: ".len()..].split(", ").filter(|id| *id != "none").collect();
        let counted = d.report.as_ref().expect("a report").entries.iter().filter(|e| state_of(&e.resolution).0 == "enforced").count();
        assert_eq!(named.len(), counted, "every enforced guarantee is named, and only those: {line}");
        // A named-token table is enforced only where `compliance` is built (v2.18.1).
        #[cfg(feature = "compliance")]
        assert!(named.contains(&"gw.token_tables"), "{line}");
    }

    /// `gateway_a2a` read as `start()` reads it, though the doctor mounts nothing: in an `a2a` build `a2a.admission` is
    /// applicable (open, with no evaluator); in a build without `a2a` the doctor gives `start()`'s refusal, naming the
    /// field.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn doctor_reads_the_a2a_switch_as_start_does() {
        let port = crate::test_util::alloc_port();
        let http = crate::test_util::alloc_port();
        let path = write_cfg("a2a-switch", &format!("bind_port = {port}\nhttp_port = {http}\ngateway_a2a = true\n"));
        let d = run(Some(&path));
        #[cfg(feature = "a2a")]
        {
            assert!(d.refusal.is_none(), "{:?}", d.refusal);
            let e = d.report.as_ref().expect("a report").entry("a2a.admission").expect("a2a.admission");
            assert_eq!(state_of(&e.resolution).0, "not_configured", "{:?}", e.resolution);
        }
        #[cfg(not(feature = "a2a"))]
        {
            let r = d.refusal.expect("refused, as start() refuses");
            assert_eq!((r.stage, r.field.as_str()), ("preflight", "gateway_a2a"), "{r:?}");
        }
    }

    /// What a node exposes and what it must remember, refused by the doctor as by the start, naming the field and the mode
    /// that waives it. Each is mended, and then the doctor says nothing of it.
    #[test]
    fn doctor_refuses_what_start_refuses_of_an_exposed_or_forgetful_node() {
        let port = crate::test_util::alloc_port();
        for (name, lines, field, says, mended) in [
            ("plain-bind", "bind_address = \"0.0.0.0\"", "tls", "allow_plaintext_mesh", "advertise_address = \"192.0.2.7\"\nallow_plaintext_mesh = true"),
            ("plain-peer", "bootstrap_peers = [\"192.0.2.9:7946\"]", "tls", "GOSSIP_TLS_CERT_PEM", "allow_plaintext_mesh = true"),
            ("nameless", "bind_address = \"0.0.0.0\"\nallow_plaintext_mesh = true", "advertise_address", "GOSSIP_ADVERTISE_ADDRESS", "advertise_address = \"192.0.2.7\""),
            // A build without `consensus` refuses the setting itself (`mycelium-gateway-free-tests/tests/gated_settings.rs`).
            #[cfg(feature = "consensus")]
            ("forgetful", "consensus_electorate = \"council\"", "persistence", "base_path", "[persistence]\nbase_path = \"/tmp/mycelium-doctor-memory\""),
        ] {
            let text = format!("bind_port = {port}\n{lines}\n");
            let r = run(Some(&write_cfg(name, &text))).refusal.unwrap_or_else(|| panic!("{name}: refused"));
            assert_eq!((r.stage, r.field.as_str()), ("preflight", field), "{name}: {r:?}");
            assert!(r.reason.contains(says), "{name}: {}", r.reason);
            let d = run(Some(&write_cfg(&format!("{name}-mended"), &format!("{text}{mended}\n"))));
            assert!(d.refusal.is_none(), "{name}, mended: {:?}", d.refusal);
        }
    }

    /// `gateway_a2a_default_skill` read as `start()` reads it: shown among the effective fields, from the file; refused
    /// at `preflight` naming the field where `/a2a` is not served (an `a2a` build) or cannot be (a build without it);
    /// beside the switch, accepted in an `a2a` build.
    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn doctor_reads_the_a2a_default_skill_as_start_does() {
        let (port, http) = (crate::test_util::alloc_port(), crate::test_util::alloc_port());
        let lone = write_cfg("a2a-default-lone", &format!(
            "bind_port = {port}\nhttp_port = {http}\ngateway_a2a_default_skill = \"depot/dispatch\"\n"));
        let d = run(Some(&lone));
        let f = d.effective.iter().find(|f| f.key == "gateway_a2a_default_skill").expect("an effective field");
        assert_eq!(f.value, serde_json::json!("depot/dispatch"), "{f:?}");
        if std::env::var_os("GOSSIP_GATEWAY_A2A_DEFAULT_SKILL").is_none() {
            assert_eq!(f.source, Source::File, "{f:?}");
        }
        let r = d.refusal.expect("refused, as start() refuses");
        assert_eq!((r.stage, r.field.as_str()), ("preflight", "gateway_a2a_default_skill"), "{r:?}");

        let paired = write_cfg("a2a-default-paired", &format!(
            "bind_port = {port}\nhttp_port = {http}\ngateway_a2a = true\ngateway_a2a_default_skill = \"depot/dispatch\"\n"));
        let d = run(Some(&paired));
        #[cfg(feature = "a2a")]
        assert!(d.refusal.is_none(), "{:?}", d.refusal);
        #[cfg(not(feature = "a2a"))]
        assert_eq!(d.refusal.map(|r| r.field), Some("gateway_a2a".to_string()), "the switch is refused first");
    }

    /// Every core guarantee names its row of the shared-responsibility matrix, once, and the table names nothing the
    /// catalogue lacks (adopter-surface Y10: `doctor` names the row; the page's copy is held equal by
    /// `scripts/check-pilot-kit.py`).
    #[test]
    fn every_core_guarantee_names_its_matrix_row() {
        let core: Vec<&str> = crate::agent::guarantee::core_guarantees().iter().map(|g| g.id).collect();
        let named: Vec<&str> = MATRIX_ROWS.iter().map(|(id, _)| *id).collect();
        for id in &core {
            assert_eq!(named.iter().filter(|n| *n == id).count(), 1, "`{id}` must have exactly one matrix row");
        }
        for id in &named {
            assert!(core.contains(id), "the matrix table names `{id}`, which is not a core guarantee");
        }
        assert!(MATRIX_ROWS.iter().all(|(_, row)| !row.is_empty()));
        assert_eq!(matrix_row("companion.something"), NO_MATRIX_ROW);
    }

    /// Each guarantee line `doctor` prints names its matrix row: a line for a guarantee not enforced ends with it, and
    /// every enforced one is listed under exactly one `enforced → matrix:` line naming its row. The JSON form carries
    /// the same row for every reported guarantee.
    #[tokio::test]
    async fn doctor_names_each_guarantees_matrix_row() {
        let port = crate::test_util::alloc_port();
        let http = crate::test_util::alloc_port();
        let path = write_cfg("matrix-rows", &format!(
            "bind_port = {port}\nhttp_port = {http}\n[[gateway_named_tokens]]\nname = \"a\"\ntoken = \"a-token\"\nscopes = [\"kv:read\"]\n"));
        let d = run(Some(&path));
        let text = d.render();
        let report = d.report.as_ref().expect("a report");
        for e in &report.entries {
            let row = matrix_row(e.id);
            if state_of(&e.resolution).0 == "enforced" {
                let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("  enforced → matrix: ")
                    && l.rsplit_once(": ").is_some_and(|(_, ids)| ids.split(", ").any(|i| i == e.id))).collect();
                assert_eq!(lines.len(), 1, "`{}` is enforced and listed under one matrix line: {text}", e.id);
                assert!(lines[0].starts_with(&format!("  enforced → matrix: {row}: ")), "{}", lines[0]);
            } else {
                let line = text.lines().find(|l| l.starts_with(&format!("  {}: ", e.id)))
                    .unwrap_or_else(|| panic!("a line for `{}`: {text}", e.id));
                assert!(line.ends_with(&format!(" → matrix: {row}")), "{line}");
            }
            assert_eq!(d.matrix.get(e.id), Some(&row), "the JSON form's row for `{}`", e.id);
        }
    }

    /// `deprecations.md` §221: the file's unknown keys are counted and named in both forms, and do not refuse the run.
    #[tokio::test]
    async fn doctor_names_the_files_unknown_keys() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg("unknown", &format!("bind_port = {port}\nswim_probe_intervall_ms = 5\n[egress]\nallow_hostz = []\n"));
        let d = run(Some(&path));
        assert_eq!(d.unknown_keys, ["egress.allow_hostz", "swim_probe_intervall_ms"]);
        if std::env::var_os("GOSSIP_PROFILE").is_none() {
            assert!(d.refusal.is_none(), "an unknown key refuses nothing: {:?}", d.refusal);
        }
        let text = d.render();
        assert!(text.contains("unknown keys (2, ignored"), "{text}");
        assert!(text.contains("egress.allow_hostz, swim_probe_intervall_ms"), "{text}");
        let json = serde_json::to_value(&d).expect("json");
        assert_eq!(json["unknown_keys"], serde_json::json!(["egress.allow_hostz", "swim_probe_intervall_ms"]));
        let clean = write_cfg("known", &format!("bind_port = {port}\n"));
        assert!(run(Some(&clean)).unknown_keys.is_empty(), "a correct file names none");
        assert!(!run(Some(&clean)).render().contains("unknown keys"), "and prints no line");
    }

    /// `deprecations.md` §221, the environment half: the run reports what `GossipConfig::unknown_env_vars` finds in this
    /// process's environment, and both forms name each variable. (The environment is not set here — this crate's tests
    /// do not write it; `tests/cli_json.rs`' `doctor_names_an_unknown_gossip_env_var` sets one in the child.)
    #[tokio::test]
    async fn doctor_names_the_unknown_env_vars() {
        let port = crate::test_util::alloc_port();
        let clean = write_cfg("env-known", &format!("bind_port = {port}\n"));
        let mut d = run(Some(&clean));
        assert_eq!(d.unknown_env_vars, GossipConfig::unknown_env_vars(), "the run reads the process's environment");
        d.unknown_env_vars = vec!["GOSSIP_BIND_PROT".into(), "GOSSIP_FANOUTT".into()];
        let text = d.render();
        assert!(text.contains("unknown environment variables (2, ignored — misspelt, or a newer release's): GOSSIP_BIND_PROT, GOSSIP_FANOUTT"), "{text}");
        let json = serde_json::to_value(&d).expect("json");
        assert_eq!(json["unknown_env_vars"], serde_json::json!(["GOSSIP_BIND_PROT", "GOSSIP_FANOUTT"]));
        d.unknown_env_vars.clear();
        assert!(!d.render().contains("unknown environment variables"), "none, no line");
    }

    /// **The known set cannot drift from the readers.** Every `"GOSSIP_…"` name a non-test source in the workspace
    /// spells out — the library crates (`src/`, `mycelium-core/`, every `mycelium-*/`), `examples/`, `benches/` and
    /// `templates/`, outside every `#[cfg(test)]` module block and no `*_tests.rs` or `tests/` file — is read by
    /// `apply_env_overrides` (`ENV_OVERRIDES`) or listed in `GossipConfig::ENV_READ_ELSEWHERE`, so
    /// `GossipConfig::unknown_env_vars` never reports a variable some reader consumes. A name built at run time cannot
    /// be checked and is refused here by its line: `"GOSSIP_{…}"`, a bare `"GOSSIP_"` (`concat!("GOSSIP_", "X")`,
    /// `format!("{}X", "GOSSIP_")`) and any use of `GossipConfig::ENV_PREFIX` — except where `config.rs` defines the
    /// prefix and filters by it. Not seen: a name split anywhere else (`"GOSS"`, `"IP_X"`). Seen failing first with a
    /// planted `std::env::var("GOSSIP_PLANTED_READER")` in `src/main.rs`, and (#984's review, M1 and M2) with each of
    /// `concat!("GOSSIP_", "X")`, `format!("{}X", "GOSSIP_")` and `format!("{}{}", GossipConfig::ENV_PREFIX, x)`
    /// planted in `src/main.rs`, and a planted reader placed after a `#[cfg(test)] mod tests { … }` block; and (round 2)
    /// with `#[cfg(test)] use std::fmt as _f;` followed by a production `pub mod planted_real {` holding a reader,
    /// which an attribute line followed by an item had marked as a test module.
    #[test]
    fn every_gossip_env_var_read_in_the_workspace_is_known() {
        /// Each line's net count of `{` minus `}` in code — outside string, raw-string, char literals and comments,
        /// which a test module's `'{'` or `"{x}"` would otherwise unbalance. A lifetime (`'a`) is not a char literal.
        fn brace_deltas(src: &str) -> Vec<i64> {
            let c: Vec<char> = src.chars().collect();
            let mut deltas = vec![0i64];
            let (mut i, mut block) = (0usize, 0usize);
            let at = |i: usize| c.get(i).copied().unwrap_or('\0');
            while i < c.len() {
                let ch = c[i];
                if ch == '\n' {
                    deltas.push(0);
                    i += 1;
                    continue;
                }
                let line = deltas.len() - 1;
                if block > 0 {
                    if ch == '*' && at(i + 1) == '/' { block -= 1; i += 2; } else if ch == '/' && at(i + 1) == '*' { block += 1; i += 2; } else { i += 1; }
                    continue;
                }
                match ch {
                    '/' if at(i + 1) == '/' => while i < c.len() && c[i] != '\n' { i += 1 },
                    '/' if at(i + 1) == '*' => { block = 1; i += 2; }
                    'r' if (at(i + 1) == '"' || at(i + 1) == '#') && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) => {
                        let mut j = i + 1;
                        let mut hashes = 0;
                        while at(j) == '#' { hashes += 1; j += 1; }
                        if at(j) != '"' { i += 1; continue; }
                        j += 1;
                        // To the closing quote followed by as many hashes; a newline inside still counts as a line.
                        loop {
                            if j >= c.len() { break; }
                            if c[j] == '\n' { deltas.push(0); }
                            if c[j] == '"' && (1..=hashes).all(|k| at(j + k) == '#') { j += 1 + hashes; break; }
                            j += 1;
                        }
                        i = j;
                    }
                    '"' => {
                        let mut j = i + 1;
                        while j < c.len() && c[j] != '"' {
                            if c[j] == '\\' { j += 1; }
                            if at(j) == '\n' { deltas.push(0); }
                            j += 1;
                        }
                        i = j + 1;
                    }
                    '\'' if at(i + 1) == '\\' => {
                        let mut j = i + 2;
                        while j < c.len() && c[j] != '\'' { j += 1; }
                        i = j + 1;
                    }
                    '\'' if at(i + 2) == '\'' => i += 3,
                    '{' => { deltas[line] += 1; i += 1; }
                    '}' => { deltas[line] -= 1; i += 1; }
                    _ => i += 1,
                }
            }
            deltas
        }
        /// The lines of `src` outside every `#[cfg(test)]` module block (`mod name {` to its closing brace, counted by
        /// [`brace_deltas`]), numbered from 1. Production code after a test module is kept; a `mod tests;` line skips
        /// nothing (its file is a `tests.rs` or `*_tests.rs`, which the walk leaves out). `None` when the file ends
        /// inside a skipped block, so a miscount fails the test loudly rather than dropping the rest of the file.
        fn production_lines(src: &str) -> Option<Vec<(usize, &str)>> {
            let deltas = brace_deltas(src);
            let (mut out, mut depth, mut cfg_test) = (Vec::new(), 0i64, false);
            for (i, line) in src.lines().enumerate() {
                let d = deltas.get(i).copied().unwrap_or(0);
                let t = line.trim();
                if depth > 0 {
                    depth += d;
                    continue;
                }
                // A module block under `#[cfg(test)]`: the attribute on the line before (attributes and comments
                // between allowed), or on the same line. An attribute followed by an item on its own line
                // (`#[cfg(test)] use x;`) applies to that item alone and leaves the next line production code.
                let is_mod = |s: &str| (s.starts_with("mod ") || s.starts_with("pub mod ")) && s.ends_with('{');
                let inline = t.strip_prefix("#[cfg(test)]").map(str::trim_start).filter(|r| !r.is_empty());
                if (cfg_test && is_mod(t)) || inline.is_some_and(is_mod) {
                    depth = d;
                    cfg_test = false;
                    continue;
                }
                if t == "#[cfg(test)]" {
                    cfg_test = true;
                } else if !(t.is_empty() || t.starts_with("#[") || t.starts_with("//")) {
                    cfg_test = false;
                }
                out.push((i + 1, line));
            }
            (depth == 0).then_some(out)
        }
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for e in entries.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    if !matches!(name.as_str(), "tests" | "target" | "node_modules" | ".git") {
                        walk(&p, out);
                    }
                } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
                    out.push(p);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut roots: Vec<PathBuf> = ["src", "examples", "benches", "templates"].iter().map(|d| root.join(d)).collect();
        for e in std::fs::read_dir(root).expect("the workspace root").flatten() {
            if e.file_name().to_string_lossy().starts_with("mycelium-") && e.path().is_dir() {
                roots.push(e.path());
            }
        }
        let mut files = Vec::new();
        for r in &roots {
            walk(r, &mut files);
        }
        assert!(files.iter().any(|f| f.ends_with("mycelium-core/src/config.rs")), "the scan reaches the core's config");
        assert!(files.iter().any(|f| f.ends_with("src/main.rs")), "the scan reaches the binary");
        let (mut unknown, mut dynamic, mut seen) = (Vec::new(), Vec::new(), BTreeSet::new());
        for f in &files {
            let Ok(src) = std::fs::read_to_string(f) else { continue };
            let rel = f.strip_prefix(root).unwrap_or(f).display().to_string();
            let is_config = rel == "mycelium-core/src/config.rs";
            let Some(lines) = production_lines(&src) else {
                dynamic.push(format!("{rel}: ends inside a #[cfg(test)] module by brace count; teach production_lines"));
                continue;
            };
            for (n, line) in lines {
                let t = line.trim_start();
                if t.starts_with("//") {
                    continue; // prose: a name in a comment reads nothing
                }
                let at = format!("{rel}:{n}");
                // The prefix on its own, or the constant that holds it, builds a name the scan cannot read: refused,
                // except where `config.rs` defines the prefix and filters by it.
                if line.contains("ENV_PREFIX")
                    && !(is_config && (t.starts_with("pub const ENV_PREFIX") || t.contains("starts_with(Self::ENV_PREFIX)")))
                {
                    dynamic.push(format!("{at}: ENV_PREFIX"));
                }
                for rest in line.split("\"GOSSIP_").skip(1) {
                    let len = rest.find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).unwrap_or(rest.len());
                    match rest[len..].chars().next() {
                        Some('"') if len > 0 => {
                            let var = format!("GOSSIP_{}", &rest[..len]);
                            // A removed setting's variable is read to be refused by name, never warned about.
                            let removed = GossipConfig::REMOVED_SETTINGS.iter().any(|(_, v, ..)| *v == var);
                            if !removed && !GossipConfig::is_known_env_var(&var) {
                                unknown.push(format!("{var} at {at}"));
                            }
                            seen.insert(var);
                        }
                        Some('"') if !(is_config && t.starts_with("pub const ENV_PREFIX")) => dynamic.push(format!("{at}: a bare \"GOSSIP_\"")),
                        Some('{') => dynamic.push(format!("{at}: \"GOSSIP_{{…}}\"")),
                        _ => {}
                    }
                }
            }
        }
        assert!(seen.contains("GOSSIP_BIND_PORT") && seen.contains("GOSSIP_RECORD_SEED"), "the scan sees the readers: {seen:?}");
        assert_eq!(unknown, Vec::<String>::new(), "a `GOSSIP_*` variable is read here but is in neither ENV_OVERRIDES nor ENV_READ_ELSEWHERE: add it to ENV_READ_ELSEWHERE (or to apply_env_overrides), or unknown_env_vars warns about a variable that is read");
        assert_eq!(dynamic, Vec::<String>::new(), "a `GOSSIP_*` name built at run time cannot be held to the known set");
        for var in GossipConfig::ENV_READ_ELSEWHERE {
            assert!(seen.contains(*var), "ENV_READ_ELSEWHERE lists {var}, which no source reads: remove it");
        }
    }

    /// A secret is shown as `set`, never its value — in the text and in the JSON form.
    #[tokio::test]
    async fn a_secret_is_shown_as_set_and_never_its_value() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg("secret", &format!("bind_port = {port}\ngateway_auth_token = \"hunter2-very-secret\"\n"));
        let d = run(Some(&path));
        let text = d.render();
        assert!(text.contains("gateway_auth_token = set"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
        let json = serde_json::to_string(&d).expect("json");
        assert!(!json.contains("hunter2"), "the JSON form redacts too");
        // `run(None)` reads the live environment (the node binary's own path); a shell that exports a
        // token is not a failure of this test.
        if std::env::var_os("GOSSIP_GATEWAY_AUTH_TOKEN").is_none() {
            let bare = run(None);
            assert!(bare.render().contains("gateway_auth_token = unset"), "{}", bare.render());
        }
    }

    /// ER46 (engineering review R25): a field the file sets is the file's, even when the value it sets is the
    /// default — the source is the layer that set it, not a comparison of values. Nested and array-of-table keys
    /// too, and a field the file leaves out stays `default` beside them. Seen failing first: every one read
    /// `default` while the source was found by comparing values.
    #[tokio::test]
    async fn a_field_the_file_sets_to_its_default_value_is_the_files() {
        let port = crate::test_util::alloc_port();
        let path = write_cfg(
            "file-default-value",
            &format!("bind_port = {port}\nbind_address = \"127.0.0.1\"\nmax_connections = 1024\n"),
        );
        let d = run(Some(&path));
        let src = |k: &str| d.effective.iter().find(|f| f.key == k).unwrap_or_else(|| panic!("no field {k}")).source;
        for (key, var) in [("bind_address", "GOSSIP_BIND_ADDRESS"), ("max_connections", "GOSSIP_MAX_CONNECTIONS")] {
            if std::env::var_os(var).is_none() {
                assert_eq!(src(key), Source::File, "{key} is written in the file, at its default value");
            }
        }
        if std::env::var_os("GOSSIP_DEFAULT_TTL").is_none() {
            assert_eq!(src("default_ttl"), Source::Default, "a field the file leaves out is the default's");
        }
    }

    /// ER46, the layers' presence directly: a set variable's field is the environment's even when its value equals the
    /// file's and the default; a file key is the file's at its default value, nested and indexed keys included; an
    /// unset variable attributes nothing. Without the process environment, so no test races another over it.
    #[test]
    fn the_source_is_the_layer_that_set_the_field_not_a_value_comparison() {
        let text = "bind_port = 7001\nmax_connections = 1024\n[[egress_credentials]]\nname = \"a\"\nhost = \"a.example\"\nform = \"bearer\"\nvalue_env = \"A\"\n";
        let file: GossipConfig = toml::from_str(text).expect("parses");
        let keys = file_keys(text);
        assert!(keys.contains("max_connections") && keys.contains("egress_credentials[0].value_env"), "{keys:?}");
        let presence = Presence { file: keys, ..Presence::from_env(|v| v == "GOSSIP_BIND_PORT" || v == "GOSSIP_HTTP_ADDR") };
        assert_eq!(presence.env, ["bind_port", "http_addr"].map(String::from).into_iter().collect());
        let defaults = GossipConfig::default();
        // The environment layer as `apply_env_overrides` would leave it: both variables set to the values already there.
        let env = file.clone();
        let fields = effective_fields_present(&defaults, &file, &env, &presence);
        let src = |k: &str| fields.iter().find(|f| f.key == k).unwrap_or_else(|| panic!("no field {k}")).source;
        assert_eq!(src("bind_port"), Source::Env, "an override equal to the file's value");
        assert_eq!(src("http_addr"), Source::Env, "an override equal to the default");
        assert_eq!(src("max_connections"), Source::File, "a file key at its default value");
        assert_eq!(src("egress_credentials[0].name"), Source::File);
        assert_eq!(src("default_ttl"), Source::Default);
        // The value-only reading cannot see either: it is kept for a caller with no presence, and says so.
        let by_value = effective_fields(&defaults, &file, &env);
        let by_value = |k: &str| by_value.iter().find(|f| f.key == k).unwrap().source;
        assert_eq!((by_value("bind_port"), by_value("max_connections")), (Source::File, Source::Default));
        assert!(file_keys("not = [valid").is_empty(), "text that does not parse names no key");
    }

    /// Every top-level field the configuration serialises has a row in `configuration.md` § The
    /// fields, so the effective configuration and the reference cannot drift apart unnoticed.
    #[test]
    fn every_top_level_field_is_in_the_configuration_reference_table() {
        let doc = include_str!("../docs/reference/configuration.md");
        let section = doc.split("## The fields").nth(1).expect("the fields section");
        let table = section.split("\n## ").next().unwrap_or(section);
        let documented: std::collections::BTreeSet<String> = table
            .lines()
            .filter(|l| l.starts_with("| "))
            .filter_map(|l| l.split('|').nth(1))
            .map(|c| c.trim().trim_matches('`').to_string())
            .filter(|c| c != "field" && !c.is_empty())
            .collect();
        let v = serde_json::to_value(GossipConfig::default()).expect("serialises");
        let keys: Vec<String> = v.as_object().expect("a table").keys().cloned().collect();
        let missing: Vec<&String> = keys.iter().filter(|k| !documented.contains(*k)).collect();
        assert!(missing.is_empty(), "fields with no row in configuration.md § The fields: {missing:?}");
    }
}
