//! The **guarantee registry** and the **startup report** — `docs/plans/guarantees-and-rule-catalogue.md`,
//! increment I1's guarantee half and increment I2.
//!
//! A *guarantee* is a claim the substrate can make for a deployment — *the gateway is not open*, *gossip
//! is authenticated*, *a decision is recorded before dispatch* — together with what it needs (a feature,
//! a setting, an attached component), where it is enforced, and **how this node can check it**. The
//! registry holds the descriptors; [`report`] resolves every one of them against this node, built and
//! configured as it is, into a [`GuaranteeReport`].
//!
//! # The two kinds, resolved differently (plan G4)
//!
//! A **node-enforced** guarantee resolves to one of four states: [`Resolution::Enforced`], or why not —
//! [`Resolution::NotConfigured`] (the setting or attachment is missing), [`Resolution::NotInBuild`] (the
//! feature that provides it is not compiled in), or [`Resolution::NotApplicable`] (the node's role makes
//! it moot, and the report says which role fact — a node with no gateway does not fail a gateway
//! guarantee, G10). An **external prerequisite** is what a node cannot see — network confinement, clock
//! sync — and resolves only to
//! [`Resolution::NotVerifiableHere`], listed as *unresolved* and never counted as met.
//!
//! The strongest sentence the report says is therefore **"node requirements satisfied"**
//! ([`GuaranteeReport::node_requirements_satisfied`]), never "deployment verified".
//!
//! # Why this exists
//!
//! Four settings were found in two days whose enforcing code sat behind a feature the build did not
//! have: parsed, validated, and ignored — an open gateway, plaintext gossip (plan §8). Each was a row
//! nobody had written: *this guarantee · needs this feature · nothing checks that at start*. The
//! report resolves every row by construction, so a setting that *vanishes* (a `#[cfg]`'d field under a
//! serde that tolerates unknown keys) or *lies* (a field present in every build whose consumers are
//! `#[cfg]`'d) reads `NotInBuild` here rather than silently nothing.
//!
//! # The lifecycle boundary (plan G13)
//!
//! `GossipAgent::start()` logs the report after validation and before admitting traffic, and marks the
//! boundary. An attachment made after it (`with_action_evaluator`, `with_evidence_journal`, …) is
//! counted (`GossipAgent::late_attachments`) and warned about: the logged report is stale from that
//! moment, [`report`] itself recomputes live. The report carries the digest of the configuration it was
//! computed over, so a stale one is detectable. Refusing a profile's unmet guarantees at this boundary
//! is increment I3; this increment only *states*.
//!
//! # Registering more (plan G11)
//!
//! A companion registers its own guarantees through `GossipAgent::register_guarantee` **before**
//! `start()`. A duplicate id is refused, a core id cannot be overridden, and a registration after the
//! boundary is refused — a requirement must not vanish with its registrar, nor arrive after the report
//! that would have shown it.

use std::sync::Arc;

use serde::Serialize;

use super::TaskCtx;
use crate::error::GossipError;

/// A stable guarantee id, `subsystem.name` — never a filename or a line number.
pub type GuaranteeId = &'static str;

/// Which of the two kinds a guarantee is (plan G4).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GuaranteeKind {
    /// This node can check it, and `start()` could refuse on it (I3).
    NodeEnforced,
    /// This node cannot see it; evidence lives in the deployment, never in this report.
    ExternalPrerequisite,
}

/// What a guarantee resolved to on this node, built and configured as it is.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Resolution {
    /// The check runs here.
    Enforced,
    /// The build could provide it; the setting or attachment named is missing.
    NotConfigured { missing: &'static str },
    /// The feature that provides it is not compiled into this build.
    NotInBuild { feature: &'static str },
    /// The node's role makes it moot — and this is the role fact, never a waiver (G10).
    NotApplicable { because: &'static str },
    /// Not verifiable from inside a node; this is where the evidence lives instead.
    NotVerifiableHere { evidence: &'static str },
}

impl Resolution {
    /// Whether a node-enforced guarantee counts as met — only `Enforced` does.
    pub fn is_enforced(&self) -> bool {
        matches!(self, Resolution::Enforced)
    }
    /// The variant name, for goldens that must not pin a reason string.
    pub fn state(&self) -> &'static str {
        match self {
            Resolution::Enforced => "enforced",
            Resolution::NotConfigured { .. } => "not_configured",
            Resolution::NotInBuild { .. } => "not_in_build",
            Resolution::NotApplicable { .. } => "not_applicable",
            Resolution::NotVerifiableHere { .. } => "not_verifiable_here",
        }
    }
}

/// How a guarantee is checked against a node: `applies` returns the role fact that makes it moot (or
/// `None` when it applies); `resolve` is consulted only when it applies.
type Applies = Arc<dyn Fn(&TaskCtx) -> Option<&'static str> + Send + Sync>;
type Resolve = Arc<dyn Fn(&TaskCtx) -> Resolution + Send + Sync>;

/// What a guarantee's check may read of the node: the effective configuration and whether the node has
/// passed its lifecycle boundary. A companion's guarantee usually reads its own state, captured in the
/// closure, and this for the configuration it depends on.
pub struct NodeView<'a> {
    ctx: &'a TaskCtx,
}

impl NodeView<'_> {
    /// The effective `GossipConfig`.
    pub fn config(&self) -> &crate::config::GossipConfig {
        &self.ctx.config
    }
    /// Whether `start()` has passed its boundary.
    pub fn started(&self) -> bool {
        self.ctx.started.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// One guarantee: the claim, what it needs, where it is enforced, and how a node checks it (plan G1).
///
/// Descriptors are **metadata plus a check**; they schedule nothing and enforce nothing themselves.
#[derive(Clone)]
pub struct GuaranteeDescriptor {
    /// Stable id, `subsystem.name`.
    pub id: GuaranteeId,
    /// Semantic revision — bumped when the *meaning* of the guarantee or its check changes.
    pub revision: u32,
    /// The owning subsystem.
    pub subsystem: &'static str,
    pub kind: GuaranteeKind,
    /// What the guarantee promises, in one sentence a reader of the report can act on.
    pub promise: &'static str,
    /// The features, settings and attachments it needs — prose, one line.
    pub needs: &'static str,
    /// Where it is enforced: the decision points (rule ids once I4 names them; symbols until then).
    pub enforcement_points: &'static [&'static str],
    /// Where to read more.
    pub docs: &'static str,
    /// The role predicate (G10): `Some(role fact)` when the guarantee does not apply to this node.
    pub(crate) applies: Applies,
    /// The check.
    pub(crate) resolve: Resolve,
}

impl GuaranteeDescriptor {
    /// A guarantee from outside the core set — a companion's. `applies` returns the role fact that
    /// makes the guarantee moot on this node, or `None`; `resolve` is consulted only when it applies.
    /// Register it with `GossipAgent::register_guarantee` before `start()`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: GuaranteeId,
        revision: u32,
        subsystem: &'static str,
        kind: GuaranteeKind,
        promise: &'static str,
        needs: &'static str,
        enforcement_points: &'static [&'static str],
        docs: &'static str,
        applies: impl Fn(&NodeView<'_>) -> Option<&'static str> + Send + Sync + 'static,
        resolve: impl Fn(&NodeView<'_>) -> Resolution + Send + Sync + 'static,
    ) -> Self {
        GuaranteeDescriptor {
            id, revision, subsystem, kind, promise, needs, enforcement_points, docs,
            applies: Arc::new(move |ctx: &TaskCtx| applies(&NodeView { ctx })),
            resolve: Arc::new(move |ctx: &TaskCtx| resolve(&NodeView { ctx })),
        }
    }
}

impl std::fmt::Debug for GuaranteeDescriptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuaranteeDescriptor")
            .field("id", &self.id)
            .field("revision", &self.revision)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// One guarantee as it resolved on this node.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct GuaranteeEntry {
    pub id: GuaranteeId,
    pub revision: u32,
    pub subsystem: &'static str,
    pub kind: GuaranteeKind,
    pub promise: &'static str,
    pub enforcement_points: &'static [&'static str],
    pub docs: &'static str,
    pub resolution: Resolution,
}

/// The schema id of the serialised report; a change to its shape is a new schema.
pub const REPORT_SCHEMA: &str = "mycelium.guarantees/1";

/// Every registered guarantee resolved against this node, with what it was computed over.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct GuaranteeReport {
    pub schema: &'static str,
    pub node_id: String,
    /// The crate version this node was built from.
    pub version: &'static str,
    /// The features compiled in, of the ones a guarantee can depend on.
    pub features: Vec<&'static str>,
    /// SHA-256 over the effective `GossipConfig`, so a report can be matched to the configuration it
    /// was computed over (G13). Attachments are not in it; see `started` and `late_attachments`.
    pub config_digest: String,
    /// Whether the node had passed its lifecycle boundary when this was computed.
    pub started: bool,
    /// Attachments made after the boundary — a non-zero count means the logged report is stale.
    pub late_attachments: u32,
    /// This node's own persisted audit records that did not verify at start, `[first seq, last seq]`
    /// — kept untouched and never sealed over (post-360 plan row Q). Absent when there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_unverified: Option<[u64; 2]>,
    /// The profile this node runs under (`dev` by default, said so), its revision and required set.
    pub profile: Option<ProfileRef>,
    pub entries: Vec<GuaranteeEntry>,
}

/// The profile a node was started under, as the report carries it (plan G12): its name and revision,
/// whether the configuration selected it (or `dev` applied by default), and the ids it requires.
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct ProfileRef {
    pub name: &'static str,
    pub revision: u32,
    /// `false` when no profile was configured and `dev` applies by default.
    pub selected: bool,
    pub required: Vec<GuaranteeId>,
}

/// A named, versioned set of required guarantee ids (plan G3, G12). A node started under it refuses
/// to start unless every id resolves `Enforced` or `NotApplicable` on that node (G5); an id the registry
/// does not hold refuses too — a requirement must not vanish with its registrar (G11).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: &'static str,
    /// Bumped when the required set changes; adding a requirement is a release note (G12).
    pub revision: u32,
    pub required: &'static [GuaranteeId],
    pub about: &'static str,
}

/// Nothing required. Said loudly in the report and the log: this is not a production profile.
pub const DEV: Profile = Profile {
    name: "dev",
    revision: 1,
    required: &[],
    about: "nothing required — a local demo or a development node; the report still says what is and is not enforced",
};

/// The readiness checklist's production set for one trust domain (plan G3): what a node fronting
/// agents must enforce before it is exposed. External prerequisites (network confinement, clock
/// sync) are not in it — they cannot be; the report lists them unresolved.
pub const SECURE_SINGLE_DOMAIN: Profile = Profile {
    name: "secure-single-domain",
    // Rev 2 (announced in v2.20.0, G12): `id.ca_key_off_node` — a node certificate issued off-node
    // (`mycelium tls issue`, `[tls] cert_pem` + `key_pem`) so the fleet CA's private key is on no
    // node — and `persist.unreadable_refused` (`persistence.on_unreadable = "refuse"`, the default).
    // Rev 1 could not require the first: until v2.20.0 the TLS init re-signed the node cert with
    // the CA key at every start and minted a CA where the key was absent.
    // Rev 3 (plan `post-360-hardening.md` row P1): `gw.exposed_closed`, with `gw.not_open` at rev 2.
    // Upgrade note: rev 3 refuses one node rev 2 admitted — a gateway whose only credential was a
    // blank `gateway_auth_token`, which `gw.not_open` rev 1 read as enforced (and which `validate()`
    // now refuses in every profile). Otherwise an open gateway already failed `gw.not_open`, and the
    // new id names the waiver (`gateway_allow_unauthenticated`) when a node sets it. G12 lets a MINOR
    // add it: a deployment meets it by configuration (a real secret; the opt-in unset).
    //
    // Rev 4 (plan row P2): `cons.safety_profile` — an exclusive outcome is decided only by an electorate
    // group (`consensus_require_electorate`). Met by configuration, so a MINOR may add it (G12).
    //
    // Rev 5 (plan row F2): `mesh.signed_writes` — unsigned and bare-signed KV frames refused. It resolves
    // on exactly what `mesh.tls` does (the `tls` build and `[tls]`), so rev 5 admits every node rev 4
    // admits; it is required by name so the report says the refusal is part of the profile.
    //
    // Rev 6 (SR1, `deprecations.md` §233): `gw.extra_routes_auth` — a route handed to the gateway answers
    // without a bearer only when declared public. It resolves on the credential model `gw.not_open` reads,
    // so rev 6 admits every node rev 5 admits; it is required by name so the report says it.
    //
    // Rev 7 (SR3, `deprecations.md` §234): the capability host's confinement — `host.component_bounded`,
    // `host.component_no_ambient`, `host.install_signed` — and the stem's activations, `stem.activation_confined` and
    // `stem.activation_egress`. Each reads not applicable on a node that attaches no host policy and no activation
    // assessor (an embedded node, the `mycelium` binary, a stem with no `[hosts]` and no `[[activation]]`), so rev 7
    // admits every such node rev 6 admits; a stem is met by configuration (`[hosts].fuel_per_call` where a non-operator
    // publisher is trusted, signed installs, a deadline of at most 60 s, confined activations), which G12 lets a MINOR
    // add. `host.os_bounded` is not required: it is an external prerequisite, never verifiable from inside the node.
    //
    // Rev 8 (#1076, `deprecations.md` §246): `host.install_namespaced` — a signed install only within its publisher's
    // binding (`[hosts].publisher_namespaces`). Since #1060 (§243) it resolves on exactly what `host.install_signed`
    // does (an unbound key provides nothing), so rev 8 admits every node rev 7 admits, and a node with no host policy
    // reads it not applicable; it is required by name so the report says a signed install is also a namespaced one.
    // `the_production_profiles_require_install_namespaced_and_refuse_no_node_rev7_admitted` fails if the two diverge.
    //
    // Rev 9: `prov.gateways_named` — another node's caller context counts for a client only where `gateways` names that
    // node. Met by configuration; a node that leaves `gateways` unset does not start under the profile.
    revision: 9,
    required: &[
        "mesh.tls",
        "mesh.signed_writes",
        "id.proofs_required",
        "gw.not_open",
        "gw.exposed_closed",
        "gw.extra_routes_auth",
        "gw.tls",
        "gw.caller_profile",
        "ae.authorised_at_seam",
        "ae.recorded_before_dispatch",
        "prov.enforcement",
        "prov.gateways_named",
        "a2a.admission",
        "authz.execution_authority",
        "authz.durable_epochs",
        "audit.chain",
        "egress.allow_list",
        "persist.configured",
        "persist.sync_mode",
        "persist.unreadable_refused",
        "id.ca_key_off_node",
        "cons.safety_profile",
        "host.component_bounded",
        "host.component_no_ambient",
        "host.install_signed",
        "host.install_namespaced",
        "stem.activation_confined",
        "stem.activation_egress",
    ],
    about: "a node fronting agents in one trust domain: authenticated transport and identity, a closed \
            HTTPS gateway, authority checked and recorded at the gateway and the provider, revocation \
            that survives a restart, a sealed audit chain, an egress allow-list, durable persistence, exclusive \
            outcomes decided only by an electorate group, and — where it hosts — capability components bounded, \
            without ambient authority and installed only when signed, and only within its publisher's binding, and stem \
            activations confined",
};

/// The production set for a node in one of several trust domains that federate (adopter-surface
/// Y7, D25): everything [`SECURE_SINGLE_DOMAIN`] requires, at its revision, and the federation family
/// this node can check — its domain profile enforced, and on each side it has, the partner pinned,
/// bodies bound, partner slots metered, the local caller named, catalogues signed and partner hosts on
/// the egress list. What only the partner could show — its posture, non-merger, clock agreement — is
/// listed by the report as `not_verifiable_here`, never required. A node that attaches neither an edge
/// nor a client reads the side-specific ones `not_applicable` (G10: a member that faces no partner).
///
/// Rev 1 (2026-10-26). It copies the single-domain set rather than naming it, so a change there is a
/// change here in the open: `the_multi_domain_profile_is_the_single_domain_set_and_the_family` fails
/// until this list and its revision move with it. Rev 2 (SR1, `deprecations.md` §233): the single-domain
/// set at its rev 6, which adds `gw.extra_routes_auth`. Rev 3 (SR3, `deprecations.md` §234): the single-domain set
/// at its rev 7, which adds the capability host's three `host.*` ids and the two `stem.activation_*` ids. Rev 4 (#1076,
/// `deprecations.md` §246): the single-domain set at its rev 8, which adds `host.install_namespaced`. Rev 5: at its rev 9, which
/// adds `prov.gateways_named`.
pub const SECURE_MULTI_DOMAIN: Profile = Profile {
    name: "secure-multi-domain",
    revision: 5,
    required: &[
        "mesh.tls",
        "mesh.signed_writes",
        "id.proofs_required",
        "gw.not_open",
        "gw.exposed_closed",
        "gw.extra_routes_auth",
        "gw.tls",
        "gw.caller_profile",
        "ae.authorised_at_seam",
        "ae.recorded_before_dispatch",
        "prov.enforcement",
        "prov.gateways_named",
        "a2a.admission",
        "authz.execution_authority",
        "authz.durable_epochs",
        "audit.chain",
        "egress.allow_list",
        "persist.configured",
        "persist.sync_mode",
        "persist.unreadable_refused",
        "id.ca_key_off_node",
        "cons.safety_profile",
        "host.component_bounded",
        "host.component_no_ambient",
        "host.install_signed",
        "host.install_namespaced",
        "stem.activation_confined",
        "stem.activation_egress",
        "fed.domain_enforced",
        "fed.pinned",
        "fed.body_bound",
        "fed.partner_slots",
        "fed.caller_named",
        "fed.catalogue_signed",
        "fed.partner_egress",
    ],
    about: "a node of one of several federating trust domains: everything `secure-single-domain` requires, and the \
            federation edge as this node can check it — the enforced domain profile, partners pinned, bodies bound, \
            partner slots metered, the local caller named, catalogues signed, partner hosts on the egress list; \
            nothing here makes the partner honest",
};

/// The profile named `name`, if it is one of [`crate::config::PROFILE_NAMES`].
pub fn profile_named(name: &str) -> Option<&'static Profile> {
    match name {
        "dev" => Some(&DEV),
        "secure-single-domain" => Some(&SECURE_SINGLE_DOMAIN),
        "secure-multi-domain" => Some(&SECURE_MULTI_DOMAIN),
        _ => None,
    }
}

/// The profile a configuration selects — `dev` when none is set (`validate()` refused unknown names).
pub(crate) fn selected_profile(cfg: &crate::config::GossipConfig) -> (&'static Profile, bool) {
    match cfg.profile.as_deref().and_then(profile_named) {
        Some(p) => (p, true),
        None => (&DEV, false),
    }
}

/// Why a profile refused to start a node: every required id that is not registered, and every one
/// that applies and did not resolve `Enforced`, with what is missing and where to read.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileRefusal {
    pub profile: &'static str,
    pub revision: u32,
    pub unknown: Vec<GuaranteeId>,
    /// `(id, state, what is missing or not in the build, docs)`.
    pub unmet: Vec<(GuaranteeId, &'static str, &'static str, &'static str)>,
}

impl std::fmt::Display for ProfileRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "profile `{}` rev {}: ", self.profile, self.revision)?;
        if !self.unknown.is_empty() {
            write!(f, "{} required guarantee(s) not registered on this node ({}) — a requirement does not vanish with its registrar; ", self.unknown.len(), self.unknown.join(", "))?;
        }
        if !self.unmet.is_empty() {
            write!(f, "{} requirement(s) unmet:", self.unmet.len())?;
            for (id, state, detail, docs) in &self.unmet {
                write!(f, " [{id}: {state} — {detail} → {docs}]")?;
            }
        }
        Ok(())
    }
}

/// Check a report against a profile (plan G5, G11). `Ok` means every required id is registered and
/// resolves `Enforced` or `NotApplicable`; an external prerequisite in a profile's set is a profile
/// bug and reads as unmet, because it can never be met from inside the node.
pub fn check(report: &GuaranteeReport, profile: &Profile) -> Result<(), ProfileRefusal> {
    let mut refusal = ProfileRefusal { profile: profile.name, revision: profile.revision, unknown: Vec::new(), unmet: Vec::new() };
    for id in profile.required {
        match report.entry(id) {
            None => refusal.unknown.push(id),
            Some(e) => match &e.resolution {
                Resolution::Enforced | Resolution::NotApplicable { .. } => {}
                Resolution::NotConfigured { missing } => refusal.unmet.push((e.id, "not_configured", missing, e.docs)),
                Resolution::NotInBuild { feature } => refusal.unmet.push((e.id, "not_in_build", feature, e.docs)),
                Resolution::NotVerifiableHere { evidence } => refusal.unmet.push((e.id, "not_verifiable_here", evidence, e.docs)),
            },
        }
    }
    if refusal.unknown.is_empty() && refusal.unmet.is_empty() { Ok(()) } else { Err(refusal) }
}

impl GuaranteeReport {
    /// Node-enforced guarantees that apply to this node and are not `Enforced`.
    pub fn unmet(&self) -> Vec<GuaranteeId> {
        self.entries
            .iter()
            .filter(|e| e.kind == GuaranteeKind::NodeEnforced)
            .filter(|e| !matches!(e.resolution, Resolution::Enforced | Resolution::NotApplicable { .. }))
            .map(|e| e.id)
            .collect()
    }
    /// External prerequisites that apply to this node — listed, never counted as met. One whose
    /// role predicate makes it moot (the federation family's on a node that faces no partner) is
    /// under [`Self::not_applicable`] instead.
    pub fn unresolved(&self) -> Vec<GuaranteeId> {
        self.entries
            .iter()
            .filter(|e| e.kind == GuaranteeKind::ExternalPrerequisite)
            .filter(|e| !matches!(e.resolution, Resolution::NotApplicable { .. }))
            .map(|e| e.id)
            .collect()
    }
    /// Guarantees that do not apply to this node's role, with the role fact.
    pub fn not_applicable(&self) -> Vec<(GuaranteeId, &'static str)> {
        self.entries
            .iter()
            .filter_map(|e| match e.resolution {
                Resolution::NotApplicable { because } => Some((e.id, because)),
                _ => None,
            })
            .collect()
    }
    /// Of the profile's required guarantees, those that apply and are not `Enforced` — what a
    /// profile refuses on. Empty when no profile is carried.
    pub fn required_unmet(&self) -> Vec<GuaranteeId> {
        let Some(p) = &self.profile else { return Vec::new() };
        self.unmet().into_iter().filter(|id| p.required.contains(id)).collect()
    }
    /// **The strongest thing this report says**: every guarantee the carried profile requires is
    /// enforced on this node, or does not apply to it. Under `dev` that is vacuously true, and the
    /// log says so. It is not "deployment verified" — [`Self::unresolved`] is what the node cannot
    /// see, and [`Self::unmet`] is everything else the node could enforce and does not.
    pub fn node_requirements_satisfied(&self) -> bool {
        self.required_unmet().is_empty()
    }
    /// Whether this node faces no federation partner — no edge and no client attached, so the
    /// side-specific `fed.*` guarantees do not apply (adopter-surface Y7). Under `secure-multi-domain`
    /// such a node starts on `fed.domain_enforced` alone, and the log and `doctor` say so in one line.
    pub fn faces_no_partner(&self) -> bool {
        self.entry("fed.catalogue_signed").is_some_and(|e| matches!(e.resolution, Resolution::NotApplicable { .. }))
    }
    /// The entry for `id`, if registered.
    pub fn entry(&self, id: &str) -> Option<&GuaranteeEntry> {
        self.entries.iter().find(|e| e.id == id)
    }
}

// ── The registry ────────────────────────────────────────────────────────────────────────────────

/// The guarantees every node registers at construction. Ids here cannot be overridden (G11).
pub(crate) fn core_ids() -> Vec<GuaranteeId> {
    core_guarantees().into_iter().map(|g| g.id).collect()
}

/// Register a guarantee from outside the core set — a companion's, before `start()`.
///
/// The boundary is read **under the registry's lock**: `start()` marks it and then reads the registry under this lock
/// (`report`), so a registration either lands before that read or sees the mark. Read before the lock, a registration
/// that saw the boundary unpassed could be pushed after the report was computed — accepted, and absent from the
/// startup report and the profile check (#1067).
pub(crate) fn register(ctx: &TaskCtx, desc: GuaranteeDescriptor) -> Result<(), GossipError> {
    let mut regs = ctx.guarantees.lock();
    if ctx.started.load(std::sync::atomic::Ordering::Acquire) {
        return Err(GossipError::InvalidField {
            field: "guarantee",
            reason: format!(
                "`{}` registered after start(): the startup report has already been computed and \
                 logged; register guarantees before the lifecycle boundary",
                desc.id
            ),
        });
    }
    if regs.iter().any(|g| g.id == desc.id) {
        let core = core_ids().contains(&desc.id);
        return Err(GossipError::InvalidField {
            field: "guarantee",
            reason: if core {
                format!("`{}` is a core guarantee and cannot be overridden by a registration", desc.id)
            } else {
                format!("`{}` is already registered; ids are unique", desc.id)
            },
        });
    }
    regs.push(desc);
    Ok(())
}

/// Resolve one guarantee **without** its role predicate — what the check says of this node's
/// configuration and attachments regardless of whether the role makes it moot. The confined-fleet
/// view uses it; the report never does.
/// The resolver runs outside the registry's lock, as in `report` (the lock-order table's row): a companion's resolver
/// is arbitrary code, and one that reads the node's report would deadlock under it (#1067).
pub(crate) fn resolve_ignoring_role(ctx: &TaskCtx, id: &str) -> Option<Resolution> {
    let resolve = ctx.guarantees.lock().iter().find(|g| g.id == id).map(|g| Arc::clone(&g.resolve));
    resolve.map(|r| r(ctx))
}

/// Resolve every registered guarantee against this node.
pub(crate) fn report(ctx: &TaskCtx) -> GuaranteeReport {
    use std::sync::atomic::Ordering;
    let descs: Vec<GuaranteeDescriptor> = ctx.guarantees.lock().clone();
    let entries = descs
        .iter()
        .map(|g| {
            let resolution = match (g.applies)(ctx) {
                Some(because) => Resolution::NotApplicable { because },
                None => (g.resolve)(ctx),
            };
            GuaranteeEntry {
                id: g.id,
                revision: g.revision,
                subsystem: g.subsystem,
                kind: g.kind,
                promise: g.promise,
                enforcement_points: g.enforcement_points,
                docs: g.docs,
                resolution,
            }
        })
        .collect();
    GuaranteeReport {
        schema: REPORT_SCHEMA,
        node_id: ctx.node_id.to_string(),
        version: env!("CARGO_PKG_VERSION"),
        features: compiled_features(),
        config_digest: config_digest(&ctx.config),
        started: ctx.started.load(Ordering::Acquire),
        late_attachments: ctx.late_attachments.load(Ordering::Relaxed),
        audit_unverified: {
            #[cfg(feature = "compliance")]
            { ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).unverified.map(|(a, b)| [a, b]) }
            #[cfg(not(feature = "compliance"))]
            { None }
        },
        profile: {
            let (p, selected) = selected_profile(&ctx.config);
            Some(ProfileRef { name: p.name, revision: p.revision, selected, required: p.required.to_vec() })
        },
        entries,
    }
}

/// The features a guarantee can depend on, as compiled into this build.
pub(crate) fn compiled_features() -> Vec<&'static str> {
    let mut v = Vec::new();
    if cfg!(feature = "gateway") { v.push("gateway"); }
    if cfg!(feature = "tls") { v.push("tls"); }
    if cfg!(feature = "compliance") { v.push("compliance"); }
    if cfg!(feature = "a2a") { v.push("a2a"); }
    if cfg!(feature = "consensus") { v.push("consensus"); }
    if cfg!(feature = "metrics") { v.push("metrics"); }
    if cfg!(feature = "otel") { v.push("otel"); }
    v
}

/// SHA-256 over the effective configuration (serde_json, field order is the struct's).
pub(crate) fn config_digest(cfg: &crate::config::GossipConfig) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(cfg).unwrap_or_default();
    let d = Sha256::digest(&bytes);
    let mut s = String::with_capacity(64);
    for b in d { s.push_str(&format!("{b:02x}")); }
    s
}

/// The warning a node logs at start when the fleet CA's private key is on it (or `start()` is about to
/// mint one here) and it was not explicitly started under the `dev` profile (post-360 plan row T).
pub(crate) const CA_KEY_ON_NODE_WARNING: &str = "the fleet CA's private key is on this node (`ca-key.pem` in \
    `auto_cert_dir`, the development default): one compromised host can then mint a certificate for every node \
    in the fleet, and key revocation cannot recover a stolen identity. Issue node certificates on a separate CA \
    host with `mycelium tls issue` and give this node `[tls] cert_pem` + `key_pem` \
    (docs/operations/cert-rotation.md); set `profile = \"dev\"` to accept this for development";

/// Whether `r` calls for [`CA_KEY_ON_NODE_WARNING`]: `id.ca_key_off_node` is unmet because of `[tls]`
/// itself (not because there is no TLS at all), and the node was not explicitly started as `dev`.
pub(crate) fn ca_key_on_node_warning(r: &GuaranteeReport) -> Option<&'static str> {
    let entry = r.entry("id.ca_key_off_node")?;
    let on_node = matches!(&entry.resolution, Resolution::NotConfigured { missing } if *missing != "[tls]");
    let explicit_dev = r.profile.as_ref().is_some_and(|p| p.name == "dev" && p.selected);
    (on_node && !explicit_dev).then_some(CA_KEY_ON_NODE_WARNING)
}

/// What the log and `doctor` say of a node under `secure-multi-domain` that faces no partner.
pub(crate) const FACES_NO_PARTNER: &str = "this node faces no federation partner — no edge and no client attached, so \
    the profile's side-specific `fed.*` guarantees do not apply and it is checked as a member on `fed.domain_enforced`; \
    an edge or clients attached after start() are ignored under this profile";

/// Log the report as one block — one line per entry, then the summary.
pub(crate) fn log_report(r: &GuaranteeReport) {
    if let Some(w) = ca_key_on_node_warning(r) {
        tracing::warn!(guarantee = "id.ca_key_off_node", "{w}");
    }
    for e in &r.entries {
        tracing::info!(
            guarantee = e.id, kind = ?e.kind, state = e.resolution.state(),
            detail = ?detail(&e.resolution), "guarantee"
        );
    }
    if let Some(p) = &r.profile {
        if p.name == "dev" {
            tracing::warn!(profile = p.name, revision = p.revision, selected = p.selected, "guarantees: profile `dev` — nothing required; this is not a production profile (set `profile = \"secure-single-domain\"` or GOSSIP_PROFILE)");
        } else {
            tracing::info!(profile = p.name, revision = p.revision, required = ?p.required, "guarantees: profile");
        }
    }
    if r.profile.as_ref().is_some_and(|p| p.name == SECURE_MULTI_DOMAIN.name) && r.faces_no_partner() {
        tracing::info!(profile = SECURE_MULTI_DOMAIN.name, "guarantees: {FACES_NO_PARTNER}");
    }
    let unmet = r.unmet();
    let required_unmet = r.required_unmet();
    let unresolved = r.unresolved();
    let profile = r.profile.as_ref().map(|p| p.name).unwrap_or("dev");
    if required_unmet.is_empty() {
        tracing::info!(
            profile, not_enforced = ?unmet, unresolved = ?unresolved, config_digest = %r.config_digest,
            "guarantees: node requirements satisfied under profile `{profile}` — {} enforced, {} not applicable, {} not enforced and not required by this profile; {} external prerequisites are not verifiable here (this is not 'deployment verified')",
            r.entries.iter().filter(|e| e.resolution.is_enforced()).count(),
            r.not_applicable().len(),
            unmet.len(),
            unresolved.len()
        );
    } else {
        tracing::warn!(
            profile, required_unmet = ?required_unmet, not_enforced = ?unmet, unresolved = ?unresolved, config_digest = %r.config_digest,
            "guarantees: {} guarantee(s) required by profile `{profile}` NOT met on this node",
            required_unmet.len()
        );
    }
}

fn detail(r: &Resolution) -> Option<&'static str> {
    match r {
        Resolution::Enforced => None,
        Resolution::NotConfigured { missing } => Some(missing),
        Resolution::NotInBuild { feature } => Some(feature),
        Resolution::NotApplicable { because } => Some(because),
        Resolution::NotVerifiableHere { evidence } => Some(evidence),
    }
}

// ── The core guarantees ─────────────────────────────────────────────────────────────────────────
//
// Each is a row of plan §8 made checkable. `applies` names the role fact; `resolve` reads the
// configuration and the attached components through `TaskCtx` — never the network, never a clock.

#[allow(clippy::too_many_arguments)]
fn g(
    id: GuaranteeId,
    revision: u32,
    subsystem: &'static str,
    kind: GuaranteeKind,
    promise: &'static str,
    needs: &'static str,
    enforcement_points: &'static [&'static str],
    docs: &'static str,
    applies: impl Fn(&TaskCtx) -> Option<&'static str> + Send + Sync + 'static,
    resolve: impl Fn(&TaskCtx) -> Resolution + Send + Sync + 'static,
) -> GuaranteeDescriptor {
    GuaranteeDescriptor {
        id, revision, subsystem, kind, promise, needs, enforcement_points, docs,
        applies: Arc::new(applies),
        resolve: Arc::new(resolve),
    }
}

/// The gateway role: this node serves HTTP.
fn gateway_role(ctx: &TaskCtx) -> Option<&'static str> {
    if ctx.config.http_port.is_some() { None } else { Some("no `http_port`: this node runs no gateway") }
}

/// A gateway guarantee in a build without `gateway` is `not_in_build`, whatever the configuration
/// says: no gateway runs to enforce it (realignment repairs R8). `cfg!`, not `#[cfg]`, so the
/// resolver stays compiled and linted in every build.
fn in_gateway_build(
    resolve: impl Fn(&TaskCtx) -> Resolution + Send + Sync + 'static,
) -> impl Fn(&TaskCtx) -> Resolution + Send + Sync + 'static {
    move |c| if cfg!(feature = "gateway") { resolve(c) } else { Resolution::NotInBuild { feature: "gateway" } }
}
fn always(_: &TaskCtx) -> Option<&'static str> { None }

/// What speaks of single sign-on, on a node that has none. No waiver: without an identity provider nobody can come in by one, so nothing that the
/// three promise can be broken. A setting whose absence leaves a door open is `not_configured`, whoever left it out.
fn sso_role(_ctx: &TaskCtx) -> Option<&'static str> {
    #[cfg(feature = "compliance")]
    if _ctx.config.oidc.is_none() { return Some("no `[oidc]`: nobody signs on through an identity provider here"); }
    None
}

/// The first certificate in the PEM file at `path`.
#[cfg(feature = "tls")]
fn cert_in_file(path: &std::path::Path) -> Option<Vec<u8>> {
    mycelium_core::tls::certificates_in_pem(&std::fs::read_to_string(path).ok()?).ok()?.into_iter().next()
}
fn external(evidence: &'static str) -> impl Fn(&TaskCtx) -> Resolution + Send + Sync + 'static {
    move |_| Resolution::NotVerifiableHere { evidence }
}

// ── The federation family (adopter-surface Y7, D25) ───────────────────────────────────────────
//
// A federation edge (`with_federation_edge`) and federation clients (`with_federation_clients`) are
// code attachments, not configuration, and both exist only in a `gateway` + `tls` build. The role
// facts below say which side a node has: an edge serves partners, a client calls them. A node with
// neither faces no partner, and the guarantees that read a side do not apply to it (G10).

/// The role fact for a guarantee about the edge: `None` when an edge is attached.
fn fed_edge_role(ctx: &TaskCtx) -> Option<&'static str> {
    #[cfg(all(feature = "gateway", feature = "tls"))]
    { if ctx.federation_edge.get().is_some() { None } else { Some("no federation edge attached: this node serves no partner") } }
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    { let _ = ctx; Some("built without `gateway` + `tls`: no federation edge or client can be attached") }
}

/// The role fact for a guarantee about the clients: `None` when at least one is attached.
fn fed_client_role(ctx: &TaskCtx) -> Option<&'static str> {
    #[cfg(all(feature = "gateway", feature = "tls"))]
    { if ctx.federation_clients.get().is_some_and(|c| !c.is_empty()) { None } else { Some("no federation client attached: this node calls no partner") } }
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    { let _ = ctx; Some("built without `gateway` + `tls`: no federation edge or client can be attached") }
}

/// The role fact for a guarantee about either side: `None` when an edge or a client is attached.
fn fed_role(ctx: &TaskCtx) -> Option<&'static str> {
    match (fed_edge_role(ctx), fed_client_role(ctx)) {
        (Some(_), Some(because)) => Some(if cfg!(all(feature = "gateway", feature = "tls")) {
            "no federation edge or client attached: this node faces no partner"
        } else {
            because
        }),
        _ => None,
    }
}

/// The first attached client for which `unmet` returns what is missing, if any.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn first_client_missing(
    ctx: &TaskCtx,
    unmet: impl Fn(&crate::federation::client::FederationClient) -> Option<&'static str>,
) -> Option<&'static str> {
    ctx.federation_clients.get().into_iter().flatten().find_map(|c| unmet(c))
}

/// Whether this configuration names a gateway **credential model** — the same set `gateway_auth`
/// counts (`src/agent/http/authz.rs`): `gateway_auth_token`, and under `compliance` a scoped or named token
/// table or `[oidc]`. Without `compliance` those three are refused at `start()`, so only the token
/// counts. A blank token (`GOSSIP_GATEWAY_AUTH_TOKEN=""`) is not a credential here: a secret anyone can
/// guess closes nothing (and `validate()` refuses one in every form, so a started node never holds one). One predicate for `gw.not_open`, `gw.exposed_closed` and `start()`'s refusal.
pub(crate) fn gateway_credential_model(cfg: &crate::config::GossipConfig) -> bool {
    #[allow(unused_mut)]
    let mut closed = cfg.gateway_auth_token.as_deref().is_some_and(|t| !t.trim().is_empty());
    #[cfg(feature = "compliance")]
    { closed |= !cfg.gateway_scoped_tokens.is_empty() || !cfg.gateway_named_tokens.is_empty() || cfg.oidc.is_some(); }
    closed
}

/// Whether `http_addr` reaches only this host: an IPv4 address in `127.0.0.0/8`, `::1`, or an
/// IPv4-mapped loopback (`::ffff:127.0.0.1`). The unspecified addresses (`0.0.0.0`, `::`) listen on
/// every interface and are **not** loopback. A hostname (`localhost`) never reaches the bind —
/// `validate()` refuses an `http_addr` that is not an IP literal — and an unparseable value reads as
/// exposed, so the check fails closed.
pub(crate) fn binds_loopback_only(http_addr: &str) -> bool {
    http_addr.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback())
}

/// How far this node's gossip reaches, and what `start()` does about it without `[tls]`. Pure over the configuration, as
/// [`GatewayExposure`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MeshExposure {
    /// `[tls]` is configured; the address does not matter.
    Tls,
    /// Plaintext, listening on loopback, every bootstrap peer on loopback: the mesh is on this host.
    Loopback,
    /// Plaintext beyond this host, `allow_plaintext_mesh = true`: starts, warns once. What reaches out.
    Waived(String),
    /// Plaintext beyond this host, no opt-in: `start()` refuses, naming `tls`. What reaches out.
    Refused(String),
}

/// Loopback is read from addresses alone: an IP in `127.0.0.0/8`, `::1`, or an IPv4-mapped loopback
/// ([`binds_loopback_only`]). `0.0.0.0` and `::` listen on every interface and are not loopback. A name never comes this
/// far, since `validate()` refuses a `bind_address` that is not an IP and a [`NodeId`](crate::NodeId) holds one.
///
/// A node that listens on loopback and names a peer elsewhere dials it, and the connection it opens carries gossip both
/// ways, so a bootstrap peer that is not on loopback reaches out as much as a listener does. So does one that tells the others to
/// reach it elsewhere (`advertise_address`): something forwards to its port.
pub(crate) fn mesh_exposure(cfg: &crate::config::GossipConfig) -> MeshExposure {
    if cfg.tls.is_some() {
        return MeshExposure::Tls;
    }
    let out = if !binds_loopback_only(&cfg.bind_address) {
        format!("it listens on `{}`", cfg.bind_address)
    } else if let Some(address) = cfg.advertise_address.as_ref().filter(|a| !binds_loopback_only(a)) {
        format!("it is known to the others as `{address}`, its `advertise_address`")
    } else if let Some(peer) = cfg.bootstrap_peers.iter().find(|p| !p.to_socket_addr().ip().to_canonical().is_loopback()) {
        format!("its bootstrap peer `{peer}` is on another host")
    } else {
        return MeshExposure::Loopback;
    };
    if cfg.allow_plaintext_mesh { MeshExposure::Waived(out) } else { MeshExposure::Refused(out) }
}

/// What this node promises that it must remember across a restart, if it has no `[persistence]` to remember it in: the
/// first of them, in words. Over the configuration and what is attached. Membership of an electorate that the
/// configuration does not name is learnt while the node runs, and refused at each door (`acceptor_guard`). A rights
/// ledger and an evidence journal are files of their own.
pub(crate) fn needs_memory(ctx: &super::TaskCtx) -> Option<&'static str> {
    if ctx.config.persistence.is_some() {
        return None;
    }
    if ctx.config.consensus_electorate.is_some() {
        return Some("it votes in the electorate that `consensus_electorate` names, and after a restart it could vote again, for another value");
    }
    if ctx.config.gateway_mint_call_mandates {
        return Some("it issues call mandates (`gateway_mint_call_mandates`), and after a restart it would not know which calls it had cancelled");
    }
    #[cfg(all(feature = "gateway", feature = "tls"))]
    {
        use super::action_evaluator::HistoryScope;
        if ctx.execution_authority.get().is_some() {
            return Some("it decides which grants may be used (`with_execution_authority`), and after a restart a grant that was used could be used again");
        }
        if issues_grants(ctx) {
            return Some("its gateway issues grants (`gateway_consent_principals`, or a token with the scope `grant:issue`), and after a restart it would not know which it had issued, refused or revoked");
        }
        if let Some(scope) = ctx.action_evaluator.get().and_then(|e| e.counts_at())
            && scope != HistoryScope::EnforcementPoint
        {
            return Some("its policy limits what an actor may do across the fleet, and after a restart it would have forgotten what it had permitted");
        }
    }
    None
}

/// What a start and the doctor say of a node without `[persistence]` that may issue grants without anything that says so: a token that may do everything, beside an evaluator.
pub(crate) fn may_need_memory(ctx: &super::TaskCtx) -> Option<&'static str> {
    #[cfg(feature = "compliance")]
    {
        let all = |scopes: &[String]| scopes.iter().any(|s| s == "*");
        if ctx.config.persistence.is_none()
            && ctx.action_evaluator.get().is_some()
            && (ctx.config.gateway_named_tokens.iter().any(|t| all(&t.scopes)) || ctx.config.gateway_scoped_tokens.iter().any(|t| all(&t.scopes)))
        {
            return Some(
                "a gateway token may do everything (`*`), the issue of grants included, and this node has no [persistence]: after a restart it would not know which grants it had \
                 issued, refused or revoked. If grants are issued here, give it [persistence]",
            );
        }
    }
    let _ = ctx;
    None
}

/// Whether the configuration names somebody who may have this gateway issue grants: a consent principal, or a token whose scopes say `grant:issue`. A token that may do
/// everything (`*`) is not read so: most have nothing to do with grants.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn issues_grants(ctx: &super::TaskCtx) -> bool {
    if !ctx.config.gateway_consent_principals.is_empty() {
        return true;
    }
    #[cfg(feature = "compliance")]
    {
        let says = |scopes: &[String]| scopes.iter().any(|s| s == "grant:issue");
        ctx.action_evaluator.get().is_some()
            && (ctx.config.gateway_named_tokens.iter().any(|t| says(&t.scopes)) || ctx.config.gateway_scoped_tokens.iter().any(|t| says(&t.scopes)))
    }
    #[cfg(not(feature = "compliance"))]
    false
}

/// How a configured gateway is exposed, and what `start()` does about it (plan `post-360-hardening.md`
/// row P1). Pure over the configuration, so the report, the refusal and the test read one answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GatewayExposure {
    /// No `http_port`: no gateway.
    NoGateway,
    /// A loopback `http_addr`: reachable from this host only; a credential is not required.
    Loopback,
    /// A credential model is configured; the address does not matter.
    Credentialed,
    /// Non-loopback, no credential, `gateway_allow_unauthenticated = true`: starts, warns once.
    Waived,
    /// Non-loopback, no credential, no opt-in: `start()` refuses, naming `http_addr`.
    Refused,
}

pub(crate) fn gateway_exposure(cfg: &crate::config::GossipConfig) -> GatewayExposure {
    if cfg.http_port.is_none() {
        GatewayExposure::NoGateway
    } else if gateway_credential_model(cfg) {
        GatewayExposure::Credentialed
    } else if binds_loopback_only(&cfg.http_addr) {
        GatewayExposure::Loopback
    } else if cfg.gateway_allow_unauthenticated {
        GatewayExposure::Waived
    } else {
        GatewayExposure::Refused
    }
}

/// The credential settings this build honours, for `start()`'s refusal and warning to name.
#[cfg(feature = "gateway")]
pub(crate) const GATEWAY_CREDENTIALS: &str = if cfg!(feature = "compliance") {
    "`gateway_auth_token`, `gateway_named_tokens`, `gateway_scoped_tokens` or `[oidc]`"
} else {
    "`gateway_auth_token` (the token tables and `[oidc]` need the `compliance` feature)"
};

pub(crate) fn core_guarantees() -> Vec<GuaranteeDescriptor> {
    use GuaranteeKind::{ExternalPrerequisite as Ext, NodeEnforced as Node};
    vec![
        // Rev 2 (plan P1): a blank `gateway_auth_token` no longer counts as closing the gateway — the
        // check reads `gateway_credential_model`, shared with `gw.exposed_closed` and `start()`.
        g("gw.not_open", 2, "gateway", Node,
          "the HTTP gateway requires a credential on every non-public route",
          "`gateway_auth_token`, or (`compliance`) a token table or `[oidc]`",
          &["gateway_auth"], "docs/operations/rbac.md",
          gateway_role,
          in_gateway_build(|c| {
              if gateway_credential_model(&c.config) { Resolution::Enforced } else { Resolution::NotConfigured { missing: "gateway_auth_token (or, with `compliance`, a token table or [oidc])" } }
          })),
        // Plan `post-360-hardening.md` row P1: the open gateway is refused where it is reachable. Loopback
        // is the role fact that makes it moot; the opt-in is the one way past it, and reads unmet.
        g("gw.exposed_closed", 1, "gateway", Node,
          "a gateway bound beyond loopback requires a credential — `start()` refuses an open one unless explicitly waived; on a credentialed node `/health`, `/ready`, `/stats`, `/metrics`, `/bulk/{id}` and the A2A descriptor stay public, `/a2a` admits an anonymous caller, and a route handed to the gateway is gated unless declared public (`gw.extra_routes_auth`)",
          "`gateway_auth_token`, or (`compliance`) a token table or `[oidc]`, on any non-loopback `http_addr`; `gateway_allow_unauthenticated` unset",
          &["GossipAgent::start", "guarantee::gateway_exposure"], "docs/operations/production-readiness.md",
          // Loopback is a role fact only where a gateway can run: a gateway-free build reads
          // `not_in_build`, like every other gateway guarantee (R8).
          |c| gateway_role(c).or_else(|| (cfg!(feature = "gateway") && gateway_exposure(&c.config) == GatewayExposure::Loopback)
              .then_some("`http_addr` is loopback: the gateway is reachable from this host only")),
          in_gateway_build(|c| match gateway_exposure(&c.config) {
              GatewayExposure::Waived => Resolution::NotConfigured { missing: "a gateway credential — `gateway_allow_unauthenticated = true` waives the refusal on a non-loopback `http_addr`" },
              GatewayExposure::Refused => Resolution::NotConfigured { missing: "a gateway credential on a non-loopback `http_addr` (start() refuses this node)" },
              _ => Resolution::Enforced,
          })),
        // SR1 (`docs/plans/external-security-review-2026-12-17.md`, `deprecations.md` §233): DOC-ONLY until then,
        // when a merged router's route outside `/gateway/`, `/a2a` and `/federation/` answered without a bearer.
        // The default-closed layer is structural in every gateway build; what it requires is the credential model.
        g("gw.extra_routes_auth", 1, "gateway", Node,
          "a route handed to the gateway — merged with `with_http_routes` (its fallback too), or declared with `with_declared_routes` — answers without a bearer only when it is declared public: the default-closed layer decides on the route the router matched (`MatchedPath`), never on how the request's path is spelled, and sends every other route through the credential layer, under its declared scope or `required_scope`'s (deny-by-default `admin`); `/a2a` keeps its evaluator and `/federation/*` its credential",
          "`gateway`; a credential model (`gateway_auth_token`, or with `compliance` a token table or `[oidc]`) — the same predicate as `gw.not_open`; on an open gateway the layer admits every request",
          &["http::route_policy_gate", "gateway_auth"], "docs/operations/rbac.md",
          gateway_role,
          in_gateway_build(|c| {
              if gateway_credential_model(&c.config) { Resolution::Enforced } else { Resolution::NotConfigured { missing: "gateway_auth_token (or, with `compliance`, a token table or [oidc]) — without one the default-closed layer admits every request" } }
          })),
        g("gw.token_tables", 1, "gateway", Node,
          "scoped or named tokens close the gateway with a per-route scope floor",
          "`compliance`; `gateway_scoped_tokens` / `gateway_named_tokens`",
          &["gateway_auth", "required_scope"], "docs/operations/rbac.md",
          gateway_role,
          |c| {
              #[cfg(feature = "compliance")]
              { if !c.config.gateway_scoped_tokens.is_empty() || !c.config.gateway_named_tokens.is_empty() { return Resolution::Enforced; } Resolution::NotConfigured { missing: "gateway_scoped_tokens / gateway_named_tokens" } }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        g("gw.oidc", 1, "gateway", Node,
          "human operators authenticate to the gateway through the IdP, groups mapped to scopes",
          "`compliance`; `[oidc]`",
          &["gateway_auth", "oidc::OidcVerifier"], "docs/operations/sso.md",
          |c| gateway_role(c).or_else(|| sso_role(c)),
          |c| {
              #[cfg(feature = "compliance")]
              { if c.config.oidc.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[oidc]" } } }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        g("id.oidc_exchange", 2, "identity", Node,
          "this gateway exchanges an OIDC user's token at the IdP for every action it dispatches for them, for one DPoP-bound to its node key (identity-and-lifecycle I5): a node exchanges iff `exchange_token_endpoint` is set",
          "`compliance`; `[oidc] exchange_token_endpoint` + `exchange_audience` + `exchange_client_id` + the secret's variable; `[tls]`",
          &["oidc_exchange::OidcExchanger"], "docs/features/gateway-sso.md",
          sso_role,
          |c| {
              #[cfg(feature = "compliance")]
              {
                  let set = c.config.oidc.as_ref().is_some_and(|o| o.exchange_token_endpoint.is_some());
                  if !set { Resolution::NotConfigured { missing: "[oidc] exchange_token_endpoint" } }
                  else if c.tls.get().is_none() { Resolution::NotConfigured { missing: "[tls] (the exchanged token is bound to the node key)" } }
                  else { Resolution::Enforced }
              }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        g("id.oidc_exchanged_token", 1, "identity", Node,
          "this provider verifies an OIDC user's exchanged token against its own issuer and the key that signed the envelope, and refuses an OIDC user's action without one (identity-and-lifecycle I5): a node verifies iff `exchange_audience` is set",
          "`compliance`; `[oidc] exchange_audience` + `exchange_client_id`; `[tls]`",
          &["exchanged_token::check"], "docs/features/gateway-sso.md",
          sso_role,
          |c| {
              #[cfg(feature = "compliance")]
              {
                  let set = c.config.oidc.as_ref().is_some_and(|o| o.exchange_audience.is_some());
                  if !set { Resolution::NotConfigured { missing: "[oidc] exchange_audience" } }
                  else if c.tls.get().is_none() { Resolution::NotConfigured { missing: "[tls] (the exchanged token is bound to the node key, which signs the envelope)" } }
                  else { Resolution::Enforced }
              }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        g("gw.tls", 1, "gateway", Node,
          "the gateway serves HTTPS, so bearers and JWTs do not cross the wire in cleartext",
          "`tls`; `[gateway_tls]` (or TLS terminated by a proxy in front — not visible here)",
          &["http::listener::serve"], "docs/operations/gateway-tls.md",
          gateway_role,
          in_gateway_build(|c| {
              #[cfg(feature = "tls")]
              { if c.config.gateway_tls.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[gateway_tls] (or a TLS-terminating proxy, which this node cannot see)" } } }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          })),
        g("gw.caller_profile", 2, "gateway", Node,
          "a provider sees the gateway's client as the caller, attested by the gateway's identity",
          "`tls`; `[tls]`",
          &["gateway_caller::attest", "gateway_caller::verify"], "docs/guide/20-authorising-actions.md",
          gateway_role,
          in_gateway_build(|c| {
              #[cfg(feature = "tls")]
              {
                  if c.config.tls.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[tls] (the attestation is signed with the node identity; without it any peer can assert any principal)" } }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          })),
        g("mesh.tls", 2, "transport", Node,
          "gossip is mTLS: every peer presents a certificate signed by the fleet CA — `start()` refuses a mesh that reaches beyond this host without it, unless `allow_plaintext_mesh` waives that",
          "`tls`; `[tls]`",
          &["lifecycle::start (tls init)", "connection::handshake", "guarantee::mesh_exposure"], "docs/guide/09-security.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              { if c.config.tls.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[tls]" } } }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        // Rev 2 (post-360 plan row F2): the refusal is unconditional under `[tls]` — rev 1 resolved on
        // row F's one-release opt-in setting, since removed — and it covers a
        // bare (pre-2.33) KV signature as well as an unsigned frame.
        g("mesh.signed_writes", 2, "transport", Node,
          "an unsigned KV write frame, or one signed in the bare pre-2.33 form, is refused (a self-authenticating sealed identity record or CA-verified certificate record excepted), so a member cannot write as another by not signing — anti-entropy state replies excepted, and another member's identity stays writable under the writer's own signature unless `require_identity_proofs`",
          "`tls`; `[tls]` (unconditional)",
          &["connection::handle_connection (Data arm)", "connection::handle_connection (SignedData arm)"], "docs/guide/deprecations.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              {
                  if c.config.tls.is_none() { Resolution::NotConfigured { missing: "[tls] — nothing is signed without it" } } else { Resolution::Enforced }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        g("id.proofs_required", 1, "identity", Node,
          "an identity entry this node cannot authenticate is rejected (issuer binding rests on it)",
          "`tls`; `[tls]`; `require_identity_proofs` (default `true` since post-360 row S; `false` opts out)",
          &["lifecycle (identity-proof check)"], "docs/design/identity-authentication.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              {
                  if c.config.tls.is_none() { return Resolution::NotConfigured { missing: "[tls] — proofs ride on the TLS identity; the flag is inert without it" }; }
                  if c.config.require_identity_proofs { Resolution::Enforced } else { Resolution::NotConfigured { missing: "require_identity_proofs = true" } }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        g("id.ca_key_off_node", 1, "identity", Node,
          "the fleet CA's private key is not on this node — with it here, one compromised host can mint a certificate for every node in the fleet, so a removed member can mint itself a new identity and key revocation cannot recover a stolen identity (post-360 plan row T)",
          "`tls`; `[tls] cert_pem` + `key_pem` (a node certificate issued off-node: `mycelium tls issue`); no `ca-key.pem` in this node's certificate directory",
          &["membership removal (closure plan C5)", "key revocation (post-360 plan row Q)"], "docs/operations/cert-rotation.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              {
                  match &c.config.tls {
                      None => Resolution::NotConfigured { missing: "[tls]" },
                      Some(t) if t.cert_pem.is_none() => Resolution::NotConfigured { missing: "[tls] cert_pem — without a pre-issued node certificate, start() re-signs one with the CA key, which must then be on this node" },
                      Some(t) if t.auto_cert_dir.join("ca-key.pem").exists() => Resolution::NotConfigured { missing: "the CA private key is in this node's certificate directory (the `auto_cert_dir` development default)" },
                      // No CA here at all: start() mints one into this directory, key included — the
                      // report is computed before that, so say what is about to be true.
                      Some(t) if !t.auto_cert_dir.join("ca-cert.pem").exists() && t.ca_cert_pem.is_none() => Resolution::NotConfigured { missing: "no CA in `auto_cert_dir` yet: start() generates one here, private key included; provision the CA cert and keep its key off the node" },
                      Some(_) => Resolution::Enforced,
                  }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        g("id.removal_authority", 1, "identity", Node,
          "a member is removed only by a record that a key on this node's list signed, and a node that has counted one keeps it over a restart and a deletion from the shared store",
          "`tls`; `membership_authorities`; `[persistence]` for the restart",
          &["standing::carry", "standing::start"], "docs/operations/cert-rotation.md",
          always,
          |c| {
              if cfg!(not(feature = "tls")) { Resolution::NotInBuild { feature: "tls" } }
              else if c.config.membership_authorities.is_empty() { Resolution::NotConfigured { missing: "membership_authorities: this node removes no member, whatever the shared store holds" } }
              else if c.config.persistence.is_none() { Resolution::NotConfigured { missing: "[persistence]: after a restart this node knows of a removal only while the shared store holds it" } }
              else { Resolution::Enforced }
          }),
        g("cap.provider_policy", 1, "authorization", Node,
          "who may provide a capability is decided by the latest policy that a key on this node's list signed; where only a policy stands that none did, nobody qualifies",
          "`compliance`; `capability_authorities`",
          &["capability_ops::AuthzRead"], "docs/operations/rbac.md",
          always,
          |c| {
              if cfg!(not(feature = "compliance")) { Resolution::NotInBuild { feature: "compliance" } }
              else if c.config.capability_authorities.is_empty() { Resolution::NotConfigured { missing: "capability_authorities: this node ignores every policy, and counts those it meets (cap_authz_unsigned_policies)" } }
              else { Resolution::Enforced }
          }),
        g("id.revocation_authority", 1, "identity", Node,
          "a revocation of this node's keys counts only when a newer certificate the fleet CA issued for it signs it, and no one without the CA key can issue one",
          "`tls`; `[tls] cert_pem` + `key_pem` with a certificate naming the node by URI (`mycelium://<node>`, issued by `mycelium tls issue` since post-360 row Q); no `ca-key.pem` in this node's certificate directory",
          &["revocation (post-360 plan row Q)"], "docs/design/revocation-authority.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              {
                  match &c.config.tls {
                      None => Resolution::NotConfigured { missing: "[tls]" },
                      Some(t) if t.cert_pem.is_none() || t.auto_cert_dir.join("ca-key.pem").exists() => Resolution::NotConfigured {
                          missing: "the CA private key is on this node (the development posture): anyone holding it can issue a certificate that outranks every node's key, so revocation authority is only as strong as the CA key's custody",
                      },
                      // Before the start, as `mycelium doctor` asks: the file's.
                      Some(t) => match c.tls.get().map(|tls| tls.node_cert_der()).or_else(|| cert_in_file(t.cert_pem.as_deref()?)) {
                          None => Resolution::NotConfigured { missing: "`[tls] cert_pem`: no certificate can be read from that file" },
                          Some(der) if mycelium_core::tls::cert_identity(&der).is_some_and(|id| id.node_uris.contains(&mycelium_core::tls::node_uri(&c.node_id))) => Resolution::Enforced,
                          Some(_) => Resolution::NotConfigured {
                              missing: "this node's certificate does not name it by URI (mycelium://<node>): re-issue it with `mycelium tls issue` — until then no revocation of its keys counts at upgraded peers, and keys it revoked before the upgrade verify again there",
                          },
                      },
                  }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        // Rev 2: the promise names the doors the preflight runs at (rev 1 said "every gateway dispatch"). The check is
        // unchanged: a raw mesh route never runs it, and a take, claim or emit door runs it only when an exposure rule
        // selects the door (`door::decide`).
        g("ae.authorised_at_seam", 2, "authority", Node,
          "a dispatch through a decided gateway door is authorised by policy before it runs — permit, deny or indeterminate: `/mcp` `tools/call`, `/a2a`, `/gateway/llm/call` and `/gateway/llm/stream`, `/gateway/federation/call`, the grant decision routes, and a companion route that calls `gateway_preflight`; at a take, claim or emit door (`tuple.take`, `tuple.take_by_key`, `bb.claim`, `mailbox.deliver`, `shard.emit`, `signal.emit`, `overlay.emit_reliable`, and `/gateway/rpc/call` or `/gateway/scatter` of a kind a companion registered as a door) only when an exposure rule selects it. **Not covered:** a door no exposure rule selects, and every other call on `/gateway/rpc/call` or `/gateway/scatter`, which is dispatched undecided (a protected kind is refused there, not decided)",
          "`gateway` + `tls`; `with_action_evaluator`",
          &["http::ae_preflight"], "docs/guide/20-authorising-actions.md",
          gateway_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.action_evaluator.get().is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "with_action_evaluator (without it the seam is inert and the gateway dispatches as before)" } } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        // Rev 2 (§223): only a `Strict` evidence journal counts. Under `Lenient` a dispatch proceeds when its record
        // could not be established (a full queue, a failed write, a lost acknowledgement), so the promise is not kept;
        // rev 1 read any attached journal as enforced. Rev 3 (§254): the decisions that let an action run. A refusal's record is
        // waited for by nobody, and is left out where as many as may wait for the disk already do.
        g("ae.recorded_before_dispatch", 3, "authority", Node,
          "every decision that lets an action run is journalled, fsynced, before the action is dispatched",
          "`gateway` + `tls`; `with_action_evaluator` and `with_evidence_journal` with `EvidenceProfile::Strict` (`[authority]` opens one)",
          &["http::ae_record"], "docs/guide/20-authorising-actions.md",
          gateway_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              {
                  if c.action_evaluator.get().is_none() { return Resolution::NotConfigured { missing: "with_action_evaluator (nothing decides, so nothing is recorded)" }; }
                  if let Some(j) = c.evidence_journal.get() {
                      return if j.profile() == crate::agent::evidence_journal::EvidenceProfile::Strict {
                          Resolution::Enforced
                      } else {
                          Resolution::NotConfigured { missing: "an evidence journal opened with EvidenceProfile::Strict (this one is Lenient: a dispatch whose record could not be established proceeds without it)" }
                      };
                  }
                  // A node never started (the doctor) with `[authority]`: `start()` opens the declared journal before
                  // the boundary, or refuses — so the journal is what this node would run with.
                  #[cfg(feature = "compliance")]
                  if c.declared_authority.get().is_some() && !c.started.load(std::sync::atomic::Ordering::Acquire) { return Resolution::Enforced; }
                  Resolution::NotConfigured { missing: "with_evidence_journal (the evaluator enforces and records nothing)" }
              }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("prov.enforcement", 1, "authority", Node,
          "protected work (`mcp.invoke`, `skill.invoke`, …) is authorised where it runs, not only at a gateway",
          "`gateway` + `tls`; `with_provider_enforcement` (with an evaluator; without one every protected call is refused)",
          &["provider_enforcement::check"], "docs/guide/20-authorising-actions.md",
          always,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.provider_enforcement.load(std::sync::atomic::Ordering::Acquire) { Resolution::Enforced } else { Resolution::NotConfigured { missing: "with_provider_enforcement (off: no authority is checked at this provider, whatever the gateway does; an attached cohort budget still admits by cohort)" } } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("prov.gateways_named", 1, "authority", Node,
          "another node's caller context counts for a client only where that node is named as a gateway",
          "`tls`; `[tls]` and `gateways` (an empty list: no other node speaks for a client here)",
          &["gateway_caller::verify_at"], "docs/features/gateway-caller-identity.md",
          always,
          |c| {
              #[cfg(feature = "tls")]
              {
                  if c.config.tls.is_none() { return Resolution::NotConfigured { missing: "[tls] (no sender is known without it)" }; }
                  if c.config.gateways.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "gateways (the ids of the nodes that may speak for a client, or an empty list)" } }
              }
              #[cfg(not(feature = "tls"))]
              { let _ = c; Resolution::NotInBuild { feature: "tls" } }
          }),
        g("a2a.admission", 2, "authority", Node,
          "`/a2a` is not anonymous skill dispatch — `start()` refuses it beyond loopback without an evaluator, unless `gateway_allow_unauthenticated` waives that",
          "`a2a`; an evaluator that denies anonymous principals — a bearer does not gate this route",
          &["http::a2a_optional_auth", "a2a preflight"], "docs/operations/production-readiness.md",
          |c| {
              #[cfg(feature = "a2a")]
              { if c.a2a_served() { None } else { Some("`/a2a` is not mounted (`gateway_a2a` unset and `with_a2a` not called)") } }
              #[cfg(not(feature = "a2a"))]
              { let _ = c; Some("no `/a2a` in this build (`a2a` feature off)") }
          },
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.action_evaluator.get().is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "with_action_evaluator — an absent bearer is anonymous and a present one's scopes are dropped on this route" } } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("authz.execution_authority", 1, "authority", Node,
          "mandates are established and verified at this node (scoped authority, revocation)",
          "`gateway` + `tls`; `with_execution_authority`",
          &["gateway_authority::ExecutionAuthority"], "docs/guide/21-mandates.md",
          gateway_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.execution_authority.get().is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "with_execution_authority" } } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("authz.durable_epochs", 1, "authority", Node,
          "a restart does not restore revoked authority: installed epochs are journalled first",
          "`gateway` + `tls`; `ExecutionAuthority::with_durable_epochs`",
          &["gateway_authority::install_epoch_durably"], "docs/guide/21-mandates.md",
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.execution_authority.get().is_some() { None } else { Some("no execution authority attached") } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Some("no execution authority in this build (`gateway` + `tls` off)") }
          },
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              {
                  // A node never started (the doctor) with `[authority]`: `start()` opens the epochs under the
                  // persistence directory before the boundary, or refuses.
                  #[cfg(feature = "compliance")]
                  if c.declared_authority.get().is_some() && !c.started.load(std::sync::atomic::Ordering::Acquire) { return Resolution::Enforced; }
                  match c.execution_authority.get() { Some(a) if a.has_durable_epochs() => Resolution::Enforced, _ => Resolution::NotConfigured { missing: "ExecutionAuthority::with_durable_epochs (epochs are in memory only)" } }
              }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        // Rev 2 (#989, §225): only an uncapped store keeps the promise. Under a live-entry cap the store can refuse a
        // sealed record's new key and the action proceeds unsealed (the seal answers `Err` since #989, the governance
        // change is counted `governance_unaudited`); rev 1 read `[tls]` alone as enforced.
        g("audit.chain", 2, "audit", Node,
          "governance actions at the gateway are sealed into the tamper-evident chain",
          "`compliance`; `[tls]` (records are sealed with the node identity); `max_store_entries = 0` (no live-entry cap: a capped store can refuse a sealed record). **Not covered:** a record too large for a KV write (an embedder's `GossipAgent::audit` with a large `detail`) is refused in every configuration — the seal answers an error and nothing is sealed; a record kept by the store but whose fire-and-forget WAL append was dropped (counted as the WAL's `dropped_appends`) is lost at a restart; a seal that fails does not refuse the action it records",
          &["audit::seal_and_write"], "docs/operations/audit.md",
          gateway_role,
          |c| {
              #[cfg(feature = "compliance")]
              {
                  if c.config.tls.is_none() { return Resolution::NotConfigured { missing: "[tls] — audit records require the tls identity; without it nothing is sealed" }; }
                  if c.config.max_store_entries != 0 {
                      return Resolution::NotConfigured { missing: "max_store_entries = 0 (this node caps its live entries: at the cap the store refuses a sealed record's new key, and the action proceeds unsealed — counted, not refused)" };
                  }
                  Resolution::Enforced
              }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        // Rev 2 (#989, §225): the promise states what the drain keeps. The mirror is best-effort — a bounded channel, a
        // drain that stops at shutdown — and no setting makes it more, so rev 2 promises that a record the sink did not
        // receive is counted and stays in the chain; rev 1 promised every record mirrored. The resolution is unchanged.
        // Rev 3 (#995, §245): one record per `seq`. A slot held by a value that is not this node's record, or by a
        // tombstone, is never sealed at; under `[persistence]` a record is journalled on the node, fsynced, before it is
        // offered, and a restart resumes past the journal — so its `seq` is never signed again whatever the store kept.
        // Rev 2 said the `seq` could be reused after a restart.
        g("audit.sink", 3, "audit", Node,
          "sealed records are offered to an external sink (SIEM / WORM), original bytes kept, through a bounded drain off the write path — a record the sink did not receive (the drain full or closed, still queued at shutdown, or a sink attached after `start()`, which has no drain) is counted on `/stats` as `audit_sink_unmirrored` and stays in the chain, which is authoritative and re-exportable from `sys/audit/`; the sink receives at most one record per `seq`: a slot held by a value that is not this node's record, or by a tombstone, is never sealed at and is counted on `/stats` as `audit_held_slots` (a record superseded by a newer value at its key is mirrored but is not in the chain; the next record links to it); and, **with `[persistence]`**, each record is appended to a node-local head journal, fsynced, before it is offered, and a restart resumes past the highest seq the journal holds, so no `seq` offered is signed again whatever the store kept. **Not covered:** copies still queued when `export` panics (the drain ends) or when `shutdown_with_timeout` aborts the drain are lost uncounted; **without `[persistence]`** the promise says nothing across a restart — a record whose slot is lost or emptied (a write lost at a crash, a tombstone swept) can have its `seq` signed again; a head journal deleted with the node's data forgets what it offered, and one restored from an older backup rolls back to it",
          "`compliance`; `[tls]`; `with_audit_sink`",
          &["lifecycle (sink drain)"], "docs/operations/audit.md",
          gateway_role,
          |c| {
              #[cfg(feature = "compliance")]
              {
                  if c.audit_sink.get().is_none() { return Resolution::NotConfigured { missing: "with_audit_sink" }; }
                  if c.config.tls.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[tls] — nothing is sealed without the identity, so the sink receives nothing" } }
              }
              #[cfg(not(feature = "compliance"))]
              { let _ = c; Resolution::NotInBuild { feature: "compliance" } }
          }),
        g("egress.allow_list", 1, "egress", Node,
          "the substrate's own outbound calls are restricted to a hostname allow-list (MCP bridge, LLM, probes, skillrunner, the wasm host, the wiki sink, the federation client, OIDC) — the first URL and every redirect hop, with the host read the way the client reads it",
          "`egress.allow_hosts` non-empty (empty allows all); the federation client (the node's policy applied to clients it is handed, `FederationClient::with_egress` elsewhere) and OIDC discovery + JWKS since 2026-10-03 (a denied issuer refuses `start()`). Since 2.23.0: every redirect hop re-checked (≤ 5, never https → http), none followed by a client without the policy or carrying a credential header (`mycelium::egress_client`); the host parsed with the client's own WHATWG parser; an object store gated on the endpoint it dials, not its bucket. An `HttpLibrarySource` or `OllamaProbe` built outside an agent is gated only when built `with_egress`. **Not covered:** name resolution (an allowed name resolving to a denied address), a cloud identity's credential traffic, redirects inside `object_store`'s own client",
          &["config::EgressPolicy::permits_url"], "docs/operations/crown-jewel.md",
          always,
          |c| if c.config.egress.allow_hosts.is_empty() { Resolution::NotConfigured { missing: "egress.allow_hosts (empty allows all)" } } else { Resolution::Enforced }),
        g("egress.credentials", 1, "egress", Node,
          "a credential binding's value is attached at the egress gate only to a request for the host it names (on its port when it names one — a binding to `localhost` or an IP literal must; under its path prefix; over https or to loopback) — refused anywhere else, dropped on a redirect that leaves it, counted per binding, and never in a log, a `Debug`, an error or the evidence journal; a caller holds only its placeholder",
          "`[[egress_credentials]]` (or `GOSSIP_EGRESS_CREDENTIALS`), values read once at `start()`; a caller that sends through the gate — `OpenAiBackend::with_credentials`, `[[serve]]`'s `credential`, `[[mcp_bridge]]`'s `credential`, `EgressCredentials::send` / `send_once`, an `[[activation]]` command through its stem's egress proxy (`[activation.confine.egress] credentials`). **Not covered:** a secret a component or command reads from its own environment or files (an `[[activation]]` command without `[activation.confine.egress]` has no path to the gate); a proxy the gate's client is configured with (`HTTP(S)_PROXY`) sees a plaintext or loopback request's header; a placeholder in a query string or body (not resolved); `api_key` / `api_key_env`, federation, object-store and git credentials, which keep their own paths",
          &["agent::egress_credentials::EgressCredentials::send", "agent::egress_credentials::EgressCredentials::send_once", "config::CredentialBinding::authorises_url"], "docs/operations/crown-jewel.md",
          always,
          |c| {
              if c.config.egress_credentials.is_empty() { return Resolution::NotConfigured { missing: "egress_credentials (no binding configured)" }; }
              #[cfg(feature = "gateway")]
              { Resolution::Enforced }
              #[cfg(not(feature = "gateway"))]
              { Resolution::NotInBuild { feature: "gateway" } }
          }),
        g("persist.configured", 1, "persistence", Node,
          "a restart recovers the KV and acceptor memory from disk",
          "`[persistence]`",
          &["lifecycle (WAL replay, snapshot)"], "docs/operations/deployment.md",
          always,
          |c| if c.config.persistence.is_some() { Resolution::Enforced } else { Resolution::NotConfigured { missing: "[persistence]" } }),
        g("persist.sync_mode", 1, "persistence", Node,
          "a WAL acknowledgement is a durability claim: the write is on disk before the ack",
          "`[persistence]` with `sync_mode = \"flush\"` — the writer syncs only in `flush` (or on `append_sync`); `os` is buffered like `async`",
          &["wal::append (SyncMode)"], "docs/design/contracts-receipts.md",
          |c| if c.config.persistence.is_some() { None } else { Some("no `[persistence]` configured") },
          |c| match c.config.persistence.as_ref().map(|p| p.sync_mode) {
              Some(crate::config::SyncMode::Flush) => Resolution::Enforced,
              Some(crate::config::SyncMode::Async) => Resolution::NotConfigured { missing: "sync_mode (async: an ack is `buffered`, which the receipt says honestly)" },
              // The writer treats `Os` as `Async` (`persistence.rs`: it syncs when `force_sync || sync_mode == Flush`),
              // so it resolved `enforced` for a mode that enforces nothing (2026-10-09).
              Some(crate::config::SyncMode::Os) => Resolution::NotConfigured { missing: "sync_mode (os: the OS buffers; an ack is `buffered`)" },
              None => Resolution::NotConfigured { missing: "[persistence]" },
          }),
        g("persist.unreadable_refused", 1, "persistence", Node,
          "a node does not start over persisted state it could not read — nothing is compacted over an unreadable snapshot or WAL",
          "`[persistence]` with `on_unreadable = \"refuse\"` (the default)",
          &["lifecycle (replay; `persistence::quarantine_unreadable`)", "persistence::do_snapshot (aborts on a corrupt record)"], "docs/operations/deployment.md",
          |c| if c.config.persistence.is_some() { None } else { Some("no `[persistence]` configured") },
          |c| match c.config.persistence.as_ref().map(|p| p.on_unreadable) {
              Some(crate::config::OnUnreadable::Refuse) => Resolution::Enforced,
              Some(crate::config::OnUnreadable::Quarantine) => Resolution::NotConfigured { missing: "on_unreadable = \"refuse\" (quarantine moves unreadable files aside and starts from what was readable)" },
              None => Resolution::NotConfigured { missing: "[persistence]" },
          }),
        g("at_rest.cipher", 1, "persistence", Node,
          "the WAL and snapshot are encrypted at rest",
          "`[persistence]`; `with_data_at_rest_cipher`, before `start()`",
          &["lifecycle (cipher read once at start)"], "docs/operations/crown-jewel.md",
          |c| if c.config.persistence.is_some() { None } else { Some("no `[persistence]` configured") },
          |c| if c.at_rest_cipher_attached.load(std::sync::atomic::Ordering::Acquire) { Resolution::Enforced } else { Resolution::NotConfigured { missing: "with_data_at_rest_cipher (plaintext WAL and snapshot)" } }),
        // Rev 2 (P2, 2026-10-10): a node fact. Rev 1 was an external prerequisite — the profile was chosen per
        // proposal and nothing validated it; the engine's door now refuses a safety-sensitive proposal outside an
        // electorate group when the node requires one.
        g("cons.safety_profile", 2, "consensus", Node,
          "an exclusive outcome — a lock, a leader, a consistent write, a commitment award, a capability-authz policy, any proposal marked safety-sensitive — is decided only by an electorate group: one pinned by member identity, decided by every member it names and frozen after, whose acceptors answer only for their own electorate",
          "`consensus_require_electorate = true`; the electorates declared (`/gateway/govern/electorate`), one marked `exclusive_default` for the cluster-scoped verbs. Its members are fixed at genesis — changing them is a migration that terminates: declare the successor naming the group, retire the group into it (closing it), complete the carry from a majority of it, after which the predecessor is never consulted (docs/design/consensus-electorate.md §8.3); a dead member lowers the group's fault tolerance until it is migrated, a lost majority stops it and cannot migrate. The fleet's default is declared once and moves only by the holder's retirement. The effect is still the caller's to fence at the resource",
          &["consensus::propose (the engine's door)", "consensus::cross_propose"], "docs/design/consensus-electorate.md",
          |_| if cfg!(feature = "consensus") { None } else { Some("built without `consensus`: this node proposes nothing") },
          |c| if c.config.consensus_require_electorate { Resolution::Enforced } else {
              Resolution::NotConfigured { missing: "consensus_require_electorate (off: a lock or an election on the whole cluster or an undeclared group runs as before, counted)" }
          }),
        // The federation family (adopter-surface Y7). `secure-multi-domain` requires the seven node
        // facts; the three external prerequisites are about the partner and the edge between, listed
        // and never counted. `fed.domain_enforced` is a node posture every member of a federating
        // domain holds, so it applies with or without an edge or a client.
        g("fed.domain_enforced", 1, "federation", Node,
          "this node runs the enforced domain profile: TLS required and SWIM off, so membership at a federation boundary is never decided by unauthenticated UDP",
          "`domain_profile = \"enforced\"` (`GOSSIP_DOMAIN_PROFILE`), with `swim_failure_detector = false` and `[tls]`, which `validate()` requires of it",
          &["GossipConfig::validate (domain_profile)"], "docs/design/federated-domains.md",
          always,
          |c| if c.config.domain_profile == crate::config::DomainProfile::Enforced { Resolution::Enforced } else {
              Resolution::NotConfigured { missing: "domain_profile = \"enforced\" (open: SWIM may run, and its datagrams are unauthenticated UDP)" }
          }),
        g("fed.pinned", 1, "federation", Node,
          "every federation client dials its partner only over TLS terminated by a key the trust bundle pins (an `http://` endpoint is then refused, never called in the clear)",
          "a TLS pin (`PartnerTrust::tls_spki_sha256`) in the partner entry every client is built from",
          &["federation::client::FederationClient::call_as (insecure_endpoint)", "federation::pinning::PinnedServerVerifier"], "docs/operations/federation.md",
          fed_client_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { match first_client_missing(c, |cl| (!cl.tls_pinned()).then_some("a TLS pin (`tls_spki_sha256`) in a federation client's partner entry (none: no pinning, and an `http://` endpoint is read by anyone on the path)")) {
                  None => Resolution::Enforced,
                  Some(missing) => Resolution::NotConfigured { missing },
              } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        // Rev 2: every edge requires the binding; before 3.0 a `CallPolicy` setting asked for it.
        g("fed.body_bound", 2, "federation", Node,
          "the edge refuses a federated call whose credential does not bind the request body, so a payload rewritten between domains does not verify",
          "an attached `FederationEdge`: every edge requires the binding, and nothing turns it off",
          &["federation::call::verify_federated_call", "federation::edge::FederationEdge::authorize"], "docs/operations/federation.md",
          fed_edge_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.federation_edge.get().is_some() { Resolution::Enforced } else {
                  Resolution::NotConfigured { missing: "a `FederationEdge`" }
              } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("fed.partner_slots", 1, "federation", Node,
          "the edge carries at most a fixed number of calls from one partner at once, refusing the next rather than queuing it — per gateway, so N gateways admit N times the cap",
          "`CallPolicy::max_in_flight_per_partner > 0` on the attached `FederationEdge`",
          &["federation::edge::FederationEdge::admit"], "docs/operations/federation.md",
          fed_edge_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { if c.federation_edge.get().is_some_and(|e| e.call_policy().max_in_flight_per_partner > 0) { Resolution::Enforced } else {
                  Resolution::NotConfigured { missing: "`CallPolicy::max_in_flight_per_partner` (0: one partner may hold every slot)" }
              } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("fed.caller_named", 1, "federation", Node,
          "on a gateway with federation clients, a credential is required, so a call made through `/gateway/federation/*` names an authenticated local caller rather than `anonymous` — the check `gw.not_open` makes, restated for the federation routes so the family says it; that the route mints under the resolved caller and never the node is by construction (`call_as`), not checked here",
          "a gateway credential model (`gateway_auth_token`, or with `compliance` a token table or `[oidc]`) — the same predicate as `gw.not_open`; on an open gateway every call names `anonymous`",
          &["agent::http::federation_routes (call_as with the resolved principal)"], "docs/operations/federation.md",
          |c| fed_client_role(c).or_else(|| gateway_role(c).map(|_| "no `http_port`: no `/gateway/federation/*` route mints a credential here")),
          in_gateway_build(|c| if gateway_credential_model(&c.config) { Resolution::Enforced } else {
              Resolution::NotConfigured { missing: "a gateway credential model (open: every outbound federated call names `anonymous`)" }
          })),
        // Rev 2: no edge is made without the signing key and no client without the partner's; before 3.0 each was a setting.
        g("fed.catalogue_signed", 2, "federation", Node,
          "a catalogue is relied on only once it verifies under the partner's key, and the edge signs the catalogue it serves, so neither side acts on an export list a third party wrote",
          "an attached `FederationEdge` or `FederationClient`: neither can be built without its key, and nothing turns the check off",
          &["federation::edge::CatalogReply::verify", "federation::edge::FederationEdge::catalog_for"], "docs/operations/federation.md",
          fed_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              {
                  if c.federation_edge.get().is_some() || c.federation_clients.get().is_some_and(|cs| !cs.is_empty()) { Resolution::Enforced } else {
                      Resolution::NotConfigured { missing: "a `FederationEdge` or a `FederationClient`" }
                  }
              }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        g("fed.partner_egress", 1, "federation", Node,
          "every partner endpoint a federation client dials is permitted by a non-empty egress allow-list the client is held to — by its exact host or by a `.suffix` entry, which admits every host under it, so a suffix entry covers more than the partner",
          "`egress.allow_hosts` permitting each partner endpoint's host (the node's list reaches a client built without one), or `FederationClient::with_egress`; name the partner's host exactly to confine calls to it",
          &["federation::client::FederationClient::call_as (egress_permits)", "config::EgressPolicy::permits_url"], "docs/operations/federation.md",
          fed_client_role,
          |c| {
              #[cfg(all(feature = "gateway", feature = "tls"))]
              { match first_client_missing(c, |cl| cl.egress_names_every_endpoint().err()) {
                  None => Resolution::Enforced,
                  Some(missing) => Resolution::NotConfigured { missing },
              } }
              #[cfg(not(all(feature = "gateway", feature = "tls")))]
              { let _ = c; Resolution::NotInBuild { feature: "gateway + tls" } }
          }),
        // Adopter-surface Y4 (D17). A label as much as a guarantee: a span store must not be read as what was
        // enforced. Enforced by the span's type — it has no field for an input, a subject or a mandate — so it holds
        // for every span this build can send; whether anything is sent is the embedder's (`SpanCollector`).
        g("trace.spans_not_evidence", 1, "trace", Node,
          "a span built by `span_export` is not an evidence path: it carries a record's identity and outcome — its correlation, parent, rule and revision, outcome, a decision's typed reason, and its content hash as an opaque reference — never its inputs, target, effect, subject, resource, arguments, mandate or the audit chain's links; what was enforced is the record itself, read by that hash on the node that wrote it (`mycelium explain --closure` over its evidence journal, or over a decision trace where one is written) and verified there. The correlation is the caller's id, sent as given: one holding personal data puts it in every span of the run. **Outside this guarantee:** the skill runner's own spans (`skillrunner`, also under `otel`), which carry the caller",
          "`otel`; a `span_export::SpanCollector` over the decision sink's tap and the evidence journal, sent through `span_export::otlp` — driven by the embedder",
          &["span_export::RecordSpan::attributes", "span_export::otlp::emit"], "docs/features/span-export.md",
          always,
          |_| if cfg!(feature = "otel") { Resolution::Enforced } else { Resolution::NotInBuild { feature: "otel" } }),
        // The capability host (SR3, `docs/plans/external-security-review-2026-12-17.md`). The host is part of the node's
        // process, so the node reports it — from the plain-data policy the agent that owns the host attaches before
        // `start()` (`GossipAgent::attach_host_policy`; a stem, from its `[hosts]` table). Nothing attached: not
        // applicable — an embedded node, the `mycelium` binary, a stem with no `[hosts]`.
        g("host.component_bounded", 1, "host", Node,
          "every wasm component this node hosts runs bounded: one instance's memory (across its memories) and table elements are capped, each call and each start-up is interrupted past a wall-clock deadline of at most 60 s, the threads proposal is not compiled, and every call of an entry a non-operator publisher signed is metered by `fuel_per_call` (the operator's own entries run under `operator_fuel_per_call`, absent = unmetered). **Not covered:** a blocking host import is not interrupted by the deadline (it is checked in guest code); the CPU share and memory of the host process, which only the OS bounds (`host.os_bounded`); a `WasmHost` an embedder drives without attaching its policy, which the report does not see",
          "a capability host's policy attached before `start()` (`GossipAgent::attach_host_policy`; a stem attaches it from `[hosts]`, `mycelium_wasm_host::attach_before_start`) whose `[hosts].kinds` names `wasm-component`; a per-instance memory limit above 0 and at most 4 GiB (`hosts.memory_limit_bytes`, default 256 MiB); `hosts.call_deadline_ms` at most 60 000; `hosts.fuel_per_call` when a non-operator publisher is trusted or `accept_unsigned` is set",
          &["mycelium_wasm_host::WasmHost::instantiate_compiled (InstanceLimits, epoch deadline, fuel)", "mycelium_wasm_host::FuelPolicy::budget_for"], "docs/features/hosted-components.md",
          |c| match super::host_policy::attached(c) {
              None => Some(super::host_policy::NO_HOST),
              Some(p) if !p.runs_components() => Some(super::host_policy::NO_COMPONENT_REASON),
              Some(_) => None,
          },
          |c| super::host_policy::attached(c).map_or(Resolution::NotApplicable { because: super::host_policy::NO_HOST }, super::host_policy::component_bounded)),
        g("host.component_no_ambient", 1, "host", Node,
          "a wasm component this node hosts is granted no ambient authority beyond its host functions (KV confined to its own subtree, emit to its own kinds and the listed ones): no filesystem (no preopened directory), no environment variables or arguments, no network (every socket address refused, no name lookup) and no subprocess. **Granted, and stated rather than narrowed:** the wall and monotonic clocks and the secure random source — outside the sim seam, so a guest's own time and entropy do not replay",
          "a capability host's policy attached before `start()` whose `[hosts].kinds` names `wasm-component`, stating a WASI context with no filesystem, environment, network or process grant (the wasm host's `WasiCtxBuilder::new().build()`)",
          &["mycelium_wasm_host::WasmHost::instantiate_compiled (WasiCtxBuilder, no preopens)", "mycelium_wasm_host::confine"], "docs/features/hosted-components.md",
          |c| match super::host_policy::attached(c) {
              None => Some(super::host_policy::NO_HOST),
              Some(p) if !p.runs_components() => Some(super::host_policy::NO_COMPONENT_REASON),
              Some(_) => None,
          },
          |c| super::host_policy::attached(c).map_or(Resolution::NotApplicable { because: super::host_policy::NO_HOST }, super::host_policy::component_no_ambient)),
        g("host.install_signed", 1, "host", Node,
          "this node's capability host installs only an entry whose provenance verifies under a publisher key it names — a wasm component or a blob alike — never an unsigned one",
          "a capability host's policy attached before `start()`; `hosts.trusted_publishers` non-empty and `hosts.accept_unsigned` unset. Each trusted key must also be bound in `hosts.publisher_namespaces` to install anything: a host whose every trusted key is unbound installs nothing (`host.install_namespaced`)",
          &["mycelium_wasm_host::Provisioner (provenance check before install)"], "docs/features/hosted-components.md",
          |c| super::host_policy::attached(c).is_none().then_some(super::host_policy::NO_HOST),
          |c| super::host_policy::attached(c).map_or(Resolution::NotApplicable { because: super::host_policy::NO_HOST }, super::host_policy::install_signed)),
        // SR5: whom the node accepts for which namespace — the operator's promise about its own node, read at the
        // receiver (`[hosts].publisher_namespaces`). Rev 2 (#1060, `deprecations.md` §243): a trusted key no binding
        // names is refused, so the promise holds on every signed host and resolves as `host.install_signed` does —
        // so both production profiles require it since rev 8 / rev 4 (#1076, §246) without refusing a node they admitted.
        // Rev 1 read `not_configured` while any key was unbound (2.44.0 admitted one).
        g("host.install_namespaced", 2, "host", Node,
          "this node's capability host installs a signed entry only for a namespace, or `ns/name`, its publisher's key is bound to (`[hosts].publisher_namespaces`): a line signed outside the binding, or by a trusted key no binding names (which provides nothing here), is refused `namespace_not_bound` at both provisioning passes, at the gateway's publish route (403) and at a stem's staging, and the hand-wired chooser `resolve_bound` does not choose it; where two bound keys hold lines for one name a new install takes the line of the key first in `trusted_publishers`. **Not covered:** an install the node already holds from another bound key's line, which stays until a probe failure, a withdrawal or a restart; the bytes' safety (the publisher's own promise); a line's currency (critique plan CR7); a `WasmHost` an embedder drives without a `Provisioner`, installing a line it chose itself",
          "a capability host's policy attached before `start()`; `hosts.trusted_publishers` non-empty and `hosts.accept_unsigned` unset. A key not named in `hosts.publisher_namespaces` is refused, so it provides nothing: a host whose every trusted key is unbound reads enforced and installs nothing",
          &["mycelium_wasm_host::Provisioner::bind_publishers (both passes)", "mycelium_wasm_host::artifact_router_with_bindings", "mycelium_wasm_host::PublisherBindings"], "docs/features/signed-catalogue.md",
          |c| super::host_policy::attached(c).is_none().then_some(super::host_policy::NO_HOST),
          |c| super::host_policy::attached(c).map_or(Resolution::NotApplicable { because: super::host_policy::NO_HOST }, super::host_policy::install_namespaced)),
        g("host.os_bounded", 1, "host", Ext,
          "the process that hosts components has a bounded share of the machine: its CPU share and its memory are capped by the OS (a cgroup, a ulimit, a container's limits) — the in-process bounds cap one component's call, not the host's share",
          "the deployment: a cgroup, ulimit or container limit on the node's process",
          &[], "docs/features/hosted-components.md",
          |c| super::host_policy::attached(c).is_none().then_some(super::host_policy::NO_HOST),
          external("the deployment's own limits on this process (its cgroup or ulimit) — a node does not read its own share of the machine")),
        // SR3: the stem's activations, core-declared so a profile can require them
        // (a requirement must not vanish with its registrar). Resolved from the assessor the stem attaches before
        // `start()` (`GossipAgent::attach_activation_assessor`), read live (ER36); nothing attached reads not applicable.
        // Until SR3 they were registered by `mycelium-stem` itself, at these revisions.
        g("stem.activation_confined", 2, "stem", Node,
          "every `[[activation]]` command and probe runs under its OS confinement profile — reading only the placement directory, its declared paths and the system set (Linux: /usr/{bin,sbin,lib,lib32,lib64,libx32,libexec,share}, /bin, /sbin, /lib, /lib32, /lib64, /libx32, /etc/{ld.so.cache,ld.so.conf,ld.so.conf.d,hosts,resolv.conf,host.conf,gai.conf,nsswitch.conf,passwd,group,localtime,alternatives,ssl/certs,ssl/openssl.cnf,ca-certificates}; macOS: /usr/{bin,sbin,lib,libexec,share}, /bin, /sbin, /System, /private/var/select, /private/var/db/timezone, /private/etc/{hosts,resolv.conf,passwd,group,localtime,ssl/cert.pem,ssl/certs,ssl/openssl.cnf}, /private/var/run/resolv.conf; both: /dev/{null,zero,random,urandom}), writing only its declared write paths and /dev/null, connecting only to declared TCP ports and, with `[activation.confine.egress]`, its egress proxy's loopback port (no Fast Open, no listen) or nowhere — a host by name only through that proxy — and starting with a cleared environment (PATH, HOME, USER, LOGNAME, LANG, LC_ALL, LC_CTYPE, TZ, TMPDIR, the declared `env`, and the proxy's address)",
          "`[activation.confine]` on every `[[activation]]`; Seatbelt (`sandbox-exec`, macOS) or Landlock ABI 3 (ABI 4 with `connect`) and seccomp (Linux)",
          &["activation::hook", "activation::spawn_reprobe", "activation_sandbox::prepare_with", "activation_sandbox::run_confined"], "docs/reference/unit-file.md",
          |c| super::host_policy::activation_applies(c, |a| &a.confined),
          |c| super::host_policy::activation_resolve(c, |a| &a.confined)),
        g("stem.activation_egress", 1, "stem", Node,
          "every `[[activation]]` command and probe reaches another host only through its stem's egress proxy on loopback — to the `https://` or `http://` hosts its `[activation.confine.egress]` allow-list names, by name, under the node's egress allow-list, the list replaceable while the stem runs — or not at all; a credential is attached by the node's egress gate at the proxy, only where its binding authorises and only for a binding the activation names, its value is never in the command's environment (cleared but for PATH, HOME, USER, LOGNAME, LANG, LC_ALL, LC_CTYPE, TZ, TMPDIR, the declared `env` and the proxy's address) nor — as checked when the stem starts — in a file its profile lets it read (a file moved or linked there afterwards is not seen), and an echo of its bytes is masked in every answer relayed back",
          "`[activation.confine]` on every `[[activation]]` with no `connect` entry (its network through `[activation.confine.egress]`, or none); Seatbelt (`sandbox-exec`, macOS) — Landlock limits a TCP port, not an address",
          &["activation_egress::EgressProxy::start", "activation_sandbox::prepare_with", "activation::hook_with_egress", "EgressCredentials::send_once"], "docs/reference/unit-file.md",
          |c| super::host_policy::activation_applies(c, |a| &a.egress),
          |c| super::host_policy::activation_resolve(c, |a| &a.egress)),
        g("net.confinement", 1, "deployment", Ext,
          "agent pods reach nothing but their gateway",
          "the network: separate pods, an enforcing CNI, a NetworkPolicy",
          &[], "docs/design/confined-fleet.md",
          always,
          external("the reference deployment's test (scripts/test-confined-fleet.sh) or the network's own telemetry — a node cannot observe its own network policy")),
        g("clock.sync", 1, "deployment", Ext,
          "this node's wall clock is within the bound every expiry and freshness check assumes",
          "deployment time-sync (NTP or equivalent)",
            &[], "docs/threat-model.md",
          always,
          external("the deployment's time-sync monitoring; a node cannot verify its own clock against real time (closure plan C11)")),
        g("fed.partner_posture", 1, "federation", Ext,
          "the partner domain runs its side of the edge as this one does: pinned, body-bound, metered, signing its catalogue",
          "the partner's own report — its `GET /gateway/guarantees` under `secure-multi-domain`, exchanged out of band",
          &[], "docs/operations/federation.md",
          fed_role,
          external("the partner's guarantee report; nothing this node checks makes the partner honest")),
        g("fed.non_merger", 1, "federation", Ext,
          "the two domains stay two meshes: no node of one is admitted to the other's gossip",
          "separate CAs and networks per domain; the edge the only path between them",
          &[], "docs/design/federated-domains.md",
          fed_role,
          external("a fact about both domains — the two-mesh suite (`make test-federation`) shows it for its topology; a node sees only its own admissions")),
        // Rev 2: a catalogue is held to the clock too, by a tolerance of the client's own.
        g("fed.clock_agreement", 2, "federation", Ext,
          "the partner's clock agrees with this node's within `CallPolicy::skew_tolerance` for the credentials an edge accepts and within `FederationClient::with_clock_tolerance` for the catalogues a client relies on, 30 s each unless set",
          "time-sync on both sides of the edge",
          &[], "docs/operations/federation.md",
          fed_role,
          external("both domains' time-sync monitoring; a credential's window is wall-clock across the edge (`federation::edge` module doc)")),
    ]
}


/// The guarantee catalogue, generated (plan I2's deferred golden, delivered 2026-10-03): every core
/// descriptor — id, revision, subsystem, kind, promise, what it needs, its enforcement points and
/// docs — and a **state matrix**: each guarantee's resolution on an unstarted node under a few
/// reference configurations, in the build the generator ran under. Never hand-edited; the gate
/// (`guarantee::tests::the_checked_in_guarantee_catalogue_is_current`) fails when the descriptors or
/// their resolutions move, and `UPDATE_GUARANTEE_CATALOGUE=1` regenerates.
pub fn catalogue_markdown(matrix: &[(&str, GuaranteeReport)]) -> String {
    let descs = core_guarantees();
    let mut out = String::new();
    out.push_str("# Guarantee catalogue\n\n**Generated** from `core_guarantees()` (`src/agent/guarantee.rs`); do not edit. Regenerate with `UPDATE_GUARANTEE_CATALOGUE=1 cargo test --lib --features compliance,a2a the_checked_in_guarantee_catalogue_is_current`. A guarantee is a claim the startup report resolves against the node as built and configured — `enforced` · `not_configured` (the setting named) · `not_in_build` (the feature named) · `not_applicable` (the role fact named) · `not_verifiable_here` (external prerequisites, never counted). The plan is `docs/plans/guarantees-and-rule-catalogue.md`; the live report is `guarantee_report()` / `GET /gateway/guarantees`.\n\n");
    out.push_str(&format!("Schema `{REPORT_SCHEMA}` · {} core guarantees.\n\n", descs.len()));
    out.push_str("## The descriptors\n\n| Id | Rev | Subsystem | Kind | Promise | Needs | Enforcement points | Docs |\n|---|---|---|---|---|---|---|---|\n");
    let esc = |t: &str| t.replace('|', "\\|");
    for d in &descs {
        // Each row carries `<a id="<id>">`, so a page can link one guarantee (feature-pages plan P4).
        out.push_str(&format!("| <a id=\"{}\"></a>`{}` | {} | {} | {:?} | {} | {} | {} | `{}` |\n", d.id, d.id, d.revision, d.subsystem, d.kind, esc(d.promise), esc(d.needs),
            d.enforcement_points.iter().map(|e| format!("`{}`", esc(e))).collect::<Vec<_>>().join(", "), d.docs));
    }
    out.push_str("\n## The state matrix\n\nEach guarantee's resolution on an **unstarted** node (nothing attached) under the reference configurations, in the build the generator ran under (`compliance,a2a`, which implies `gateway` + `tls`). A column is a configuration, a cell is the state the report would log at `start()`; what is missing or not applicable is on the report itself, not here.\n\n");
    out.push_str("| Id |");
    for (name, _) in matrix { out.push_str(&format!(" {name} |")); }
    out.push_str("\n|---|");
    for _ in matrix { out.push_str("---|"); }
    out.push('\n');
    for d in &descs {
        out.push_str(&format!("| `{}` |", d.id));
        for (_, r) in matrix {
            out.push_str(&format!(" {} |", r.entry(d.id).map(|e| e.resolution.state()).unwrap_or("—")));
        }
        out.push('\n');
    }
    out
}

/// The catalogue's JSON half: the descriptors, build-independent.
pub fn catalogue_json() -> String {
    #[derive(Serialize)]
    struct Row<'a> { id: &'a str, revision: u32, subsystem: &'a str, kind: GuaranteeKind, promise: &'a str, needs: &'a str, enforcement_points: &'a [&'a str], docs: &'a str }
    #[derive(Serialize)]
    struct Doc<'a> { schema: &'static str, guarantees: Vec<Row<'a>> }
    let descs = core_guarantees();
    let rows = descs.iter().map(|d| Row { id: d.id, revision: d.revision, subsystem: d.subsystem, kind: d.kind, promise: d.promise, needs: d.needs, enforcement_points: d.enforcement_points, docs: d.docs }).collect();
    serde_json::to_string_pretty(&Doc { schema: REPORT_SCHEMA, guarantees: rows }).unwrap_or_else(|_| "{}".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GossipAgent, GossipConfig, NodeId};

    fn agent(cfg: GossipConfig) -> GossipAgent {
        GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), cfg)
    }
    fn state(r: &GuaranteeReport, id: &str) -> &'static str {
        r.entry(id).unwrap_or_else(|| panic!("{id} registered")).resolution.state()
    }

    /// **Post-360 plan row T.** A node holding the fleet CA key (the `auto_cert_dir` default) is told so
    /// prominently at start, with the consequence and the remedy — unless it was explicitly started as
    /// `dev`. A node without `[tls]`, or with a pre-issued certificate and no CA key, gets no warning.
    #[cfg(feature = "tls")]
    #[test]
    fn a_node_holding_the_ca_key_is_warned_unless_it_chose_dev() {
        use crate::config::TlsConfig;
        let dir = std::env::temp_dir().join(format!("myc-row-t-{}", crate::test_util::alloc_port()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ca-key.pem"), b"placeholder").unwrap();
        let with_ca_key = |profile: Option<&str>| {
            let mut cfg = GossipConfig::default();
            cfg.tls = Some({
                let mut tls = TlsConfig::default();
                tls.auto_cert_dir = dir.clone();
                tls
            });
            cfg.profile = profile.map(str::to_string);
            agent(cfg).guarantee_report()
        };
        let w = ca_key_on_node_warning(&with_ca_key(None)).expect("no profile: warned");
        assert!(w.contains("every node") && w.contains("mycelium tls issue"), "names the consequence and the remedy: {w}");
        assert!(ca_key_on_node_warning(&with_ca_key(Some("secure-single-domain"))).is_some(), "a non-dev profile: warned");
        assert!(ca_key_on_node_warning(&with_ca_key(Some("dev"))).is_none(), "an explicit dev profile accepts it");
        assert!(ca_key_on_node_warning(&agent(GossipConfig::default()).guarantee_report()).is_none(), "no [tls]: nothing to warn about");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **`mesh.signed_writes` is enforced wherever `[tls]` is** (post-360 plan row F2): the refusal of an
    /// unsigned KV frame waits on no setting, so the guarantee resolves on the
    /// transport alone. Seen failing first on 4251d50a: `not_configured` under `[tls]` with the default.
    #[cfg(feature = "tls")]
    #[test]
    fn mesh_signed_writes_is_enforced_under_tls_by_default() {
        use crate::config::TlsConfig;
        assert_eq!(state(&agent(GossipConfig::default()).guarantee_report(), "mesh.signed_writes"), "not_configured", "no [tls]: nothing is signed");
        let mut cfg = GossipConfig::default();
        cfg.tls = Some(TlsConfig::default());
        assert_eq!(state(&agent(cfg).guarantee_report(), "mesh.signed_writes"), "enforced", "[tls] alone");
    }

    /// **Post-360 plan row S:** a TLS node that says nothing about identity proofs enforces them —
    /// `id.proofs_required` resolves `enforced` from the default; an explicit `false` is
    /// `not_configured`; without `[tls]` the setting is inert and the report says `[tls]` is what is
    /// missing, not the flag. Seen failing first on 4251d50a.
    #[cfg(feature = "tls")]
    #[test]
    fn id_proofs_required_resolves_enforced_by_default() {
        use crate::config::TlsConfig;
        let dir = std::env::temp_dir().join(format!("myc-row-s-{}", crate::test_util::alloc_port()));
        let tls = |proofs: Option<bool>| {
            let mut cfg = GossipConfig::default();
            cfg.tls = Some({
                let mut tls = TlsConfig::default();
                tls.auto_cert_dir = dir.clone();
                tls
            });
            if let Some(p) = proofs { cfg.require_identity_proofs = p; }
            agent(cfg).guarantee_report()
        };
        assert_eq!(state(&tls(None), "id.proofs_required"), "enforced", "the default enforces");
        assert_eq!(state(&tls(Some(false)), "id.proofs_required"), "not_configured", "an explicit false opts out");
        let bare = agent(GossipConfig::default()).guarantee_report();
        assert_eq!(state(&bare, "id.proofs_required"), "not_configured");
        let missing = format!("{:?}", bare.entry("id.proofs_required").unwrap().resolution);
        assert!(missing.contains("[tls]"), "without TLS the missing piece is [tls], not the flag: {missing}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every core id is unique, and the registry starts with exactly the core set.
    #[test]
    fn the_core_registry_has_unique_ids() {
        let ids = core_ids();
        let mut dedup = ids.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(ids.len(), dedup.len(), "duplicate core id");
        let r = agent(GossipConfig::default()).guarantee_report();
        assert_eq!(r.entries.len(), ids.len());
        assert_eq!(r.schema, REPORT_SCHEMA);
        assert!(!r.started);
        assert_eq!(r.config_digest.len(), 64);
    }

    /// A default node runs no gateway: every gateway guarantee is `NotApplicable` with the role fact,
    /// not unmet — and the external prerequisites are unresolved, never met.
    #[test]
    fn a_node_with_no_gateway_does_not_fail_a_gateway_guarantee() {
        let r = agent(GossipConfig::default()).guarantee_report();
        for id in ["gw.not_open", "gw.tls", "ae.authorised_at_seam", "audit.sink"] {
            assert_eq!(state(&r, id), "not_applicable", "{id}");
            let (_, because) = r.not_applicable().into_iter().find(|(i, _)| *i == id).unwrap();
            assert!(because.contains("http_port"), "the role fact is named: {because}");
        }
        assert!(!r.unmet().contains(&"gw.not_open"), "not applicable is not unmet");
        for id in ["net.confinement", "clock.sync"] {
            assert_eq!(state(&r, id), "not_verifiable_here", "{id}");
            assert!(r.unresolved().contains(&id));
            assert!(!r.unmet().contains(&id), "an external prerequisite is never counted, either way");
        }
    }

    /// `NotApplicable` is never a waiver: once the role fact holds, an unmet guarantee is unmet.
    #[test]
    fn once_a_gateway_is_configured_its_guarantees_apply_and_an_open_one_is_unmet() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        let r = agent(cfg).guarantee_report();
        assert_eq!(state(&r, "gw.not_open"), "not_configured");
        assert!(r.unmet().contains(&"gw.not_open"));
        assert!(r.node_requirements_satisfied(), "under `dev` nothing is required, and the report says what is not enforced anyway");
        assert!(r.required_unmet().is_empty());
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        cfg.gateway_auth_token = Some("s3cret".into());
        let r = agent(cfg).guarantee_report();
        assert_eq!(state(&r, "gw.not_open"), "enforced");
        assert!(!r.unmet().contains(&"gw.not_open"));
    }

    /// A setting this build cannot act on reads `NotInBuild`, never `NotConfigured` — the report
    /// distinguishes *you did not set it* from *this build could not honour it*.
    #[cfg(not(feature = "compliance"))]
    #[test]
    fn a_compliance_guarantee_reads_not_in_build_without_the_feature() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        let r = agent(cfg).guarantee_report();
        for id in ["gw.token_tables", "gw.oidc", "audit.chain", "audit.sink"] {
            assert_eq!(state(&r, id), "not_in_build", "{id}");
        }
    }

    /// Single sign-on that nobody set is not reported as missing.
    #[cfg(feature = "compliance")]
    #[test]
    fn a_node_without_single_sign_on_does_not_miss_it() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        let r = agent(cfg).guarantee_report();
        for id in ["gw.oidc", "id.oidc_exchange", "id.oidc_exchanged_token"] {
            assert_eq!(state(&r, id), "not_applicable", "{id}");
        }
    }

    /// Before the start, as `mycelium doctor` asks, the certificate in the file says whether this node's revocations will count.
    #[cfg(feature = "tls")]
    #[test]
    fn the_certificate_in_the_file_is_judged_before_the_start() {
        let dir = std::env::temp_dir().join(format!("mycelium-cert-in-file-{}", fastrand::u64(..)));
        let (ca, node) = (dir.join("ca"), NodeId::new("127.0.0.1", 9).unwrap());
        mycelium_core::tls::mint_ca_at(&ca, None, 0).unwrap();
        let (cert, key) = mycelium_core::tls::issue_node_cert(&ca, &node, &dir.join("out")).unwrap();
        let of = |port: u16, cert: std::path::PathBuf| {
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = dir.join("out");
            tls.cert_pem = Some(cert);
            tls.key_pem = Some(key.clone());
            cfg.tls = Some(tls);
            let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
            state(&a.guarantee_report(), "id.revocation_authority").to_string()
        };
        let got = [of(9, cert.clone()), of(10, cert), of(9, dir.join("nothing"))];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, ["enforced", "not_configured", "not_configured"], "its own, another node's, none");
    }

    #[cfg(feature = "compliance")]
    #[test]
    fn a_compliance_guarantee_resolves_on_its_setting_with_the_feature() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        let r = agent(cfg.clone()).guarantee_report();
        assert_eq!(state(&r, "gw.token_tables"), "not_configured");
        cfg.gateway_named_tokens = vec![crate::GatewayNamedToken::new("ops", "t", vec!["*".into()])];
        let r = agent(cfg).guarantee_report();
        assert_eq!(state(&r, "gw.token_tables"), "enforced");
        assert_eq!(state(&r, "gw.not_open"), "enforced", "a token table closes the gateway");
    }

    /// **#989: `audit.chain` rev 2 resolves on the store that keeps a sealed record.** Under a live-entry cap
    /// (`max_store_entries`) the store can refuse the record's new key and the governance action proceeds
    /// unsealed, so the promise is not kept and the guarantee reads `not_configured`, naming the cap — in the
    /// report, `unmet()` and a profile's `check`. `audit.sink` rev 2 still resolves on the attachment, because its
    /// promise now states what the drain keeps: a record not mirrored is counted, and stays in the chain. Seen
    /// failing first: the capped node read `audit.chain` `enforced`.
    #[cfg(feature = "compliance")]
    #[test]
    fn audit_chain_reads_not_configured_under_a_store_cap() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        cfg.tls = Some(crate::TlsConfig::default());
        let r = agent(cfg.clone()).guarantee_report();
        assert_eq!(state(&r, "audit.chain"), "enforced", "uncapped, every sealed record is kept");
        cfg.max_store_entries = 10_000;
        let r = agent(cfg).guarantee_report();
        assert_eq!(state(&r, "audit.chain"), "not_configured", "a cap can refuse a sealed record");
        let Resolution::NotConfigured { missing } = &r.entry("audit.chain").unwrap().resolution else { unreachable!() };
        assert!(missing.contains("max_store_entries"), "the setting is named: {missing}");
        assert!(r.unmet().contains(&"audit.chain"));
        let failure = check(&r, &SECURE_SINGLE_DOMAIN).unwrap_err();
        assert!(failure.unmet.iter().any(|(i, ..)| *i == "audit.chain"), "a profile requiring it refuses: {failure}");
        let sink = r.entry("audit.sink").unwrap();
        assert_eq!(sink.revision, 3);
        assert!(sink.promise.contains("audit_sink_unmirrored"), "the sink's promise states the count: {}", sink.promise);
    }

    /// Persistence: the sync-mode and cipher guarantees apply only once persistence is configured,
    /// and resolve on their own settings after that.
    #[test]
    fn persistence_guarantees_follow_the_configuration() {
        let r = agent(GossipConfig::default()).guarantee_report();
        assert_eq!(state(&r, "persist.configured"), "not_configured");
        assert_eq!(state(&r, "persist.sync_mode"), "not_applicable");
        assert_eq!(state(&r, "at_rest.cipher"), "not_applicable");
        let mut cfg = GossipConfig::default();
        cfg.persistence = Some({
            let mut persistence = crate::config::PersistenceConfig::new(std::env::temp_dir().join(format!("g-{}", crate::test_util::alloc_port())));
            persistence.snapshot_wal_threshold = 1_000_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
        let r = agent(cfg).guarantee_report();
        assert_eq!(state(&r, "persist.configured"), "enforced");
        assert_eq!(state(&r, "persist.sync_mode"), "not_configured", "the default sync mode is async");
        assert_eq!(state(&r, "at_rest.cipher"), "not_configured");
    }

    /// A registration from outside the core: accepted once, refused as a duplicate, refused as an
    /// override of a core id — a requirement must not vanish with, or be redefined by, its registrar.
    #[test]
    fn registrations_are_unique_and_cannot_override_the_core() {
        let a = agent(GossipConfig::default());
        let mine = || GuaranteeDescriptor::new("companion.thing", 1, "companion", GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None, |v| if v.config().persistence.is_none() { Resolution::NotConfigured { missing: "[persistence]" } } else { Resolution::Enforced });
        a.register_guarantee(mine()).expect("first registration");
        let dup = a.register_guarantee(mine()).unwrap_err();
        assert!(dup.to_string().contains("already registered"), "{dup}");
        let core = a.register_guarantee(GuaranteeDescriptor::new("egress.allow_list", 9, "x", GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None, |_| Resolution::Enforced)).unwrap_err();
        assert!(core.to_string().contains("core guarantee"), "{core}");
        let r = a.guarantee_report();
        assert_eq!(state(&r, "companion.thing"), "not_configured", "the companion's check read the config through the view");
        assert_eq!(state(&r, "egress.allow_list"), "not_configured", "the core result stood");
    }

    /// A registration racing the lifecycle boundary is either in the registry the boundary's report reads, or
    /// refused — never accepted after that read. Before the fix `register` read `started` before taking the
    /// registry's lock: a registration that read it unset, then waited on the lock while `start()` marked the
    /// boundary and computed its report, was pushed after it and returned `Ok` — absent from the startup report and
    /// the profile check. Here the test thread stands in for the report: it holds the registry, marks the boundary
    /// once the racer is under way, and reads what is registered.
    #[test]
    fn a_registration_racing_the_boundary_is_in_its_report_or_refused() {
        let a = agent(GossipConfig::default());
        let ctx = Arc::clone(&a.task_ctx);
        // Each round lands the boundary at a different point of the racer's call; one round suffices on the
        // unfixed code about half the time, so the rounds make the interleaving all but certain.
        for round in 0..200 {
            let id: GuaranteeId = Box::leak(format!("companion.racer{round}").into_boxed_str());
            ctx.started.store(false, std::sync::atomic::Ordering::Release);
            let regs = ctx.guarantees.lock();
            let (tx, rx) = std::sync::mpsc::channel();
            let racer = {
                let ctx = Arc::clone(&ctx);
                std::thread::spawn(move || {
                    let desc = GuaranteeDescriptor::new(id, 1, "companion", GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None, |_| Resolution::Enforced);
                    tx.send(()).unwrap();
                    register(&ctx, desc)
                })
            };
            rx.recv().unwrap();
            ctx.started.store(true, std::sync::atomic::Ordering::Release);
            let reported: Vec<GuaranteeId> = regs.iter().map(|g| g.id).collect();
            drop(regs);
            let outcome = racer.join().unwrap();
            assert!(
                outcome.is_err() || reported.contains(&id),
                "round {round}: a registration was accepted after the boundary's report read the registry, and is absent from it"
            );
            assert!(outcome.unwrap_err().to_string().contains("after start()"));
        }
    }

    /// The lock-order table's row for the registry: a resolver runs outside the registry's lock, in
    /// `resolve_ignoring_role` as in `report`. A companion's resolver is arbitrary code; held across it, the lock
    /// deadlocks one that reads the node's report. Before the fix `resolve_ignoring_role` called the resolver under it.
    #[test]
    fn resolve_ignoring_role_runs_the_resolver_outside_the_registry_lock() {
        let a = agent(GossipConfig::default());
        let mut desc = GuaranteeDescriptor::new("companion.reader", 1, "companion", GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None, |_| Resolution::Enforced);
        desc.resolve = Arc::new(|c: &TaskCtx| match c.guarantees.try_lock() {
            Some(_) => Resolution::Enforced,
            None => Resolution::NotConfigured { missing: "the registry's lock was held across the resolver" },
        });
        a.register_guarantee(desc).expect("registered before start");
        assert_eq!(resolve_ignoring_role(&a.task_ctx, "companion.reader"), Some(Resolution::Enforced));
        assert_eq!(state(&a.guarantee_report(), "companion.reader"), "enforced", "the report already resolves outside it");
    }

    /// `dev` is the default, requires nothing, and the report says it was not selected.
    #[test]
    fn the_dev_profile_requires_nothing_and_the_report_says_so() {
        let r = agent(GossipConfig::default()).guarantee_report();
        let p = r.profile.as_ref().expect("a profile is always reported");
        assert_eq!((p.name, p.revision, p.selected), ("dev", 1, false));
        assert!(p.required.is_empty());
        assert!(check(&r, &DEV).is_ok());
        let mut cfg = GossipConfig::default();
        cfg.profile = Some("dev".into());
        assert!(agent(cfg).guarantee_report().profile.unwrap().selected);
    }

    /// An unknown profile name is refused by `validate()`, naming the known ones.
    #[test]
    fn an_unknown_profile_name_is_refused_by_validate() {
        let mut cfg = GossipConfig::default();
        cfg.profile = Some("prod".into());
        let e = cfg.validate().unwrap_err();
        assert!(matches!(e, GossipError::InvalidField { field: "profile", .. }), "{e}");
        assert!(e.to_string().contains("secure-single-domain"), "{e}");
        let mut ok = GossipConfig::default();
        ok.profile = Some("secure-single-domain".into());
        assert!(ok.validate().is_ok());
    }

    /// Plan G10 and G11 at the profile: a required guarantee that does not apply passes; a required
    /// id the registry does not hold refuses — a requirement does not vanish with its registrar.
    #[test]
    fn a_requirement_that_does_not_apply_passes_and_an_unknown_one_refuses() {
        let r = agent(GossipConfig::default()).guarantee_report(); // no gateway
        let gw_only = Profile { name: "t", revision: 1, required: &["gw.not_open"], about: "" };
        assert!(check(&r, &gw_only).is_ok(), "not applicable is not unmet");
        let ghost = Profile { name: "t", revision: 1, required: &["wiki.nothing"], about: "" };
        let e = check(&r, &ghost).unwrap_err();
        assert_eq!(e.unknown, vec!["wiki.nothing"]);
        assert!(e.to_string().contains("does not vanish"), "{e}");
    }

    /// **P2: the consensus safety profile is a node fact now.** `cons.safety_profile` was an external
    /// prerequisite — "chosen per proposal, nothing validates it" — so no profile could require it. Since
    /// rev 2 it resolves on `consensus_require_electorate`, which makes the engine's door refuse a
    /// safety-sensitive proposal outside an electorate group: `enforced` when set, `not_configured`
    /// otherwise, `not_applicable` in a build without `consensus` (nothing proposes). Seen failing first:
    /// the entry read `not_verifiable_here` with the requirement set.
    #[test]
    fn the_consensus_safety_profile_resolves_on_the_electorate_requirement() {
        let r = agent(GossipConfig::default()).guarantee_report();
        assert_eq!(r.entry("cons.safety_profile").unwrap().kind, GuaranteeKind::NodeEnforced);
        let mut cfg = GossipConfig::default();
        cfg.consensus_require_electorate = true;
        let required = agent(cfg).guarantee_report();
        if cfg!(feature = "consensus") {
            assert_eq!(state(&r, "cons.safety_profile"), "not_configured");
            assert!(r.unmet().contains(&"cons.safety_profile"));
            assert_eq!(state(&required, "cons.safety_profile"), "enforced");
        } else {
            assert_eq!(state(&r, "cons.safety_profile"), "not_applicable");
            assert_eq!(state(&required, "cons.safety_profile"), "not_applicable");
        }
    }

    /// **`ae.recorded_before_dispatch` rev 2: only a `Strict` evidence journal keeps the promise.** Under `Lenient` a
    /// dispatch proceeds when its record could not be established (a full queue, a failed write, a lost
    /// acknowledgement), so "every decision that lets an action run is journalled, fsynced, before the action is dispatched" is not kept, and the
    /// guarantee reads `not_configured`, naming the `Strict` profile. Every reader of the resolution follows: the report's
    /// entry and `unmet()`, a profile's `check` (what `start()` refuses on), and the confinement report's
    /// `evidence_journal` setting. Seen failing first: the `Lenient` node read `enforced` everywhere.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn a_lenient_evidence_journal_does_not_enforce_recorded_before_dispatch() {
        use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
        let dir = std::env::temp_dir().join(format!("g-lenient-{}", crate::test_util::alloc_port()));
        std::fs::create_dir_all(&dir).unwrap();
        for profile in [EvidenceProfile::Strict, EvidenceProfile::Lenient] {
            let mut cfg = GossipConfig::default();
            cfg.http_port = Some(crate::test_util::alloc_port());
            let a = agent(cfg);
            a.with_evidence_journal(EvidenceJournal::open(dir.join(format!("{profile:?}.log")), profile).unwrap());
            a.with_action_evaluator(std::sync::Arc::new(crate::ReferenceEvaluator::new("rev-lenient")));
            let r = a.guarantee_report();
            let id = "ae.recorded_before_dispatch";
            let failure = check(&r, &SECURE_SINGLE_DOMAIN).unwrap_err();
            let in_refusal = failure.unmet.iter().any(|(i, ..)| *i == id);
            let confined = a.confinement_report().evidence_journal;
            if profile == EvidenceProfile::Strict {
                assert_eq!(state(&r, id), "enforced", "a Strict journal keeps the promise");
                assert!(!r.unmet().contains(&id) && !in_refusal);
                assert_eq!(confined, crate::agent::confinement::Setting::Set);
            } else {
                assert_eq!(state(&r, id), "not_configured", "a Lenient journal lets a dispatch proceed unrecorded");
                let Resolution::NotConfigured { missing } = &r.entry(id).unwrap().resolution else { unreachable!() };
                assert!(missing.contains("Strict"), "the remedy is named: {missing}");
                assert!(r.unmet().contains(&id), "unmet in the report");
                assert!(in_refusal, "a profile requiring it refuses: {failure}");
                assert_eq!(confined, crate::agent::confinement::Setting::Unset);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SR1 promise 5: `gw.extra_routes_auth` is a guarantee with an id, resolving `enforced` with the default-closed
    /// layer on a gateway with a credential model and `not_configured` on an open one, and both secure profiles
    /// require it. Seen failing first: the class was DOC-ONLY and no id resolved.
    #[cfg(feature = "gateway")]
    #[test]
    fn the_extra_routes_guarantee_reads_enforced_with_the_default_closed_layer() {
        let node = |token: Option<&str>| {
            let mut cfg = GossipConfig::default();
            cfg.http_port = Some(1);
            cfg.gateway_auth_token = token.map(str::to_owned);
            agent(cfg)
        };
        assert_eq!(state(&node(Some("secret")).guarantee_report(), "gw.extra_routes_auth"), "enforced");
        assert_eq!(state(&node(None).guarantee_report(), "gw.extra_routes_auth"), "not_configured", "an open gateway gates nothing");
        for profile in [&SECURE_SINGLE_DOMAIN, &SECURE_MULTI_DOMAIN] {
            assert!(profile.required.contains(&"gw.extra_routes_auth"), "{} requires it", profile.name);
        }
    }

    /// The secure profile's set is pinned (the readiness checklist copies it; a change is a revision
    /// bump and a release note), every id is a core guarantee, and none is an external prerequisite.
    #[test]
    fn the_secure_profiles_required_set_is_pinned() {
        assert_eq!(SECURE_SINGLE_DOMAIN.revision, 9);
        assert_eq!(SECURE_SINGLE_DOMAIN.required, &[
            "mesh.tls", "mesh.signed_writes", "id.proofs_required", "gw.not_open", "gw.exposed_closed", "gw.extra_routes_auth", "gw.tls", "gw.caller_profile",
            "ae.authorised_at_seam", "ae.recorded_before_dispatch", "prov.enforcement",
            // Rev 9: whom a provider lets speak for a client.
            "prov.gateways_named",
            "a2a.admission",
            "authz.execution_authority", "authz.durable_epochs", "audit.chain", "egress.allow_list",
            "persist.configured", "persist.sync_mode", "persist.unreadable_refused", "id.ca_key_off_node",
            "cons.safety_profile",
            // Rev 7 (SR3): the capability host's confinement and the stem's activations.
            "host.component_bounded", "host.component_no_ambient", "host.install_signed",
            // Rev 8 (#1076): a signed install is also a namespaced one.
            "host.install_namespaced",
            "stem.activation_confined", "stem.activation_egress",
        ]);
        assert!(!SECURE_SINGLE_DOMAIN.required.contains(&"host.os_bounded"), "an external prerequisite is listed, never required");
        let r = agent(GossipConfig::default()).guarantee_report();
        for id in SECURE_SINGLE_DOMAIN.required {
            assert!(core_ids().contains(id), "{id} is a core guarantee");
            assert_eq!(r.entry(id).unwrap().kind, GuaranteeKind::NodeEnforced, "{id}: an external prerequisite can never be met from inside the node");
        }
    }

    /// Y7: `secure-multi-domain` (rev 5) is the single-domain set, at its revision, and the seven
    /// federation node facts. Copied rather than named (a `const` slice cannot be concatenated), so a
    /// change to the single-domain set fails here until this profile moves with it, in the open.
    #[test]
    fn the_multi_domain_profile_is_the_single_domain_set_and_the_family() {
        assert_eq!(SECURE_MULTI_DOMAIN.revision, 5);
        let (single, family) = SECURE_MULTI_DOMAIN.required.split_at(SECURE_SINGLE_DOMAIN.required.len());
        assert_eq!(single, SECURE_SINGLE_DOMAIN.required, "the single-domain set, in its order — move rev 5 with rev {}", SECURE_SINGLE_DOMAIN.revision);
        assert_eq!(family, FED_NODE_IDS, "and the federation family's node facts");
        let r = agent(GossipConfig::default()).guarantee_report();
        for id in SECURE_MULTI_DOMAIN.required {
            assert!(core_ids().contains(id), "{id} is a core guarantee");
            assert_eq!(r.entry(id).unwrap().kind, GuaranteeKind::NodeEnforced, "{id}: an external prerequisite can never be met from inside the node");
        }
        for id in FED_EXTERNAL_IDS {
            assert_eq!(r.entry(id).unwrap().kind, GuaranteeKind::ExternalPrerequisite, "{id} is listed, never required");
            assert!(!SECURE_MULTI_DOMAIN.required.contains(id), "{id}: only the partner could show it");
        }
        assert_eq!(profile_named("secure-multi-domain").map(|p| p.name), Some("secure-multi-domain"));
        assert!(crate::config::PROFILE_NAMES.contains(&"secure-multi-domain"), "validate() accepts the name");
        let every_fed: Vec<_> = core_ids().into_iter().filter(|id| id.starts_with("fed.")).collect();
        let named: Vec<_> = FED_NODE_IDS.iter().chain(FED_EXTERNAL_IDS).copied().collect();
        assert_eq!(every_fed, named, "the family is exactly these ten, in the catalogue's order");
    }

    const FED_NODE_IDS: &[&str] = &["fed.domain_enforced", "fed.pinned", "fed.body_bound", "fed.partner_slots", "fed.caller_named", "fed.catalogue_signed", "fed.partner_egress"];
    const FED_EXTERNAL_IDS: &[&str] = &["fed.partner_posture", "fed.non_merger", "fed.clock_agreement"];

    /// Y7, G10: a node that attaches neither an edge nor a client faces no partner — every side-specific
    /// guarantee and the three external prerequisites read `not_applicable` and are not listed as
    /// unresolved, while `fed.domain_enforced`, a posture every member of a federating domain holds,
    /// still applies.
    #[test]
    fn the_federation_family_does_not_apply_to_a_node_that_faces_no_partner() {
        let r = agent(GossipConfig::default()).guarantee_report();
        assert_eq!(state(&r, "fed.domain_enforced"), "not_configured");
        for id in FED_NODE_IDS.iter().skip(1).chain(FED_EXTERNAL_IDS) {
            assert_eq!(state(&r, id), "not_applicable", "{id}");
        }
        let unresolved = r.unresolved();
        for id in FED_EXTERNAL_IDS {
            assert!(!unresolved.contains(id), "{id} is moot here, not unresolved");
        }
        assert!(unresolved.contains(&"net.confinement") && unresolved.contains(&"clock.sync"), "the others still listed: {unresolved:?}");
    }

    /// Which one federation setting a fully-configured node drops, for the per-guarantee refusals.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[derive(Clone, Copy, PartialEq)]
    enum FedDrop { Nothing, DomainOpen, Pins, Slots, Credential, EgressEmpty, EgressOmitsPartner }

    /// A node under `secure-multi-domain` with an edge and a client, every federation setting met
    /// but `drop`. Returns the refusal and the live report.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    async fn under_multi_domain_dropping(drop: FedDrop) -> (String, GuaranteeReport) {
        use crate::federation::{call::CallPolicy, client::{FederationClient, GatewayEndpoint}, edge::FederationEdge, DomainId, DomainPolicy, TrustBundle};
        use std::time::Duration;
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(crate::test_util::alloc_port());
        cfg.profile = Some("secure-multi-domain".into());
        if drop != FedDrop::DomainOpen {
            cfg.domain_profile = crate::config::DomainProfile::Enforced;
            cfg.swim_failure_detector = false;
            cfg.tls = Some({
                let mut tls = crate::config::TlsConfig::default();
                tls.auto_cert_dir = std::env::temp_dir().join(format!("mycelium-y7-{port}"));
                tls
            });
        }
        if drop != FedDrop::Credential { cfg.gateway_auth_token = Some("a-real-secret".into()); }
        cfg.egress.allow_hosts = match drop {
            FedDrop::EgressEmpty => vec![],
            FedDrop::EgressOmitsPartner => vec!["elsewhere.example".into()],
            _ => vec!["beta.example".into()],
        };
        let alpha = DomainId::new("alpha.example").unwrap();
        let beta = DomainId::new("beta.example").unwrap();
        let key = |b: u8| ed25519_dalek::SigningKey::from_bytes(&[b; 32]);
        let edge = FederationEdge::new(
            alpha.clone(), key(1), ["demo/whoami"],
            DomainPolicy { domain: alpha.clone(), revision: 1, grants: vec![(beta.clone(), "demo/whoami".into())] },
            TrustBundle::trusting([(beta.clone(), key(2).verifying_key().to_bytes())]),
            CallPolicy { max_in_flight_per_partner: if drop == FedDrop::Slots { 0 } else { 4 }, ..CallPolicy::default() },
        );
        let mut entry = crate::federation::PartnerTrust::new(beta.clone(), key(2).verifying_key().to_bytes());
        if drop != FedDrop::Pins { entry.tls_spki_sha256 = vec![[7; 32]]; }
        let client = FederationClient::new(
            alpha, "alpha-gw", key(1), entry,
            vec![GatewayEndpoint { id: "b1".into(), base_url: "https://beta.example:8443".into() }],
            4, Duration::from_secs(30),
        ).unwrap();
        let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg)
            .with_federation_edge(Arc::new(edge))
            .with_federation_clients([Arc::new(client)]);
        let e = a.start().await.expect_err("the rest of the single-domain set is unmet, so start() refuses").to_string();
        assert!(e.contains("profile `secure-multi-domain` rev 5"), "{e}");
        assert!(!a.guarantee_report().started, "the boundary was not passed");
        (e, a.guarantee_report())
    }

    /// The one federation id `drop` should leave unmet.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    async fn refuses_naming_only(drop: FedDrop, id: &str) {
        let (e, r) = under_multi_domain_dropping(drop).await;
        assert!(e.contains(&format!("[{id}: not_configured")), "{id} is named as unmet: {e}");
        for other in FED_NODE_IDS.iter().filter(|o| **o != id) {
            assert!(!e.contains(&format!("[{other}:")), "only {id} of the family is unmet, not {other}: {e}");
            assert_eq!(state(&r, other), "enforced", "{other} with {id} dropped");
        }
    }

    /// Y7's exit, shown for each of the seven but `fed.body_bound` and `fed.catalogue_signed`, which no
    /// edge or client can leave unmet: a node under `secure-multi-domain` with one required federation
    /// guarantee unmet refuses `start()`, naming it and none of the others. Seen failing first with each
    /// resolver planted to answer `enforced` (no id named), then with the family planted out of the profile's required set (no id named).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_refuses_naming_fed_domain_enforced() { refuses_naming_only(FedDrop::DomainOpen, "fed.domain_enforced").await; }
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_refuses_naming_fed_pinned() { refuses_naming_only(FedDrop::Pins, "fed.pinned").await; }
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_refuses_naming_fed_partner_slots() { refuses_naming_only(FedDrop::Slots, "fed.partner_slots").await; }
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_refuses_naming_fed_caller_named() { refuses_naming_only(FedDrop::Credential, "fed.caller_named").await; }
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_refuses_naming_fed_partner_egress() {
        refuses_naming_only(FedDrop::EgressEmpty, "fed.partner_egress").await;
        refuses_naming_only(FedDrop::EgressOmitsPartner, "fed.partner_egress").await;
    }

    /// The contrast the seven rest on: with every federation setting met, the refusal names no `fed.*`
    /// id (what it names is the rest of the single-domain set), and the externals are listed as
    /// unresolved because this node now faces a partner.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn multi_domain_with_every_federation_setting_names_no_fed_id() {
        let (e, r) = under_multi_domain_dropping(FedDrop::Nothing).await;
        assert!(!e.contains("[fed."), "no federation id unmet: {e}");
        for id in FED_NODE_IDS { assert_eq!(state(&r, id), "enforced", "{id}"); }
        let unresolved = r.unresolved();
        for id in FED_EXTERNAL_IDS {
            assert!(unresolved.contains(id), "{id} is listed now that a partner is faced: {unresolved:?}");
            assert_eq!(state(&r, id), "not_verifiable_here", "{id}");
        }
    }

    /// What counts as loopback for P1's refusal: `127.0.0.0/8`, `::1` and an IPv4-mapped loopback;
    /// never the unspecified addresses, a routable address, a hostname (which `validate()` refuses
    /// before the bind) or anything unparseable — those read as exposed, so the check fails closed.
    #[test]
    fn loopback_is_127_slash_8_and_colon_colon_1_and_nothing_else() {
        for addr in ["127.0.0.1", "127.0.0.2", "127.255.255.254", "::1", "::ffff:127.0.0.1"] {
            assert!(binds_loopback_only(addr), "{addr} is loopback");
        }
        for addr in ["0.0.0.0", "::", "10.0.0.5", "192.168.1.2", "fe80::1", "::ffff:10.0.0.1", "localhost", "", "127.0.0.1 "] {
            assert!(!binds_loopback_only(addr), "{addr} is not loopback");
        }
    }

    /// P1 at the profile: the opt-in reads `not_configured` on `gw.exposed_closed`, so
    /// `secure-single-domain` names the waiver; a credential makes it inert and the guarantee holds.
    #[test]
    fn the_secure_profile_names_the_unauthenticated_opt_in() {
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(crate::test_util::alloc_port());
        cfg.http_addr = "0.0.0.0".into();
        cfg.gateway_allow_unauthenticated = true;
        let r = agent(cfg.clone()).guarantee_report();
        if cfg!(feature = "gateway") {
            assert_eq!(state(&r, "gw.exposed_closed"), "not_configured");
            let e = check(&r, &SECURE_SINGLE_DOMAIN).unwrap_err().to_string();
            assert!(e.contains("gw.exposed_closed") && e.contains("gateway_allow_unauthenticated"), "{e}");
            cfg.gateway_auth_token = Some("s3cret".into());
            assert_eq!(state(&agent(cfg).guarantee_report(), "gw.exposed_closed"), "enforced", "a credential makes the opt-in inert");
        } else {
            assert_eq!(state(&r, "gw.exposed_closed"), "not_in_build");
        }
    }

    /// Plan G5: under `secure-single-domain` an open node refuses to start, naming each unmet
    /// guarantee with what is missing and where to read, and never passes the boundary.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn the_secure_profile_refuses_an_open_node_by_name() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.http_port = Some(crate::test_util::alloc_port());
        cfg.profile = Some("secure-single-domain".into());
        let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let e = a.start().await.unwrap_err().to_string();
        assert!(e.contains("profile `secure-single-domain` rev 9"), "{e}");
        // `cons.safety_profile` is `not_applicable` in a build without `consensus` — nothing proposes there.
        let consensus_id: &[&str] = if cfg!(feature = "consensus") { &["cons.safety_profile"] } else { &[] };
        for id in ["gw.not_open", "mesh.tls", "mesh.signed_writes", "egress.allow_list", "persist.configured", "ae.authorised_at_seam"].iter().chain(consensus_id) {
            assert!(e.contains(id), "{id} is named: {e}");
        }
        assert!(e.contains("not_configured") && e.contains("docs/operations/rbac.md"), "what is missing and where to read: {e}");
        assert!(!a.guarantee_report().started, "the boundary was not passed");
    }

    /// `persist.sync_mode` promises *the write is on disk before the ack*. The writer syncs only when
    /// `force_sync || sync_mode == Flush` (`persistence.rs`, the `Append` arm), and in `Os` an append
    /// is the same `try_send` as in `Async` — so `Os` resolved `enforced` for a mode that enforces
    /// nothing, and `secure-single-domain` admitted a node whose acks were `buffered`. Seen failing
    /// first: the refusal under `Os` did not name `persist.sync_mode`.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn the_secure_profile_names_sync_mode_os_as_not_configured() {
        use crate::config::{PersistenceConfig, SyncMode};
        let base = std::env::temp_dir().join(format!("mycelium-sync-os-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let start_under = |mode: SyncMode| {
            let port = crate::test_util::alloc_port();
            let mut cfg = GossipConfig::default();
            cfg.bind_port = port;
            cfg.http_port = Some(crate::test_util::alloc_port());
            cfg.profile = Some("secure-single-domain".into());
            cfg.persistence = Some({
                let mut persistence = PersistenceConfig::new(base.join(format!("{mode:?}")));
                persistence.sync_mode = mode;
                persistence.snapshot_wal_threshold = 10;
                persistence
            });
            GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg)
        };
        let os = start_under(SyncMode::Os);
        let e = os.start().await.unwrap_err().to_string();
        assert!(e.contains("profile `secure-single-domain` rev 9"), "{e}");
        assert!(e.contains("persist.sync_mode"), "`os` is named as unmet — the writer treats it as `async`: {e}");
        assert!(e.contains("os: the OS buffers"), "what is missing says why: {e}");
        assert_eq!(os.guarantee_report().entry("persist.sync_mode").unwrap().resolution, Resolution::NotConfigured { missing: "sync_mode (os: the OS buffers; an ack is `buffered`)" });

        // The contrast: `Flush` is the mode the promise holds under, and the same refusal does not name it.
        let flush = start_under(SyncMode::Flush);
        let e = flush.start().await.unwrap_err().to_string();
        assert!(!e.contains("persist.sync_mode"), "flush enforces the promise and is not named: {e}");
        assert_eq!(flush.guarantee_report().entry("persist.sync_mode").unwrap().resolution, Resolution::Enforced);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Plan G13: an attachment after `start()` is counted and the report says so, because the block
    /// logged at the boundary did not see it. Before the boundary nothing is counted.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn an_attachment_after_start_is_counted_as_late() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        a.with_provider_enforcement();
        assert_eq!(a.late_attachments(), 0, "before the boundary nothing is late");
        assert!(!a.guarantee_report().started);
        a.start().await.expect("start");
        let r = a.guarantee_report();
        assert!(r.started);
        assert_eq!(r.entry("prov.enforcement").unwrap().resolution, Resolution::Enforced);
        a.with_provider_enforcement(); // a second call is ignored by the attacher, but it is still late
        assert_eq!(a.late_attachments(), 1);
        assert_eq!(a.guarantee_report().late_attachments, 1, "the live report carries the count");
        a.shutdown().await;
    }

    /// Y7: the `fed.*` guarantees read the attached clients, so a set attached after `start()` is one
    /// the logged report never saw — counted like every other late attachment (G13). Seen failing
    /// first: `with_federation_clients` noted nothing, and the count stayed 0.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[tokio::test]
    async fn federation_clients_attached_after_start_are_counted_as_late() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let a = a.with_federation_clients(std::iter::empty());
        assert_eq!(a.late_attachments(), 0, "before the boundary nothing is late");
        a.start().await.expect("start");
        let a = a.with_federation_clients(std::iter::empty());
        assert_eq!(a.late_attachments(), 1, "after it, the attachment is counted");
        a.shutdown().await;
    }

    /// The report's shape is pinned: the serialised form carries the schema id, and every entry's
    /// state is one of the five names — a consumer can switch on them.
    #[test]
    fn the_report_serialises_with_its_schema_and_five_states() {
        let r = agent(GossipConfig::default()).guarantee_report();
        let v: serde_json::Value = serde_json::to_value(&r).unwrap();
        assert_eq!(v["schema"], REPORT_SCHEMA);
        let states: std::collections::BTreeSet<String> = v["entries"].as_array().unwrap().iter().map(|e| e["resolution"]["state"].as_str().unwrap().to_string()).collect();
        for s in states { assert!(["enforced", "not_configured", "not_in_build", "not_applicable", "not_verifiable_here"].contains(&s.as_str()), "{s}"); }
    }

    /// Plan I2's deferred golden, delivered: the generated guarantee catalogue — descriptors and the
    /// state matrix over reference configurations — is checked in and current. Gated under the CI
    /// feature set the matrix is generated in (`compliance,a2a`), so a resolver that moves, a new
    /// guarantee, or a changed descriptor fails here until the document is regenerated in the open.
    #[cfg(all(feature = "compliance", feature = "a2a"))]
    #[test]
    fn the_checked_in_guarantee_catalogue_is_current() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let tmp = std::env::temp_dir().join(format!("mycelium-gcat-{}", std::process::id()));
        let mut persisted = GossipConfig::default();
        persisted.persistence = Some({
            let mut persistence = crate::config::PersistenceConfig::new(tmp.clone());
            persistence.sync_mode = crate::config::SyncMode::Flush;
            persistence.snapshot_wal_threshold = 10;
            persistence
        });
        persisted.egress.allow_hosts = vec!["api.example".into()];
        let mut dev = GossipConfig::default();
        dev.profile = Some("dev".into());
        let mut gateway = GossipConfig::default();
        gateway.http_port = Some(1);
        gateway.gateway_auth_token = Some("t".into());
        let configs = [("default", GossipConfig::default()), ("`dev` profile", dev), ("persistence + egress", persisted), ("gateway + bearer", gateway)];
        let matrix: Vec<(&str, GuaranteeReport)> = configs.iter().map(|(n, c)| (*n, agent(c.clone()).guarantee_report())).collect();
        let md = catalogue_markdown(&matrix);
        let json = catalogue_json();
        let (mp, jp) = (root.join("docs/reference/guarantee-catalogue.md"), root.join("docs/reference/guarantee-catalogue.json"));
        if std::env::var("UPDATE_GUARANTEE_CATALOGUE").is_ok() {
            std::fs::write(&mp, &md).unwrap();
            std::fs::write(&jp, &json).unwrap();
            return;
        }
        let have_md = std::fs::read_to_string(&mp).unwrap_or_default();
        let have_json = std::fs::read_to_string(&jp).unwrap_or_default();
        assert!(have_md == md && have_json == json, "docs/reference/guarantee-catalogue.{{md,json}} are stale: regenerate with UPDATE_GUARANTEE_CATALOGUE=1 cargo test --lib --features compliance,a2a the_checked_in_guarantee_catalogue_is_current");
    }
}
