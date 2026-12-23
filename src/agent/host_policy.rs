//! **The capability host's policy, as the node reports it** — `docs/plans/external-security-review-2026-12-17.md`
//! row SR3.
//!
//! The node promises about itself, and a capability host (the wasm host's provisioner, run by `mycelium-stem` or
//! an embedder) is part of the node's process. `guarantee.rs` cannot see the host — `mycelium-wasm-host` depends
//! on `mycelium`, not the reverse — so the agent that owns the host **attaches a plain-data summary of its policy
//! before `start()`** ([`GossipAgent::attach_host_policy`]), and the core-declared `host.*` guarantees resolve from
//! it: what each component may use (memory, table, deadline, fuel), what it is not granted (filesystem,
//! environment, network, subprocesses), and whose entries install (the provenance policy).
//!
//! The summary is written by the agent that configures the host from the same source — for a stem, its unit file's
//! `[hosts]` table — so the report and the behaviour read one policy. A field the host does not state reads as the
//! **open** answer ([`HostPolicy::from_hosts`] leaves every host fact unbounded and every grant given), so a host
//! that forgets to say what it bounds is reported `not_configured`, never `enforced`.
//!
//! # The states
//!
//! - **No policy attached** — an embedded node, the `mycelium` binary, a stem with no `[hosts]` — every `host.*`
//!   guarantee reads *not_applicable*: this node runs no capability host that it knows of. A `WasmHost` an embedder
//!   drives without a provisioner and without attaching stays invisible to the report; that is a stated limit.
//! - **Attached, no `wasm-component` kind** — `host.component_bounded` and `host.component_no_ambient` read
//!   *not_applicable* (this host runs no component); `host.install_signed` still applies, because a blob install is
//!   decided by the same publisher trust.
//! - **Attached after `start()`** — refused by name, and counted (`late_attachments`): the report was computed and
//!   logged without it.
//!
//! A provisioner built on a node with no policy attached asks [`GossipAgent::require_host_policy`]: refused by name
//! when the selected profile requires a `host.*` guarantee, otherwise warned (and, after `start()`, counted).

use serde::Serialize;

use crate::capability_config::HostsDecl;
use crate::error::GossipError;

/// The longest per-call deadline `host.component_bounded` reads as a bound: 60 s (decided 2026-12-18). A larger one,
/// or none, reads *not_configured*, naming `hosts.call_deadline_ms`.
pub const HOST_CALL_DEADLINE_CAP_MS: u64 = 60_000;

/// The largest per-instance memory limit `host.component_bounded` reads as a bound: 4 GiB, the wasm32 address
/// space. A limit above it bounds nothing a 32-bit guest can reach; `0` admits nothing and is no limit either.
pub const HOST_MEMORY_LIMIT_MAX_BYTES: u64 = crate::capability_config::MAX_HOSTED_MEMORY_LIMIT_BYTES;

/// The artifact kind a host runs components of (`HOSTABLE_KINDS`' `wasm-component`). An artifact kind, not a
/// signal kind: named `…ARTIFACT` so the gateway doors' scan of `…KIND…` constants (`substrate_kind_tests`) does not
/// read it as one.
pub const WASM_COMPONENT_ARTIFACT: &str = "wasm-component";

/// The `host.*` guarantees the core declares and resolves from an attached [`HostPolicy`].
pub const HOST_GUARANTEE_IDS: &[&str] =
    &["host.component_bounded", "host.component_no_ambient", "host.install_signed", "host.install_namespaced", "host.os_bounded"];

/// What a guest component is granted beyond its host functions — the WASI context its instance runs in.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct WasiGrants {
    /// A preopened directory — any.
    pub filesystem: bool,
    /// The host's environment variables or arguments.
    pub environment: bool,
    /// A socket the guest may open, or name lookup.
    pub network: bool,
    /// A way to start a process.
    pub subprocess: bool,
    /// The wall and monotonic clocks.
    pub clocks: bool,
    /// The secure random source.
    pub randomness: bool,
}

impl WasiGrants {
    /// Every grant given — what a host that states nothing is read as.
    pub const AMBIENT: WasiGrants =
        WasiGrants { filesystem: true, environment: true, network: true, subprocess: true, clocks: true, randomness: true };
    /// No filesystem, environment, network or subprocess; the clocks and the random source granted — the wasm
    /// host's context (`WasiCtxBuilder::new().build()`), as `host.component_no_ambient` promises it.
    pub const CLOCKS_AND_RANDOMNESS: WasiGrants =
        WasiGrants { filesystem: false, environment: false, network: false, subprocess: false, clocks: true, randomness: true };
}

/// A capability host's policy, summarised as plain data for the guarantee report (SR3).
///
/// Built from `[hosts]` with [`Self::from_hosts`] — the kinds, the fuel rule and the provenance policy — and then
/// given the host's own facts with the `with_*` setters. Every host fact starts at its open reading: no memory or
/// table limit, no deadline, the threads proposal on, every WASI grant given.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostPolicy {
    /// `[hosts].kinds`: the artifact kinds this host runs.
    pub kinds: Vec<String>,
    /// `[hosts].fuel_per_call`: the budget an entry a non-operator publisher signed runs under (`None`: unmetered).
    pub fuel_per_call: Option<u64>,
    /// `[hosts].operator_fuel_per_call`: the operator's own entries' budget (`None`: unmetered).
    pub operator_fuel_per_call: Option<u64>,
    /// `[hosts].trusted_publishers`: the keys whose entries install here.
    pub trusted_publishers: Vec<String>,
    /// `[hosts].operator_publishers`: which of them are the operator's.
    pub operator_publishers: Vec<String>,
    /// `[hosts].accept_unsigned`: entries with no provenance install here.
    pub accept_unsigned: bool,
    /// `[hosts].trusted_reviewers`: the keys whose acceptance promotes a proposed entry.
    pub trusted_reviewers: Vec<String>,
    /// `[hosts].publisher_namespaces` (SR5): what each trusted key may provide here, as written.
    pub publisher_namespaces: std::collections::BTreeMap<String, Vec<String>>,
    /// The wall-clock bound on each call and on start-up, in milliseconds (`None`: no deadline).
    pub call_deadline_ms: Option<u64>,
    /// The memory limit of one instance, across its memories, in bytes (`None`: no limit).
    pub memory_limit_bytes: Option<u64>,
    /// The table-element limit of one instance (`None`: no limit).
    pub table_elements_limit: Option<u64>,
    /// Whether the threads proposal is compiled into the engine.
    pub threads: bool,
    /// What a guest is granted beyond its host functions.
    pub wasi: WasiGrants,
}

impl Default for HostPolicy {
    /// The open reading of every field: nothing bounded, every grant given, no publisher.
    fn default() -> Self {
        HostPolicy {
            kinds: Vec::new(),
            fuel_per_call: None,
            operator_fuel_per_call: None,
            trusted_publishers: Vec::new(),
            operator_publishers: Vec::new(),
            accept_unsigned: false,
            trusted_reviewers: Vec::new(),
            publisher_namespaces: std::collections::BTreeMap::new(),
            call_deadline_ms: None,
            memory_limit_bytes: None,
            table_elements_limit: None,
            threads: true,
            wasi: WasiGrants::AMBIENT,
        }
    }
}

impl HostPolicy {
    /// What `[hosts]` says: the kinds, the fuel rule and the provenance policy. The host's own facts — its deadline,
    /// memory and table limits, threads and WASI grants — are left at their open reading for the host to state
    /// (`[hosts].call_deadline_ms` absent means the host's default, which only the host knows).
    pub fn from_hosts(h: &HostsDecl) -> Self {
        HostPolicy {
            kinds: h.kinds.clone(),
            fuel_per_call: h.fuel_per_call,
            operator_fuel_per_call: h.operator_fuel_per_call,
            trusted_publishers: h.trusted_publishers.clone(),
            operator_publishers: h.operator_publishers.clone(),
            accept_unsigned: h.accept_unsigned,
            trusted_reviewers: h.trusted_reviewers.clone(),
            publisher_namespaces: h.publisher_namespaces.clone(),
            ..HostPolicy::default()
        }
    }
    /// The per-call deadline the host enforces, in milliseconds (`None`: none).
    pub fn with_call_deadline_ms(mut self, ms: Option<u64>) -> Self {
        self.call_deadline_ms = ms;
        self
    }
    /// The per-instance memory limit the host enforces, in bytes (`None`: none).
    pub fn with_memory_limit_bytes(mut self, bytes: Option<u64>) -> Self {
        self.memory_limit_bytes = bytes;
        self
    }
    /// The per-instance table-element limit the host enforces (`None`: none).
    pub fn with_table_elements_limit(mut self, elements: Option<u64>) -> Self {
        self.table_elements_limit = elements;
        self
    }
    /// Whether the engine compiles the threads proposal.
    pub fn with_threads(mut self, threads: bool) -> Self {
        self.threads = threads;
        self
    }
    /// What a guest is granted beyond its host functions.
    pub fn with_wasi(mut self, wasi: WasiGrants) -> Self {
        self.wasi = wasi;
        self
    }
    /// Whether this host runs wasm components (`[hosts].kinds` names `wasm-component`).
    pub fn runs_components(&self) -> bool {
        self.kinds.iter().any(|k| k == WASM_COMPONENT_ARTIFACT)
    }
    /// Whether an entry signed by a publisher other than the operator can install here: a trusted key that is not an
    /// operator key, or any entry at all under `accept_unsigned`.
    pub fn admits_non_operator(&self) -> bool {
        // #1044's review, L5: keys compared as keys — `ed25519:AB…` and `ed25519:ab…` are one publisher.
        let operators: Vec<PublisherKey> = self.operator_publishers.iter().map(|k| PublisherKey::parse(k)).collect();
        self.accept_unsigned || self.trusted_publishers.iter().any(|k| !operators.contains(&PublisherKey::parse(k)))
    }
}

/// A publisher key as `[hosts]` writes it, compared by value: `ed25519:<64 hex>` decoded (hex in either case), anything
/// else kept as written (the stem refuses such a key by name; here it only must not compare equal to a real one).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PublisherKey {
    Ed25519([u8; 32]),
    Unparsed(String),
}

impl PublisherKey {
    pub(crate) fn parse(s: &str) -> Self {
        let hex = s.trim().strip_prefix("ed25519:").unwrap_or("");
        let mut key = [0u8; 32];
        let ok = hex.len() == 64
            && (0..32).all(|i| match hex.get(2 * i..2 * i + 2).and_then(|b| u8::from_str_radix(b, 16).ok()) {
                Some(b) => {
                    key[i] = b;
                    true
                }
                None => false,
            });
        if ok { PublisherKey::Ed25519(key) } else { PublisherKey::Unparsed(s.to_string()) }
    }
}

// ── The stem's activations (SR3: the two `stem.activation_*` ids, core-declared) ───────────────────────────────────

/// The two activation guarantees the core declares and resolves from an attached [`ActivationAssessor`].
pub const STEM_ACTIVATION_GUARANTEE_IDS: &[&str] = &["stem.activation_confined", "stem.activation_egress"];

/// The role fact of the activation guarantees on a node that attached no assessor.
pub(crate) const NO_STEM: &str =
    "no stem activation policy attached: this node runs no `[[activation]]` (an embedded node, the `mycelium` binary)";

type AppliesFn = std::sync::Arc<dyn Fn() -> Option<&'static str> + Send + Sync>;
type ResolveFn = std::sync::Arc<dyn Fn() -> Resolution + Send + Sync>;

/// One activation guarantee's check, as the stem attaches it: the role fact (`Some` when it does not apply — the unit
/// declares no `[[activation]]`) and the resolution, **both called when the report is read**, so a platform answer that
/// settles after the attachment (Seatbelt's probe) moves the guarantee and the behaviour together (ER36).
#[derive(Clone)]
pub struct StemAssessment {
    pub(crate) applies: AppliesFn,
    pub(crate) resolve: ResolveFn,
}

impl StemAssessment {
    pub fn new(
        applies: impl Fn() -> Option<&'static str> + Send + Sync + 'static,
        resolve: impl Fn() -> Resolution + Send + Sync + 'static,
    ) -> Self {
        StemAssessment { applies: std::sync::Arc::new(applies), resolve: std::sync::Arc::new(resolve) }
    }
}

/// What a stem attaches for `stem.activation_confined` and `stem.activation_egress` before `start()`
/// ([`GossipAgent::attach_activation_assessor`]). A node that attaches none reads both *not_applicable*.
///
/// It also keeps **what it was assessed from** ([`Self::describing`]): each `[[activation]]`'s `[activation.confine]`,
/// in order, so a stem can refuse to run activations other than the ones the report describes (#1048's review, M1).
#[derive(Clone)]
pub struct ActivationAssessor {
    pub(crate) confined: StemAssessment,
    pub(crate) egress: StemAssessment,
    described: Option<Vec<Option<crate::capability_config::ConfineDecl>>>,
}

impl ActivationAssessor {
    pub fn new(confined: StemAssessment, egress: StemAssessment) -> Self {
        ActivationAssessor { confined, egress, described: None }
    }

    /// Record the activations this assessment was built from — their `[activation.confine]` tables, in order. The
    /// stem's attachment (`mycelium_wasm_host::attach_before_start`) records the unit's.
    pub fn describing(mut self, activations: &[crate::capability_config::ActivationDecl]) -> Self {
        self.described = Some(activations.iter().map(|a| a.confine.clone()).collect());
        self
    }

    /// Whether this assessment describes `activations` — the same number, each with the same `[activation.confine]`.
    /// `None` when it records nothing ([`Self::describing`] was not called), so it cannot be checked.
    pub fn describes(&self, activations: &[crate::capability_config::ActivationDecl]) -> Option<bool> {
        self.described.as_ref().map(|d| d.len() == activations.len() && d.iter().zip(activations).all(|(c, a)| *c == a.confine))
    }
}

impl std::fmt::Debug for ActivationAssessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivationAssessor").finish_non_exhaustive()
    }
}

/// The attached activation assessor's check for `pick`, if one is attached.
pub(crate) fn activation(ctx: &TaskCtx, pick: fn(&ActivationAssessor) -> &StemAssessment) -> Option<&StemAssessment> {
    ctx.activation_assessor.get().and_then(Option::as_ref).map(pick)
}

/// The role fact for an activation guarantee: [`NO_STEM`] when nothing is attached, else the assessor's.
pub(crate) fn activation_applies(ctx: &TaskCtx, pick: fn(&ActivationAssessor) -> &StemAssessment) -> Option<&'static str> {
    match activation(ctx, pick) {
        None => Some(NO_STEM),
        Some(a) => (a.applies)(),
    }
}

/// The resolution of an activation guarantee: not applicable when nothing is attached (the role-ignoring view reads
/// this too), else the assessor's, read now.
pub(crate) fn activation_resolve(ctx: &TaskCtx, pick: fn(&ActivationAssessor) -> &StemAssessment) -> Resolution {
    match activation(ctx, pick) {
        None => Resolution::NotApplicable { because: NO_STEM },
        Some(a) => (a.resolve)(),
    }
}

// ── The resolutions (read by `guarantee.rs`) ────────────────────────────────────────────────────────────────────

use super::guarantee::Resolution;

/// `host.component_bounded`: memory, table and deadline on — the deadline at or below 60 s — no threads, and fuel
/// for every non-operator publisher.
pub(crate) fn component_bounded(p: &HostPolicy) -> Resolution {
    if !p.memory_limit_bytes.is_some_and(|m| m > 0 && m <= HOST_MEMORY_LIMIT_MAX_BYTES) {
        return Resolution::NotConfigured { missing: "a per-instance memory limit above 0 and at most 4 GiB — the host stated none, or one that bounds nothing (`hosts.memory_limit_bytes`)" };
    }
    if !p.table_elements_limit.is_some_and(|t| t > 0) {
        return Resolution::NotConfigured { missing: "a per-instance table-element limit (the host stated none)" };
    }
    match p.call_deadline_ms {
        None | Some(0) => return Resolution::NotConfigured { missing: "hosts.call_deadline_ms — the host runs a call with no wall-clock deadline" },
        Some(ms) if ms > HOST_CALL_DEADLINE_CAP_MS => return Resolution::NotConfigured { missing: "hosts.call_deadline_ms at or below 60 000 — a longer deadline is not read as a bound" },
        Some(_) => {}
    }
    if p.threads {
        return Resolution::NotConfigured { missing: "an engine without the threads proposal — a guest thread runs outside its call's bound" };
    }
    if p.admits_non_operator() && p.fuel_per_call.is_none() {
        return Resolution::NotConfigured { missing: "hosts.fuel_per_call — an entry a non-operator publisher signs runs unmetered" };
    }
    Resolution::Enforced
}

/// `host.component_no_ambient`: no filesystem, environment, network or subprocess. The clocks and the random source
/// are granted and the promise says so; they do not decide the resolution.
pub(crate) fn component_no_ambient(p: &HostPolicy) -> Resolution {
    let w = &p.wasi;
    if w.filesystem {
        Resolution::NotConfigured { missing: "a WASI context with no preopened directory — this host grants a guest a filesystem" }
    } else if w.environment {
        Resolution::NotConfigured { missing: "a WASI context with no environment or arguments — this host passes a guest its own" }
    } else if w.network {
        Resolution::NotConfigured { missing: "a WASI context that refuses every socket address and name lookup — this host grants a guest the network" }
    } else if w.subprocess {
        Resolution::NotConfigured { missing: "no process interface — this host lets a guest start a process" }
    } else {
        Resolution::Enforced
    }
}

/// `host.install_signed`: a non-empty `trusted_publishers`, and not `accept_unsigned`.
pub(crate) fn install_signed(p: &HostPolicy) -> Resolution {
    if p.accept_unsigned {
        Resolution::NotConfigured { missing: "hosts.accept_unsigned unset — set, an entry with no provenance installs here" }
    } else if p.trusted_publishers.is_empty() {
        Resolution::NotConfigured { missing: "hosts.trusted_publishers — no publisher key is named" }
    } else {
        Resolution::Enforced
    }
}

/// `host.install_namespaced` (SR5; rev 2, #1060): a signed install policy — a non-empty `trusted_publishers` and not
/// `accept_unsigned`, as `install_signed` reads it. From 2.45.0 a trusted key no binding names is **refused**, not
/// admitted (`deprecations.md` §243), so on a signed host every line installs only inside its signer's binding,
/// whether or not each key is bound: an unbound key provides nothing. (Rev 1 read `not_configured` while any trusted
/// key was unbound, because 2.44.0 let such a key provide any name, §240.) An unsigned policy or an empty list reads
/// `not_configured`: an entry with no verified signer has no publisher to bind.
pub(crate) fn install_namespaced(p: &HostPolicy) -> Resolution {
    if p.accept_unsigned {
        return Resolution::NotConfigured { missing: "hosts.accept_unsigned unset — an entry with no provenance has no publisher to bind" };
    }
    if p.trusted_publishers.is_empty() {
        return Resolution::NotConfigured { missing: "hosts.trusted_publishers — no publisher key is named, so none is bound" };
    }
    Resolution::Enforced
}

/// The role fact for every `host.*` guarantee: `None` when a host policy is attached.
pub(crate) const NO_HOST: &str =
    "no capability host attached: this node runs no component and installs nothing (an embedded node, the `mycelium` binary, a stem with no `[hosts]`)";
/// The role fact for the component guarantees on a host that runs no component.
pub(crate) const NO_COMPONENT_REASON: &str = "`[hosts].kinds` names no `wasm-component`: this host runs no component";

/// Whether `profile` requires any `host.*` guarantee — when it does, a provisioner on a node with no host policy
/// attached is refused ([`GossipAgent::require_host_policy`]).
pub(crate) fn profile_requires_host(profile: &super::guarantee::Profile) -> bool {
    profile.required.iter().any(|id| HOST_GUARANTEE_IDS.contains(id))
}

/// The refusal a provisioner on a node with no host policy reads under a profile that requires the `host.*` ids.
pub(crate) fn unattached_refusal(what: &str, profile: &super::guarantee::Profile) -> GossipError {
    let required: Vec<&str> = profile.required.iter().copied().filter(|id| HOST_GUARANTEE_IDS.contains(id)).collect();
    GossipError::InvalidField {
        field: "host_policy",
        reason: format!(
            "{what} on a node with no capability-host policy attached: profile `{}` rev {} requires {} — attach the \
             host's policy with `GossipAgent::attach_host_policy` before start() (a stem attaches it from `[hosts]`)",
            profile.name,
            profile.revision,
            required.join(", "),
        ),
    }
}

/// Whether `profile` requires a `stem.activation_*` guarantee — when it does, a stem that runs activations on a node
/// with no activation assessor attached is refused ([`GossipAgent::require_activation_assessor`]).
pub(crate) fn profile_requires_activation(profile: &super::guarantee::Profile) -> bool {
    profile.required.iter().any(|id| STEM_ACTIVATION_GUARANTEE_IDS.contains(id))
}

use super::{GossipAgent, TaskCtx};

/// The attached host policy, if any (a sealed or empty slot reads `None`).
pub(crate) fn attached(ctx: &TaskCtx) -> Option<&HostPolicy> {
    ctx.host_policy.get().and_then(Option::as_ref)
}

/// `start()`'s seal: from here an attachment fails, whatever `started` reads (L1, #1044's review).
pub(crate) fn seal(ctx: &TaskCtx) {
    let _ = ctx.host_policy.get_or_init(|| None);
    let _ = ctx.activation_assessor.get_or_init(|| None);
}

impl GossipAgent {
    /// **Attach the capability host's policy** — what the host bounds, grants and installs — so the `host.*`
    /// guarantees resolve from it (SR3). Call it **before `start()`**, from the same source the host is configured
    /// from (a stem: its `[hosts]` table). An attachment after `start()` is refused by name and counted
    /// (`late_attachments`): the report was computed and logged without it. A second attachment is refused.
    ///
    /// The check is atomic with the boundary: `start()` seals the slot before it computes the report, so an
    /// attachment racing it either lands before the seal (and the report sees it) or is refused. A `start()` that was
    /// refused keeps the seal — its report was computed — so an attachment after it is refused as late too.
    pub fn attach_host_policy(&self, policy: HostPolicy) -> Result<(), GossipError> {
        match self.task_ctx.host_policy.set(Some(policy)) {
            Ok(()) => Ok(()),
            Err(_) if attached(&self.task_ctx).is_some() => Err(GossipError::InvalidField {
                field: "host_policy",
                reason: "attach_host_policy called twice: a node runs one capability host, and its policy is attached once".into(),
            }),
            Err(_) => {
                // Sealed by `start()`: counted whether or not `started` still reads true (a refused start resets it).
                self.task_ctx.late_attachments.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::warn!("attach_host_policy after start(): refused, and counted as a late attachment");
                Err(GossipError::InvalidField {
                    field: "host_policy",
                    reason: "attach_host_policy after start(): refused — the startup report has already been computed and \
                             logged without it; attach the host's policy before the lifecycle boundary"
                        .into(),
                })
            }
        }
    }

    /// **Attach the stem's activation assessor** (SR3) — the live checks behind `stem.activation_confined` and
    /// `stem.activation_egress` — **before `start()`**, as [`Self::attach_host_policy`] is: after it refused by name and
    /// counted, a second one refused. The two ids are core guarantees, so a stem no longer registers them.
    pub fn attach_activation_assessor(&self, assessor: ActivationAssessor) -> Result<(), GossipError> {
        match self.task_ctx.activation_assessor.set(Some(assessor)) {
            Ok(()) => Ok(()),
            Err(_) if self.task_ctx.activation_assessor.get().is_some_and(Option::is_some) => Err(GossipError::InvalidField {
                field: "activation_assessor",
                reason: "attach_activation_assessor called twice: a node runs one stem, and its assessor is attached once".into(),
            }),
            Err(_) => {
                self.task_ctx.late_attachments.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::warn!("attach_activation_assessor after start(): refused, and counted as a late attachment");
                Err(GossipError::InvalidField {
                    field: "activation_assessor",
                    reason: "attach_activation_assessor after start(): refused — the startup report has already been \
                             computed and logged without it; attach it before the lifecycle boundary"
                        .into(),
                })
            }
        }
    }

    /// **Attach a stem's two pre-start attachments together** (SR3): the host policy (if it hosts) and the activation
    /// assessor. Both slots are checked before either is set, so a second attachment, or one after `start()`, attaches
    /// **neither** (refused by name; after `start()` counted once). The one window left is `start()` sealing the slots
    /// on another thread between the two sets; then the second set is refused and the error says so.
    pub fn attach_stem(&self, host: Option<HostPolicy>, assessor: ActivationAssessor) -> Result<(), GossipError> {
        let sealed = |slot_set: bool, slot_some: bool| slot_set && !slot_some;
        let hp = self.task_ctx.host_policy.get();
        let aa = self.task_ctx.activation_assessor.get();
        if sealed(hp.is_some(), hp.is_some_and(Option::is_some)) || sealed(aa.is_some(), aa.is_some_and(Option::is_some)) {
            self.task_ctx.late_attachments.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            tracing::warn!("attach_stem after start(): refused, and counted as a late attachment");
            return Err(GossipError::InvalidField {
                field: "stem_attachment",
                reason: "attach_stem after start(): refused — the startup report has already been computed without it; \
                         attach before the lifecycle boundary"
                    .into(),
            });
        }
        if aa.is_some() || (host.is_some() && hp.is_some()) {
            return Err(GossipError::InvalidField {
                field: "stem_attachment",
                reason: "attach_stem: a host policy or an activation assessor is already attached; a node runs one stem, \
                         attached once"
                    .into(),
            });
        }
        self.attach_activation_assessor(assessor)?;
        match host {
            Some(p) => self.attach_host_policy(p),
            None => Ok(()),
        }
    }

    /// For a stem about to run `[[activation]]`s: `Ok` when an activation assessor is attached. Without one, **refused by
    /// name** when the selected profile requires a `stem.activation_*` guarantee — the node would run activations while
    /// its report read *not_applicable* — and otherwise warned, and counted in `late_attachments` once the node has
    /// started (#1047's review, M1).
    pub fn require_activation_assessor(&self, what: &'static str) -> Result<(), GossipError> {
        let (profile, _) = super::guarantee::selected_profile(&self.task_ctx.config);
        self.require_activation_assessor_under(profile, what)
    }

    /// [`Self::require_activation_assessor`] against a given profile — its test seam (a profile built in a test).
    /// `secure-single-domain` rev 7 and `secure-multi-domain` rev 3 (and later) require both `stem.activation_*` ids (SR3).
    pub(crate) fn require_activation_assessor_under(&self, profile: &super::guarantee::Profile, what: &'static str) -> Result<(), GossipError> {
        if self.task_ctx.activation_assessor.get().is_some_and(Option::is_some) {
            return Ok(());
        }
        if profile_requires_activation(profile) {
            let required: Vec<&str> = profile.required.iter().copied().filter(|id| STEM_ACTIVATION_GUARANTEE_IDS.contains(id)).collect();
            return Err(GossipError::InvalidField {
                field: "activation_assessor",
                reason: format!(
                    "{what} runs [[activation]]s on a node with no activation assessor attached: profile `{}` rev {} \
                     requires {} — attach it with `mycelium_wasm_host::attach_before_start` (or \
                     `GossipAgent::attach_activation_assessor`) before start()",
                    profile.name,
                    profile.revision,
                    required.join(", "),
                ),
            });
        }
        tracing::warn!(
            "{what}: no activation assessor is attached to this node, so its guarantee report reads the \
             `stem.activation_*` guarantees not_applicable while it runs activations; attach one before start()"
        );
        self.note_attachment(what);
        Ok(())
    }

    /// The capability host's policy, if one is attached.
    pub fn host_policy(&self) -> Option<&HostPolicy> {
        attached(&self.task_ctx)
    }

    /// The stem's activation assessor, if one is attached.
    pub fn activation_assessor(&self) -> Option<&ActivationAssessor> {
        self.task_ctx.activation_assessor.get().and_then(Option::as_ref)
    }

    /// For a capability host built on this node (a `Provisioner`): `Ok` when a host policy is attached. Without one,
    /// **refused by name** when the selected profile requires a `host.*` guarantee — the node would host while its
    /// report read *not_applicable* — and otherwise warned, and counted in `late_attachments` once the node has
    /// started (the report then reads *not_applicable* while this node hosts: a stated limit of SR3).
    pub fn require_host_policy(&self, what: &'static str) -> Result<(), GossipError> {
        let (profile, _) = super::guarantee::selected_profile(&self.task_ctx.config);
        self.require_host_policy_under(profile, what)
    }

    /// [`Self::require_host_policy`] against a given profile — the seam its refusal is tested through with a profile
    /// built in a test. `secure-single-domain` rev 7 and `secure-multi-domain` rev 3 require the `host.*` ids (SR3);
    /// rev 8 / rev 4 add `host.install_namespaced` (#1076).
    pub(crate) fn require_host_policy_under(&self, profile: &super::guarantee::Profile, what: &'static str) -> Result<(), GossipError> {
        if attached(&self.task_ctx).is_some() {
            return Ok(());
        }
        if profile_requires_host(profile) {
            return Err(unattached_refusal(what, profile));
        }
        tracing::warn!(
            "{what}: no capability-host policy is attached to this node, so its guarantee report reads the `host.*` \
             guarantees not_applicable while it hosts; attach one with `GossipAgent::attach_host_policy` before start()"
        );
        self.note_attachment(what);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::guarantee::{GuaranteeKind, GuaranteeReport, Profile};
    use crate::{GossipConfig, NodeId};

    fn agent(cfg: GossipConfig) -> GossipAgent {
        GossipAgent::new(NodeId::new("127.0.0.1", crate::test_util::alloc_port()).unwrap(), cfg)
    }
    /// A node that can start: its id's port is the one it binds.
    fn startable() -> GossipAgent {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg)
    }
    fn resolution(r: &GuaranteeReport, id: &str) -> Resolution {
        r.entry(id).unwrap_or_else(|| panic!("{id} is registered")).resolution.clone()
    }
    fn state(r: &GuaranteeReport, id: &str) -> &'static str {
        r.entry(id).unwrap_or_else(|| panic!("{id} is registered")).resolution.state()
    }
    fn missing(r: &GuaranteeReport, id: &str) -> &'static str {
        match resolution(r, id) {
            Resolution::NotConfigured { missing } => missing,
            other => panic!("{id}: {other:?}, not not_configured"),
        }
    }

    /// A stem's `[hosts]` as the wasm host would state it: a wasm kind, an agent publisher with fuel, a 5 s deadline,
    /// the host's 256 MiB and table limits, no threads, and the clocks-and-randomness context.
    fn bounded_hosts() -> HostsDecl {
        HostsDecl {
            kinds: vec![WASM_COMPONENT_ARTIFACT.into(), "blob".into()],
            trusted_publishers: vec!["ed25519:aa".into()],
            fuel_per_call: Some(1_000_000),
            ..HostsDecl::default()
        }
    }
    fn bounded(h: &HostsDecl) -> HostPolicy {
        HostPolicy::from_hosts(h)
            .with_call_deadline_ms(Some(5_000))
            .with_memory_limit_bytes(Some(256 << 20))
            .with_table_elements_limit(Some(1_000_000))
            .with_threads(false)
            .with_wasi(WasiGrants::CLOCKS_AND_RANDOMNESS)
    }
    fn attached(policy: HostPolicy) -> GuaranteeReport {
        let a = agent(GossipConfig::default());
        a.attach_host_policy(policy).expect("before start()");
        a.guarantee_report()
    }

    /// SR3, planned test: a node with no capability host — nothing attached — reads every `host.*` guarantee
    /// `not_applicable`, naming the role fact, and lists `host.os_bounded` neither unresolved nor unmet.
    #[test]
    fn a_node_with_no_capability_host_reads_not_applicable() {
        let r = agent(GossipConfig::default()).guarantee_report();
        for id in HOST_GUARANTEE_IDS {
            assert_eq!(resolution(&r, id), Resolution::NotApplicable { because: NO_HOST }, "{id}");
        }
        assert!(!r.unresolved().contains(&"host.os_bounded"), "moot here, not unresolved");
        assert!(r.unmet().iter().all(|id| !id.starts_with("host.")), "{:?}", r.unmet());
    }

    /// The ids are core-declared: in the catalogue, their kinds as SR3 states them, and a registration of one is
    /// refused as any core id is.
    #[test]
    fn the_host_ids_are_core_declared() {
        let core = crate::agent::guarantee::core_ids();
        for id in HOST_GUARANTEE_IDS {
            assert!(core.contains(id), "{id} is a core guarantee");
        }
        let r = agent(GossipConfig::default()).guarantee_report();
        for id in ["host.component_bounded", "host.component_no_ambient", "host.install_signed"] {
            assert_eq!(r.entry(id).unwrap().kind, GuaranteeKind::NodeEnforced, "{id}");
        }
        assert_eq!(r.entry("host.os_bounded").unwrap().kind, GuaranteeKind::ExternalPrerequisite);
        let a = agent(GossipConfig::default());
        let err = a
            .register_guarantee(crate::GuaranteeDescriptor::new(
                "host.install_signed", 9, "x", GuaranteeKind::NodeEnforced, "p", "n", &[], "d", |_| None, |_| Resolution::Enforced,
            ))
            .unwrap_err()
            .to_string();
        assert!(err.contains("core guarantee"), "{err}");
    }

    /// The bounded host reads every node-enforced `host.*` id `enforced`, and `host.os_bounded` — what only the OS
    /// bounds — `not_verifiable_here`, listed unresolved.
    #[test]
    fn a_bounded_host_reads_enforced_and_the_os_bound_unresolved() {
        let r = attached(bounded(&bounded_hosts()));
        for id in ["host.component_bounded", "host.component_no_ambient", "host.install_signed"] {
            assert_eq!(state(&r, id), "enforced", "{id}: {:?}", resolution(&r, id));
        }
        assert_eq!(state(&r, "host.os_bounded"), "not_verifiable_here");
        assert!(r.unresolved().contains(&"host.os_bounded"));
    }

    /// SR3, planned test: `call_deadline_ms` of 60 001 reads `not_configured` naming the setting; 60 000 reads
    /// `enforced`; no deadline reads `not_configured` too.
    #[test]
    fn a_deadline_above_60s_reads_not_configured() {
        let h = bounded_hosts();
        let at = attached(bounded(&h).with_call_deadline_ms(Some(60_000)));
        assert_eq!(state(&at, "host.component_bounded"), "enforced");
        let over = attached(bounded(&h).with_call_deadline_ms(Some(60_001)));
        assert!(missing(&over, "host.component_bounded").contains("hosts.call_deadline_ms"), "{over:?}");
        let none = attached(bounded(&h).with_call_deadline_ms(None));
        assert!(missing(&none, "host.component_bounded").contains("hosts.call_deadline_ms"));
    }

    /// `host.component_bounded` names what is missing: fuel for a non-operator publisher, the memory limit (absent,
    /// `0`, or above 4 GiB), the table limit, and the threads proposal. An operator-only host needs no agent fuel.
    #[test]
    fn the_component_bound_names_the_setting_it_misses() {
        let h = bounded_hosts();
        let no_fuel = HostsDecl { fuel_per_call: None, ..h.clone() };
        assert!(missing(&attached(bounded(&no_fuel)), "host.component_bounded").contains("hosts.fuel_per_call"));
        let unsigned = HostsDecl { trusted_publishers: vec![], accept_unsigned: true, fuel_per_call: None, ..h.clone() };
        assert!(missing(&attached(bounded(&unsigned)), "host.component_bounded").contains("hosts.fuel_per_call"), "an unsigned entry is not the operator's");
        let operator_only = HostsDecl { operator_publishers: vec!["ed25519:aa".into()], fuel_per_call: None, ..h.clone() };
        assert_eq!(state(&attached(bounded(&operator_only)), "host.component_bounded"), "enforced", "every trusted key is the operator's");
        for mem in [None, Some(0), Some(HOST_MEMORY_LIMIT_MAX_BYTES + 1)] {
            let r = attached(bounded(&h).with_memory_limit_bytes(mem));
            assert!(missing(&r, "host.component_bounded").contains("memory limit"), "{mem:?}");
        }
        assert_eq!(state(&attached(bounded(&h).with_memory_limit_bytes(Some(HOST_MEMORY_LIMIT_MAX_BYTES))), "host.component_bounded"), "enforced");
        assert!(missing(&attached(bounded(&h).with_table_elements_limit(None)), "host.component_bounded").contains("table-element"));
        // #1044's review, L3: a zero limit and a zero deadline bound nothing and read unmet, named.
        assert!(missing(&attached(bounded(&h).with_table_elements_limit(Some(0))), "host.component_bounded").contains("table-element"));
        assert!(missing(&attached(bounded(&h).with_call_deadline_ms(Some(0))), "host.component_bounded").contains("hosts.call_deadline_ms"));
        assert!(missing(&attached(bounded(&h).with_threads(true)), "host.component_bounded").contains("threads"));
        // A host that states nothing reads open, not bounded.
        assert_eq!(state(&attached(HostPolicy::from_hosts(&h)), "host.component_bounded"), "not_configured");
    }

    /// `host.component_no_ambient` names each ambient grant; the clocks and the random source do not decide it (the
    /// promise states them granted, decided 2026-12-18).
    #[test]
    fn the_no_ambient_promise_names_each_grant() {
        let h = bounded_hosts();
        let base = WasiGrants::CLOCKS_AND_RANDOMNESS;
        let cases = [
            (WasiGrants { filesystem: true, ..base }, "filesystem"),
            (WasiGrants { environment: true, ..base }, "environment"),
            (WasiGrants { network: true, ..base }, "network"),
            (WasiGrants { subprocess: true, ..base }, "process"),
        ];
        for (grants, named) in cases {
            assert!(missing(&attached(bounded(&h).with_wasi(grants)), "host.component_no_ambient").contains(named), "{named}");
        }
        let narrower = WasiGrants { clocks: false, randomness: false, ..base };
        assert_eq!(state(&attached(bounded(&h).with_wasi(narrower)), "host.component_no_ambient"), "enforced");
        let r = agent(GossipConfig::default()).guarantee_report();
        let promise = r.entry("host.component_no_ambient").unwrap().promise;
        assert!(promise.contains("clocks") && promise.contains("random"), "the grant is stated in the promise: {promise}");
    }

    /// `host.install_signed`: `accept_unsigned` and an empty `trusted_publishers` each read `not_configured`, named.
    #[test]
    fn install_signed_names_the_provenance_setting() {
        let h = bounded_hosts();
        let unsigned = HostsDecl { trusted_publishers: vec![], accept_unsigned: true, ..h.clone() };
        assert!(missing(&attached(bounded(&unsigned)), "host.install_signed").contains("hosts.accept_unsigned"));
        let none = HostsDecl { trusted_publishers: vec![], ..h.clone() };
        assert!(missing(&attached(bounded(&none)), "host.install_signed").contains("hosts.trusted_publishers"));
    }

    /// SR5, flipped by #1060 (`host.install_namespaced` rev 2): **on a signed host `host.install_namespaced` reads
    /// `enforced` whether or not each trusted key is bound** — an unbound key is refused from 2.45.0 (§243), so no key
    /// provides a name outside a binding — and it resolves exactly as `host.install_signed` does, which is what lets a
    /// production profile require it without refusing a node the profile already admits. An unsigned policy and an
    /// empty list read `not_configured`, named; nothing attached reads `not_applicable`. (Was
    /// `install_namespaced_reads_not_configured_until_every_trusted_key_is_bound`: rev 1 read `not_configured` while any
    /// key was unbound, which 2.44.0 admitted.) Seen failing first against rev 1: `none` read `not_configured`.
    #[test]
    fn install_namespaced_reads_enforced_on_a_signed_host_bound_or_not_as_install_signed_does() {
        let (a, b) = (format!("ed25519:{}", "ab".repeat(32)), format!("ed25519:{}", "cd".repeat(32)));
        let h = HostsDecl { trusted_publishers: vec![a.clone(), b.clone()], ..bounded_hosts() };
        let bind = |keys: &[&String]| keys.iter().map(|k| (k.to_string(), vec!["text".to_string()])).collect();
        for (bindings, what) in [(bind(&[]), "no key bound"), (bind(&[&a]), "one key unbound"), (bind(&[&a, &b]), "every key bound")] {
            let decl = HostsDecl { publisher_namespaces: bindings, ..h.clone() };
            assert_eq!(state(&attached(bounded(&decl)), "host.install_namespaced"), "enforced", "{what}");
            assert_eq!(state(&attached(bounded(&decl)), "host.install_signed"), "enforced", "{what}: install_signed agrees");
        }
        for (bare, named) in [
            (HostsDecl { trusted_publishers: vec![], accept_unsigned: true, ..h.clone() }, "hosts.accept_unsigned"),
            (HostsDecl { trusted_publishers: vec![], ..h.clone() }, "hosts.trusted_publishers"),
        ] {
            assert!(missing(&attached(bounded(&bare)), "host.install_namespaced").contains(named), "{named}");
            assert_eq!(state(&attached(bounded(&bare)), "host.install_signed"), "not_configured", "{named}: install_signed agrees");
        }
        assert_eq!(state(&agent(GossipConfig::default()).guarantee_report(), "host.install_namespaced"), "not_applicable");
    }

    /// A host whose `[hosts].kinds` names no `wasm-component` runs no component: the two component ids read
    /// `not_applicable`, and `host.install_signed` still applies (a blob install is decided by the same trust).
    #[test]
    fn a_host_without_the_wasm_kind_reads_the_component_ids_not_applicable() {
        let blob_only = HostsDecl { kinds: vec!["blob".into()], fuel_per_call: None, ..bounded_hosts() };
        let r = attached(HostPolicy::from_hosts(&blob_only));
        for id in ["host.component_bounded", "host.component_no_ambient"] {
            assert_eq!(resolution(&r, id), Resolution::NotApplicable { because: NO_COMPONENT_REASON }, "{id}");
        }
        assert_eq!(state(&r, "host.install_signed"), "enforced");
        assert_eq!(state(&r, "host.os_bounded"), "not_verifiable_here", "the process still hosts installs");
    }

    /// SR3, planned test: an attachment after `start()` is refused by name and counted; the report keeps reading
    /// `not_applicable`. A second attachment before start is refused too, and the first stands.
    #[tokio::test]
    async fn a_host_policy_attached_after_start_is_refused_by_name() {
        let twice = agent(GossipConfig::default());
        twice.attach_host_policy(bounded(&bounded_hosts())).expect("first");
        let err = twice.attach_host_policy(HostPolicy::default()).unwrap_err().to_string();
        assert!(err.contains("attach_host_policy") && err.contains("twice"), "{err}");
        assert_eq!(state(&twice.guarantee_report(), "host.component_bounded"), "enforced", "the first stands");

        let a = startable();
        a.start().await.expect("start");
        assert_eq!(a.late_attachments(), 0);
        let err = a.attach_host_policy(bounded(&bounded_hosts())).unwrap_err().to_string();
        assert!(err.contains("attach_host_policy after start()"), "{err}");
        assert_eq!(a.late_attachments(), 1, "the refused attachment is counted");
        assert!(a.host_policy().is_none());
        assert_eq!(state(&a.guarantee_report(), "host.install_signed"), "not_applicable");
        a.shutdown().await;
    }

    /// A provisioner on a node with no host policy: warned and, after start, counted under a profile that does not
    /// require the `host.*` ids; with a policy attached, admitted silently.
    #[tokio::test]
    async fn a_host_built_without_a_policy_is_warned_and_counted_outside_a_requiring_profile() {
        let a = startable();
        a.require_host_policy("Provisioner::new").expect("dev requires no host id");
        assert_eq!(a.late_attachments(), 0, "before the boundary nothing is late");
        a.start().await.expect("start");
        a.require_host_policy("Provisioner::new").expect("still admitted");
        assert_eq!(a.late_attachments(), 1, "after it, counted");
        a.shutdown().await;

        let b = agent(GossipConfig::default());
        b.attach_host_policy(bounded(&bounded_hosts())).unwrap();
        b.require_host_policy("Provisioner::new").expect("attached");
        assert_eq!(b.late_attachments(), 0);
    }

    /// Under a profile that requires a `host.*` id, a host with no policy is refused, naming the profile, the ids and
    /// the call to make. Both production profiles require them since SR3's revision (rev 7 / rev 3), and
    /// `host.install_namespaced` since rev 8 / rev 4 (#1076); `dev` does not.
    #[test]
    fn a_requiring_profile_refuses_a_host_without_a_policy() {
        let requiring = Profile { name: "p", revision: 7, required: &["mesh.tls", "host.component_bounded", "host.install_signed"], about: "" };
        assert!(profile_requires_host(&requiring));
        let err = unattached_refusal("Provisioner::new", &requiring).to_string();
        for needle in ["Provisioner::new", "`p` rev 7", "host.component_bounded, host.install_signed", "attach_host_policy"] {
            assert!(err.contains(needle), "{needle}: {err}");
        }
        assert!(!profile_requires_host(&crate::agent::guarantee::DEV), "dev requires nothing");
        for p in [&crate::agent::guarantee::SECURE_SINGLE_DOMAIN, &crate::agent::guarantee::SECURE_MULTI_DOMAIN] {
            assert!(profile_requires_host(p), "{} rev {} requires the host ids (SR3)", p.name, p.revision);
            assert!(profile_requires_activation(p), "{} rev {} requires the activation ids (SR3)", p.name, p.revision);
            assert!(p.required.contains(&"host.install_namespaced"), "{} rev {} requires host.install_namespaced (#1076)", p.name, p.revision);
        }
    }

    /// #1076: **both production profiles require `host.install_namespaced`** (`secure-single-domain` rev 8,
    /// `secure-multi-domain` rev 4, `deprecations.md` §246), and **the new revision refuses no node the old one
    /// admitted**: over a matrix of capability-host postures, each profile's `host.*` requirements and the same set
    /// without `host.install_namespaced` (rev 7's / rev 3's) give the same verdict. It holds because the two install
    /// guarantees resolve on the same fields; a later revision of `install_namespaced` that reads more (bindings again,
    /// as rev 1 did) fails here before it can refuse a node a profile admits. Seen failing first on `main` at
    /// `549b7a6b` at the `contains` assertion (rev 7 / rev 3 do not name the id); the equal-verdict half seen failing
    /// with `install_namespaced` planted back to rev 1's reading (`not_configured` while a trusted key is unbound).
    #[test]
    fn the_production_profiles_require_install_namespaced_and_refuse_no_node_rev7_admitted() {
        let (a, b) = (format!("ed25519:{}", "ab".repeat(32)), format!("ed25519:{}", "cd".repeat(32)));
        let two = HostsDecl { trusted_publishers: vec![a.clone(), b.clone()], ..bounded_hosts() };
        let bind = |keys: &[&String]| keys.iter().map(|k| (k.to_string(), vec!["text".to_string()])).collect();
        let mut reports = vec![("no policy attached", agent(GossipConfig::default()).guarantee_report())];
        for (decl, what) in [
            (HostsDecl { trusted_publishers: vec![], accept_unsigned: true, ..two.clone() }, "accept_unsigned, no key"),
            (HostsDecl { accept_unsigned: true, ..two.clone() }, "accept_unsigned with keys"),
            (HostsDecl { trusted_publishers: vec![], ..two.clone() }, "no trusted key"),
            (HostsDecl { publisher_namespaces: bind(&[]), ..two.clone() }, "no key bound"),
            (HostsDecl { publisher_namespaces: bind(&[&a]), ..two.clone() }, "one key unbound"),
            (HostsDecl { publisher_namespaces: bind(&[&a, &b]), ..two.clone() }, "every key bound"),
            (HostsDecl { kinds: vec!["blob".into()], fuel_per_call: None, ..two.clone() }, "a blob-only host"),
        ] {
            reports.push((what, attached(bounded(&decl))));
        }
        for p in [&crate::agent::guarantee::SECURE_SINGLE_DOMAIN, &crate::agent::guarantee::SECURE_MULTI_DOMAIN] {
            assert!(p.required.contains(&"host.install_namespaced"), "{} rev {} requires host.install_namespaced", p.name, p.revision);
            let host_ids = |without: Option<&str>| -> &'static [&'static str] {
                let ids: Vec<&'static str> = p.required.iter().copied().filter(|id| HOST_GUARANTEE_IDS.contains(id) && Some(*id) != without).collect();
                Box::leak(ids.into_boxed_slice())
            };
            let now = Profile { name: p.name, revision: p.revision, required: host_ids(None), about: "" };
            let before = Profile { name: p.name, revision: p.revision - 1, required: host_ids(Some("host.install_namespaced")), about: "" };
            for (what, r) in &reports {
                let (n, b) = (crate::agent::guarantee::check(r, &now), crate::agent::guarantee::check(r, &before));
                assert_eq!(n.is_ok(), b.is_ok(), "{} rev {} and rev {} disagree on {what}: {n:?} / {b:?}", p.name, now.revision, before.revision);
            }
        }
    }

    /// #1044's review, L3: the kind the component ids test for is one `[hosts].kinds` accepts.
    #[test]
    fn the_wasm_kind_is_a_hostable_kind() {
        assert!(crate::capability_config::HOSTABLE_KINDS.contains(&WASM_COMPONENT_ARTIFACT));
    }

    /// #1044's review, M1: under a profile that requires a `host.*` id, a host built with no policy attached is
    /// **refused** — through the seam `require_host_policy` uses with the selected profile — and nothing is counted;
    /// with a policy attached it is admitted. Seen failing first with the refusal's `return` removed: it read `Ok`.
    #[tokio::test]
    async fn a_host_without_a_policy_is_refused_under_a_requiring_profile() {
        let requiring = Profile { name: "p", revision: 7, required: &["host.component_bounded"], about: "" };
        let a = startable();
        let err = a.require_host_policy_under(&requiring, "Provisioner::new").unwrap_err().to_string();
        assert!(err.contains("Provisioner::new") && err.contains("`p` rev 7") && err.contains("attach_host_policy"), "{err}");
        a.start().await.expect("start");
        assert!(a.require_host_policy_under(&requiring, "Provisioner::new").is_err(), "after start too");
        assert_eq!(a.late_attachments(), 0, "a refusal is not a late attachment");
        a.shutdown().await;

        let b = agent(GossipConfig::default());
        b.attach_host_policy(bounded(&bounded_hosts())).unwrap();
        b.require_host_policy_under(&requiring, "Provisioner::new").expect("attached");
        assert_eq!(b.late_attachments(), 0);
    }

    /// #1044's review, L1: `start()` seals the slot before it computes the report, so an attachment after the
    /// boundary fails atomically — even when the start was refused and `started` reads false again. Seen failing first
    /// with the seal removed: the attachment after a refused start landed, uncounted, on a node whose report was
    /// computed without it.
    #[tokio::test]
    async fn an_attachment_after_a_refused_start_is_refused_and_counted() {
        let port = crate::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.profile = Some("secure-single-domain".into());
        let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
        assert!(a.start().await.is_err(), "precondition: the bare node fails the profile");
        assert!(!a.guarantee_report().started, "a refused start un-marks the boundary");
        let err = a.attach_host_policy(bounded(&bounded_hosts())).unwrap_err().to_string();
        assert!(err.contains("after start()"), "{err}");
        assert_eq!(a.late_attachments(), 1);
        assert!(a.host_policy().is_none());
    }

    /// #1044's review, L5: publisher keys are compared as keys — an operator key written in upper case is the trusted
    /// key written in lower case, so a host trusting only the operator admits no non-operator publisher. Seen failing
    /// first with the string comparison: it read the two as different publishers.
    #[test]
    fn publisher_keys_compare_as_keys() {
        let lower = format!("ed25519:{}", "ab".repeat(32));
        let upper = format!("ed25519:{}", "AB".repeat(32));
        let h = HostsDecl { trusted_publishers: vec![lower.clone()], operator_publishers: vec![upper], ..HostsDecl::default() };
        assert!(!HostPolicy::from_hosts(&h).admits_non_operator(), "one key, two spellings");
        let other = HostsDecl { trusted_publishers: vec![lower, format!("ed25519:{}", "cd".repeat(32))], ..h };
        assert!(HostPolicy::from_hosts(&other).admits_non_operator(), "a second key is a non-operator publisher");
    }

    /// SR3: the activation ids resolve from the attached assessor, read live; with none attached they read
    /// `not_applicable` (no stem); an assessor attached after `start()` is refused and counted, a second one refused.
    #[tokio::test]
    async fn the_activation_ids_resolve_from_the_attached_assessor() {
        let bare = agent(GossipConfig::default()).guarantee_report();
        for id in STEM_ACTIVATION_GUARANTEE_IDS {
            assert_eq!(resolution(&bare, id), Resolution::NotApplicable { because: NO_STEM }, "{id}");
        }
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let live = std::sync::Arc::clone(&flag);
        let assessor = || {
            let live = std::sync::Arc::clone(&live);
            ActivationAssessor::new(
            StemAssessment::new(|| None, move || if live.load(std::sync::atomic::Ordering::Relaxed) { Resolution::Enforced } else { Resolution::NotConfigured { missing: "x" } }),
            StemAssessment::new(|| Some("this unit declares no [[activation]]"), || Resolution::Enforced),
        )
        };
        let a = agent(GossipConfig::default());
        a.attach_activation_assessor(assessor()).expect("before start");
        assert_eq!(state(&a.guarantee_report(), "stem.activation_confined"), "not_configured");
        flag.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(state(&a.guarantee_report(), "stem.activation_confined"), "enforced", "read when the report is read");
        assert_eq!(state(&a.guarantee_report(), "stem.activation_egress"), "not_applicable");
        assert!(a.attach_activation_assessor(assessor()).unwrap_err().to_string().contains("twice"));

        let late = startable();
        late.start().await.expect("start");
        let err = late.attach_activation_assessor(assessor()).unwrap_err().to_string();
        assert!(err.contains("after start()"), "{err}");
        assert_eq!(late.late_attachments(), 1);
        late.shutdown().await;
    }

    fn an_assessor() -> ActivationAssessor {
        ActivationAssessor::new(StemAssessment::new(|| None, || Resolution::Enforced), StemAssessment::new(|| None, || Resolution::Enforced))
    }

    /// #1047's review, M1: under a profile that requires a `stem.activation_*` id, activations on a node with no
    /// assessor are **refused**, by name, and nothing is counted; with one attached they are admitted. Seen failing first
    /// with the refusal's `return` removed: it read `Ok`.
    #[tokio::test]
    async fn activations_without_an_assessor_are_refused_under_a_requiring_profile() {
        let requiring = Profile { name: "p", revision: 8, required: &["stem.activation_confined"], about: "" };
        let a = startable();
        let err = a.require_activation_assessor_under(&requiring, "Stem::start").unwrap_err().to_string();
        for needle in ["Stem::start", "`p` rev 8", "stem.activation_confined", "attach_before_start"] {
            assert!(err.contains(needle), "{needle}: {err}");
        }
        a.start().await.expect("start");
        assert!(a.require_activation_assessor_under(&requiring, "Stem::start").is_err());
        assert_eq!(a.late_attachments(), 0, "a refusal is not a late attachment");
        a.shutdown().await;
        let b = agent(GossipConfig::default());
        b.attach_activation_assessor(an_assessor()).unwrap();
        b.require_activation_assessor_under(&requiring, "Stem::start").expect("attached");
        assert!(profile_requires_activation(&crate::agent::guarantee::SECURE_SINGLE_DOMAIN), "since SR3's revision (rev 7)");
        assert!(!profile_requires_activation(&crate::agent::guarantee::DEV));
    }

    /// #1047's review, L4: `attach_stem` attaches both or neither — a second call while one slot is taken, or a call
    /// after `start()`, leaves the host-policy slot empty. Seen failing first with `attach_stem`'s up-front checks removed
    /// and the host policy attached first: the second call attached the host policy, then failed on the assessor.
    #[tokio::test]
    async fn attach_stem_attaches_both_or_neither() {
        let a = agent(GossipConfig::default());
        a.attach_activation_assessor(an_assessor()).unwrap();
        assert!(a.attach_stem(Some(bounded(&bounded_hosts())), an_assessor()).is_err());
        assert!(a.host_policy().is_none(), "neither: the host policy was not attached beside a refused assessor");

        let b = startable();
        b.start().await.expect("start");
        assert!(b.attach_stem(Some(bounded(&bounded_hosts())), an_assessor()).unwrap_err().to_string().contains("after start()"));
        assert_eq!(b.late_attachments(), 1, "counted once");
        assert!(b.host_policy().is_none());
        b.shutdown().await;

        let c = agent(GossipConfig::default());
        c.attach_stem(Some(bounded(&bounded_hosts())), an_assessor()).expect("both");
        assert!(c.host_policy().is_some());
        assert_eq!(state(&c.guarantee_report(), "stem.activation_confined"), "enforced");
    }

    /// The summary reads `[hosts]` field for field, and leaves the host's facts open.
    #[test]
    fn from_hosts_reads_the_table_and_leaves_the_host_facts_open() {
        let h = HostsDecl {
            kinds: vec!["blob".into()],
            trusted_publishers: vec!["ed25519:aa".into(), "ed25519:bb".into()],
            operator_publishers: vec!["ed25519:bb".into()],
            fuel_per_call: Some(3),
            operator_fuel_per_call: Some(4),
            trusted_reviewers: vec!["ed25519:cc".into()],
            call_deadline_ms: Some(1_000),
            ..HostsDecl::default()
        };
        let p = HostPolicy::from_hosts(&h);
        assert_eq!((p.kinds.clone(), p.fuel_per_call, p.operator_fuel_per_call), (h.kinds.clone(), Some(3), Some(4)));
        assert_eq!((p.trusted_publishers.clone(), p.operator_publishers.clone(), p.trusted_reviewers.clone()), (h.trusted_publishers.clone(), h.operator_publishers.clone(), h.trusted_reviewers.clone()));
        assert!(!p.accept_unsigned && p.admits_non_operator() && !p.runs_components());
        assert_eq!((p.call_deadline_ms, p.memory_limit_bytes, p.table_elements_limit, p.threads, p.wasi), (None, None, None, true, WasiGrants::AMBIENT), "the host states its own facts");
    }
}
