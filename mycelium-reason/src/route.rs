//! Wedge ① — capability-routed inference: a load-aware routing policy over the mesh.
//!
//! Capability **resolution is load-blind** (`resolve` ranks by freshness/attributes/
//! locality only — an overloaded node's entry ages out, nothing more), so this module is
//! the routing layer the substrate deliberately does not bake in: *resolve → drop opaque
//! nodes → rank by pheromone fill + this node's in-flight reservations → fail over down
//! the candidate list.*
//!
//! **Reservations (2026-09-04).** The pheromone is the provider's *self-report*, and it
//! reaches this node only after the provider writes it and gossip carries it. Between our
//! dispatch and that update, the only evidence that a provider is busier than its trail
//! says is *what we ourselves sent it* — so each in-flight call this router has open
//! against a provider counts as a local reservation, weighted into the rank. Without it,
//! N concurrent callers on one node all read the same stale fill and, via the
//! deterministic id tiebreak, all pick the same provider (the thundering herd NVIDIA's
//! PAIR router documents its local reservations against). Node-local knowledge composed
//! with the shared medium — never a global schedule: the reservation is neither gossiped
//! nor written as a pheromone; the provider's own trail stays the fleet-wide signal.
//! **The pick is atomic with the reservation (0.6.1).** Ranking and the reservation
//! increment happen under the same lock (`pick_and_reserve`): 0.6.0 ranked from a
//! *snapshot* of the map and reserved later, so N truly simultaneous callers could all
//! snapshot before any had reserved and herd onto one provider regardless — the CI flake of
//! 2026-09-06 (`reservations_spread_concurrent_calls_across_equal_providers`), and item 4's
//! reserve-before-act rule in miniature. The reservation is a damping *weight*, not
//! exclusion; what 0.6.1 guarantees is that every caller ranks against the reservations of
//! every caller that picked before it.
//!
//! Convention (bound in `docs/plans/mycelium-reason.md`, 2026-07-08 addendum): **a model
//! is a prompt skill** — capability `llm/{model-id}` via `register_prompt_skill`
//! (matching the `model_deploy` precedent) — plus a parallel **attributed metadata ad**
//! `llm-meta/{model-id}` (ctx window, family, extras). The second ad exists because
//! re-advertising the same `(node, ns, name)` key with attributes would LWW-churn
//! against the skill's own persist task.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use mycelium::signal::signal_kind;
use mycelium::{CapConstraint, CapFilter, GossipAgent, NodeId};
#[cfg(feature = "llm")]
use mycelium::Capability;

use crate::trace::TraceRecorder;

// ── The `llm-meta/{model}` attribute vocabulary (core-only) ───────────────────

/// Attribute names for the `llm-meta/{model}` ad — the **vocabulary** a serving node
/// speaks and a [`ModelQuery::constraints`] caller matches against. The ad is a plain
/// attributed capability, so any key is *expressible*; this module fixes the names and
/// types that mean the same thing fleet-wide, so a constraint written on one node matches
/// an ad written on another.
///
/// | attribute | `CapValue` | source | meaning |
/// |---|---|---|---|
/// | [`CTX_WINDOW`](llm_meta::CTX_WINDOW) | `Integer` | engine (`/api/show`) or profile | context window, tokens |
/// | [`FAMILY`](llm_meta::FAMILY) | `Text` | engine or profile | model family (`llama`, `qwen2`, …) |
/// | [`ENGINE`](llm_meta::ENGINE) | `Text` | serve side | `ollama` · `lmstudio` · `openai` · `echo` · … |
/// | [`WARM`](llm_meta::WARM) | `Bool` | engine process list (`/api/ps`) | weights resident in memory now — a cold model pays a load before its first token |
/// | [`VRAM_USED_MB`](llm_meta::VRAM_USED_MB) | `Integer` | engine process list | MiB of accelerator memory this model holds while warm |
/// | [`VRAM_FREE_MB`](llm_meta::VRAM_FREE_MB) | `Integer` | embedder-measured (`nvidia-smi`, Metal) | MiB free on the serving device — engines do not report it |
/// | [`TOKENS_PER_SEC`](llm_meta::TOKENS_PER_SEC) | `Float` | embedder-measured | recent decode throughput on this device |
/// | [`PARAM_SIZE`](llm_meta::PARAM_SIZE) | `Text` | engine (`/api/show`) | parameter count as the engine prints it (`8B`) |
/// | [`QUANT`](llm_meta::QUANT) | `Text` | engine (`/api/show`) | quantization level (`Q4_K_M`) |
/// | [`LOCALITY`](llm_meta::LOCALITY) | `Text` | serve side (the operator) | where inference runs: [`LOCALITY_IN_DOMAIN`](llm_meta::LOCALITY_IN_DOMAIN) (an engine on this fleet) or [`LOCALITY_EXTERNAL`](llm_meta::LOCALITY_EXTERNAL) (an endpoint off the mesh) — what an inference-routing policy decides on (post-360 row R) |
///
/// Static attributes ride the profile once; dynamic ones (`warm`, `vram_used_mb`,
/// `tokens_per_sec`) are refreshed via `ModelReg::refresh_meta` (feature `llm`) — the Ollama collector
/// (`feature = "ollama"`) drives that loop. A constraint on an attribute a provider does
/// not advertise excludes that provider (the substrate's `CapFilter` rule) — so callers
/// constrain only on what their fleet actually publishes.
pub mod llm_meta {
    /// Context window in tokens (`Integer`).
    pub const CTX_WINDOW: &str = "ctx_window";
    /// Model family (`Text`).
    pub const FAMILY: &str = "family";
    /// Serving engine (`Text`): `ollama`, `lmstudio`, `openai`, `echo`, ….
    pub const ENGINE: &str = "engine";
    /// Weights resident now (`Bool`).
    pub const WARM: &str = "warm";
    /// Accelerator memory this model holds while warm, MiB (`Integer`).
    pub const VRAM_USED_MB: &str = "vram_used_mb";
    /// Free accelerator memory on the serving device, MiB (`Integer`, embedder-measured).
    pub const VRAM_FREE_MB: &str = "vram_free_mb";
    /// Recent decode throughput (`Float`, embedder-measured).
    pub const TOKENS_PER_SEC: &str = "tokens_per_sec";
    /// Parameter count as the engine prints it (`Text`).
    pub const PARAM_SIZE: &str = "param_size";
    /// Quantization level (`Text`).
    pub const QUANT: &str = "quant";
    /// Where this model's inference runs (`Text`): [`LOCALITY_IN_DOMAIN`] or [`LOCALITY_EXTERNAL`]
    /// (post-360 row R). **The serving node's declaration** — it knows its backend; nothing observes
    /// where the backend sends a prompt. Undeclared, or any other value, reads as *unknown*, which a
    /// policy about locality treats as not established, never as in-domain.
    pub const LOCALITY: &str = "locality";
    /// [`LOCALITY`]: an engine on a node of this fleet (Ollama, a local vLLM, …).
    pub const LOCALITY_IN_DOMAIN: &str = "in_domain";
    /// [`LOCALITY`]: an endpoint off the mesh (a hosted OpenAI-compatible API, …).
    pub const LOCALITY_EXTERNAL: &str = "external";
}

// ── Serve side (feature `llm`) ────────────────────────────────────────────────

/// What a serving node says about its model — the payload of the `llm-meta/{model}` ad.
/// Attribute names: [`llm_meta`].
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ModelProfile::new(model)` and assign what differs (`docs/guide/deprecations.md` §266).
#[cfg(feature = "llm")]
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ModelProfile {
    /// Model id — becomes the capability name in both `llm/{model}` and `llm-meta/{model}`.
    pub model: String,
    /// Context window in tokens (advertised as an `Integer` attribute `ctx_window`).
    pub ctx_window: Option<i64>,
    /// Model family (advertised as a `Text` attribute `family`).
    pub family: Option<String>,
    /// Additional typed attributes, advertised as-is — including [`llm_meta::LOCALITY`]
    /// (see [`in_domain`](Self::in_domain) / [`external`](Self::external)).
    pub extra: Vec<(String, mycelium::CapValue)>,
}

#[cfg(feature = "llm")]
impl ModelProfile {
    /// A profile with only the model id — add attributes with [`with`](Self::with).
    pub fn new(model: impl Into<String>) -> Self {
        Self { model: model.into(), ctx_window: None, family: None, extra: Vec::new() }
    }

    /// Builder-style attribute (see [`llm_meta`] for the shared vocabulary). A repeated
    /// key replaces the earlier value; [`llm_meta::CTX_WINDOW`] / [`llm_meta::FAMILY`]
    /// land in the typed fields.
    pub fn with(mut self, attr: &str, value: mycelium::CapValue) -> Self {
        self.set(attr, value);
        self
    }

    /// Declare that this model's inference runs **inside the domain** — an engine on this node
    /// ([`llm_meta::LOCALITY`] = `in_domain`; post-360 row R).
    pub fn in_domain(self) -> Self {
        self.with(llm_meta::LOCALITY, mycelium::CapValue::Text(Arc::from(llm_meta::LOCALITY_IN_DOMAIN)))
    }

    /// Declare that this model's inference runs **outside the domain** — the backend sends the prompt
    /// to an endpoint off the mesh ([`llm_meta::LOCALITY`] = `external`; post-360 row R).
    pub fn external(self) -> Self {
        self.with(llm_meta::LOCALITY, mycelium::CapValue::Text(Arc::from(llm_meta::LOCALITY_EXTERNAL)))
    }

    /// In-place form of [`with`](Self::with). A key is held in one place at a time (R9-11): a correctly typed
    /// [`llm_meta::CTX_WINDOW`] / [`llm_meta::FAMILY`] clears an earlier value of that key in `extra`, and a value of
    /// another type for either clears the typed field, so the later value is the one advertised in either order.
    pub fn set(&mut self, attr: &str, value: mycelium::CapValue) {
        self.extra.retain(|(k, _)| k != attr);
        match (attr, &value) {
            (llm_meta::CTX_WINDOW, mycelium::CapValue::Integer(n)) => self.ctx_window = Some(*n),
            (llm_meta::FAMILY, mycelium::CapValue::Text(t)) => self.family = Some(t.to_string()),
            _ => {
                if attr == llm_meta::CTX_WINDOW {
                    self.ctx_window = None;
                }
                if attr == llm_meta::FAMILY {
                    self.family = None;
                }
                self.extra.push((attr.to_owned(), value));
            }
        }
    }

    /// The `llm-meta/{model}` capability this profile advertises.
    pub fn meta_capability(&self) -> Capability {
        let mut meta = Capability::new("llm-meta", self.model.as_str());
        if let Some(ctx) = self.ctx_window {
            meta = meta.with(llm_meta::CTX_WINDOW, mycelium::CapValue::Integer(ctx));
        }
        if let Some(family) = &self.family {
            meta = meta.with(llm_meta::FAMILY, mycelium::CapValue::Text(Arc::from(family.as_str())));
        }
        for (k, v) in &self.extra {
            meta = meta.with(k.as_str(), v.clone());
        }
        meta
    }
}

/// RAII registration for a served model: the prompt skill + the metadata ad.
/// Dropping retracts both (skill dispatch entry, `llm/…` cap, `llm-meta/…` cap).
#[cfg(feature = "llm")]
pub struct ModelReg {
    model: String,
    _skill: mycelium::PromptSkillHandle,
    meta: Option<mycelium::CapabilityReg>,
    advertised: Capability,
}

#[cfg(feature = "llm")]
impl ModelReg {
    /// The `llm-meta` capability currently advertised.
    pub fn advertised_meta(&self) -> &Capability {
        &self.advertised
    }

    /// Re-advertise the `llm-meta/{model}` ad with `profile`'s attributes (the dynamic
    /// ones — [`llm_meta::WARM`], [`llm_meta::VRAM_USED_MB`], … — change over a model's
    /// life). The skill registration is untouched. A no-op when nothing changed.
    ///
    /// **Why this is sequenced rather than a bare drop-and-advertise:** retracting an ad
    /// tombstones its KV key from the old persist task, and a fresh ad on the same key
    /// writes on the new task's first tick — two tasks on one node's HLC, where the later
    /// write wins LWW. If the tombstone ever landed second the ad would vanish until the
    /// new task's next 30 s tick. In practice it does not: measured over 60 warm/cold
    /// flips (2026-09-04), the bare form never blinked — tokio's timer driver runs the
    /// already-woken old task before the new interval's first tick. That ordering is a
    /// runtime detail, not a contract, so this method makes it explicit: the retraction
    /// is *observed* (a bounded structural poll on `resolve`) before the new ad is
    /// advertised. Cost: one scheduler hop. Returns `true` when the ad was replaced.
    ///
    /// **Since ER10 the hazard is closed in the substrate** (`mycelium_core::kv_persist::Registrations`):
    /// a node keeps its live registrations of each key, newest last, and a dropped handle
    /// writes nothing while a newer registration holds the key, so the old task's
    /// tombstone can no longer land over the new ad. The wait is kept — it is bounded and
    /// harmless — but it is no longer what makes this correct; advertising the new ad
    /// before dropping the old would now also be safe, and would avoid the moment between
    /// the two in which `llm-meta/{model}` reads absent.
    pub async fn refresh_meta(&mut self, agent: &Arc<GossipAgent>, profile: &ModelProfile) -> bool {
        let next = profile.meta_capability();
        if next == self.advertised {
            return false;
        }
        let caps = agent.capabilities();
        drop(self.meta.take());
        let filter = CapFilter::new("llm-meta", self.model.as_str());
        let me = agent.node_id().clone();
        // Bounded structural wait for the tombstone (typically one scheduler hop).
        for _ in 0..200 {
            if !caps.resolve(&filter).iter().any(|(n, _)| *n == me) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.meta = Some(caps.advertise_capability(next.clone(), META_INTERVAL));
        self.advertised = next;
        true
    }
}

/// Re-advertise interval for the `llm-meta` ad (freshness window is 3× this).
#[cfg(feature = "llm")]
const META_INTERVAL: Duration = Duration::from_secs(30);

/// Serve `profile.model` on this node: register the prompt skill (capability
/// `llm/{model}`, template in KV, `llm.invoke` dispatch) and advertise the parallel
/// attributed `llm-meta/{model}` ad that [`ModelQuery::constraints`] are tested against.
#[cfg(feature = "llm")]
pub async fn serve_model(
    agent: &Arc<GossipAgent>,
    profile: ModelProfile,
    template: mycelium::PromptTemplate,
    backend: Arc<dyn mycelium::LlmBackend>,
) -> Result<ModelReg, mycelium::PromptSkillError> {
    let skill = agent.llm().register_prompt_skill("llm", &profile.model, template, backend).await?;

    let meta = profile.meta_capability();
    let meta_reg = agent.capabilities().advertise_capability(meta.clone(), META_INTERVAL);

    Ok(ModelReg { model: profile.model, _skill: skill, meta: Some(meta_reg), advertised: meta })
}

// ── Call side (core-only — no feature gate) ───────────────────────────────────

/// Routing policy knobs.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `RouterConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct RouterConfig {
    /// How many candidates to try before giving up (failover depth).
    pub max_attempts: usize,
    /// RPC timeout for the **final** attempt (or a lone candidate): the full inference
    /// budget, since there is no one left to fail over to.
    pub call_timeout: Duration,
    /// RPC timeout for any **non-final** attempt, i.e. while failover candidates remain.
    /// Deliberately shorter than `call_timeout`: a mesh RPC to a dead peer has no fast
    /// connection-refused, so without this a candidate that died inside the SWIM detection
    /// window (still in `peers()` for a beat) would burn the full inference budget before
    /// failing over. Failing *over* fast is the right call when an alternative exists;
    /// the last candidate still gets `call_timeout` so a genuinely slow lone provider is
    /// not cut off.
    pub failover_timeout: Duration,
    /// Freshness window for opacity + pheromone load reads.
    pub load_max_age: Duration,
    /// How much rank score one of *this router's* in-flight calls adds to a provider —
    /// the local reservation (module doc). Fill is 0.0–1.0, so the default `0.1` reads
    /// as "ten of our own open calls weigh like a fully loaded trail". `0.0` disables
    /// reservations (pure pheromone + id order).
    pub reservation_weight: f32,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            call_timeout: Duration::from_secs(30),
            failover_timeout: Duration::from_secs(8),
            load_max_age: Duration::from_secs(10),
            reservation_weight: 0.1,
        }
    }
}

/// What to route: a model id plus optional constraints over the `llm-meta/{model}` ad
/// (e.g. `("ctx_window", CapConstraint::Gte(CapValue::Integer(32_768)))`). A provider is kept
/// only when its ad satisfies **every** constraint — several on one attribute make a range — and
/// carries each attribute named. Empty constraints skip the metadata lookup entirely.
#[derive(Clone, Debug)]
pub struct ModelQuery {
    pub model: String,
    pub constraints: Vec<(String, CapConstraint)>,
}

impl ModelQuery {
    pub fn new(model: impl Into<String>) -> Self {
        Self { model: model.into(), constraints: Vec::new() }
    }
}

/// A successfully routed inference.
#[derive(Debug, Clone)]
pub struct Routed {
    pub output: String,
    pub model_used: String,
    pub tokens_used: u32,
    /// The provider that answered.
    pub provider: NodeId,
    /// 1-based attempt index (1 = first candidate answered). Destinations the policy refused are
    /// not attempts: they are in [`refused`](Self::refused).
    pub attempt: usize,
    /// The request's data class, when the route classified it (post-360 row R).
    pub data_class: Option<String>,
    /// The destinations the policy refused for this call before the one that answered, with the
    /// refusal's reason (post-360 row R) — passed over, never dispatched to.
    pub refused: Vec<(NodeId, String)>,
}

/// The failure string an attempt records, **exactly**, when a provider's reply carries no `output` — what the routes
/// compare an [`RouteError::Exhausted`] failure with. Equality, not a prefix: a provider's own error is recorded as
/// `"{error}: {detail}"`, and one named `no_outputs_quota` is not a missing answer (ER24, review round 2).
pub const NO_OUTPUT_FAILURE: &str = "no_output: the provider's reply carries no output";

/// Why routing failed.
#[derive(Debug)]
pub enum RouteError {
    /// No live provider advertises `llm/{model}` (after constraint + opacity filtering).
    NoProvider,
    /// Every attempted candidate failed; per-node error strings in attempt order.
    Exhausted(Vec<(NodeId, String)>),
    /// **The call was cancelled** at the provider that ran it (identity-and-lifecycle I4): its gateway revoked the
    /// call's `call:` term while it ran (`data.reason` `cancelled`), or before it began (`data.cause` `revoked`).
    /// Final: the route stops here and tries no other provider — a retry would be a new envelope and a new term,
    /// which the cancel does not cover, so it would run the call the gateway cancelled. Earlier failed attempts are
    /// in `failures`.
    Cancelled { provider: NodeId, detail: String, failures: Vec<(NodeId, String)> },
    /// The gateway's action preflight refused the call for the HTTP client it was routed for
    /// (`InferenceRouter::call_as`, feature `gateway`): nothing was dispatched. The fields are what every gateway
    /// door answers with — the JSON-RPC `code`, the machine-readable `reason` (`action_denied`,
    /// `not_established`, …), the sentence, and the `data` object (`policy_revision`, `checked`, …).
    ///
    /// **Per destination (post-360 row R).** The preflight runs for each candidate in the router's
    /// order, and a refused candidate is passed over for the next; this is returned only when every
    /// candidate was refused (or the decision could not be recorded, which stops at once). With more
    /// than one candidate refused, `message` names each and `data.refused_destinations` lists them,
    /// with their locality and reason; `data.data_class` is the request's class when it was classified.
    Refused { code: i32, reason: String, message: String, data: serde_json::Value },
    /// The request could not be classified (post-360 row R): a declared class the node's
    /// `DataClassPolicy` (feature `gateway`) does not have, or a class declared to a node that
    /// classifies nothing. Nothing was routed.
    Unclassifiable(String),
}

impl fmt::Display for RouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RouteError::NoProvider => write!(f, "no provider for the requested model"),
            RouteError::Refused { reason, message, .. } => write!(f, "refused by policy ({reason}): {message}"),
            RouteError::Unclassifiable(why) => write!(f, "the request could not be classified: {why}"),
            RouteError::Cancelled { provider, detail, .. } => write!(f, "the call was cancelled at {provider}: {detail}"),
            RouteError::Exhausted(fails) => {
                write!(f, "all {} attempted provider(s) failed: ", fails.len())?;
                let mut first = true;
                for (node, err) in fails {
                    if !first {
                        write!(f, "; ")?;
                    }
                    write!(f, "{node}: {err}")?;
                    first = false;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for RouteError {}

/// Load-aware, failover-capable router over `llm/{model}` providers. Core-only: a node
/// needs no `llm` feature (and no local backend) to *call* models served elsewhere.
pub struct InferenceRouter {
    agent: Arc<GossipAgent>,
    cfg: RouterConfig,
    /// Local reservations: calls this router currently has open, per provider (node id
    /// string). Leaf lock — taken for a map read/write only, never across an await
    /// (lock-order row 36). Node-local by design: see the module doc.
    inflight: Mutex<HashMap<String, u32>>,
    /// How a client's request is classified (post-360 row R); `None` classifies nothing.
    #[cfg(feature = "gateway")]
    classes: Option<crate::classify::DataClassPolicy>,
}

/// One atomic pick: the chosen provider, the ranking it was chosen from, its reservation.
type Pick<'r> = (NodeId, Vec<(NodeId, f32)>, Reservation<'r>);

/// RAII reservation on one provider for the duration of one attempt.
struct Reservation<'r> {
    router: &'r InferenceRouter,
    node: String,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut map = self.router.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = map.get_mut(&self.node) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.node);
            }
        }
        metrics::gauge!("mycelium_reason_route_inflight").decrement(1.0);
    }
}

/// Whose action a routed call is: the node's own (`call`) or a gateway client's (`call_as`).
/// The marker keeps the lifetime in use in a build without `gateway`, whose variant carries it.
#[derive(Clone, Copy)]
enum Dispatch<'a> {
    AsNode(std::marker::PhantomData<&'a ()>),
    #[cfg(feature = "gateway")]
    ForClient {
        caller: Option<&'a mycelium::ResolvedPrincipal>,
        enforcement_point: &'a str,
        /// The request's class (row R), when this router classifies.
        class: Option<&'a mycelium::DataClass>,
    },
}

impl InferenceRouter {
    pub fn new(agent: Arc<GossipAgent>, cfg: RouterConfig) -> Self {
        Self {
            agent,
            cfg,
            inflight: Mutex::new(HashMap::new()),
            #[cfg(feature = "gateway")]
            classes: None,
        }
    }

    /// Classify every request routed for a gateway client by `policy` (post-360 row R): each
    /// [`call_as`](Self::call_as) carries a [`DataClass`](mycelium::DataClass) into the gateway's
    /// preflight beside the destination's locality, so a policy can say where each class may go.
    /// Without this, a routed request carries no class, and a policy rule about class decides
    /// *not established* for it.
    #[cfg(feature = "gateway")]
    pub fn with_data_classes(mut self, policy: crate::classify::DataClassPolicy) -> Self {
        self.classes = Some(policy);
        self
    }

    /// Where each provider of `model` declared its inference runs — the [`llm_meta::LOCALITY`]
    /// attribute of its `llm-meta/{model}` ad (post-360 row R). A provider absent from the map
    /// declared nothing, which is [`Locality::Unknown`](mycelium::Locality::Unknown).
    #[cfg(feature = "gateway")]
    pub fn localities(&self, model: &str) -> HashMap<NodeId, mycelium::Locality> {
        self.agent
            .capabilities()
            .resolve(&CapFilter::new("llm-meta", model))
            .into_iter()
            .map(|(n, cap)| {
                let locality = match cap.attributes.get(llm_meta::LOCALITY) {
                    Some(mycelium::CapValue::Text(t)) => mycelium::Locality::parse(t),
                    _ => mycelium::Locality::Unknown,
                };
                (n, locality)
            })
            .collect()
    }

    /// Calls this router currently has open against `node` (the local reservation count).
    pub fn inflight(&self, node: &NodeId) -> u32 {
        let map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        map.get(&node.to_string()).copied().unwrap_or(0)
    }

    /// Reserve `node` without ranking — kept for the reservation-accounting unit test; the
    /// routing path reserves through [`pick_and_reserve`](Self::pick_and_reserve).
    #[cfg(test)]
    fn reserve(&self, node: &NodeId) -> Reservation<'_> {
        let key = node.to_string();
        {
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            *map.entry(key.clone()).or_insert(0) += 1;
        }
        metrics::gauge!("mycelium_reason_route_inflight").increment(1.0);
        Reservation { router: self, node: key }
    }

    /// The ranked candidate list for `q`: resolve `llm/{model}`, intersect with the
    /// `llm-meta` ad when constraints are given, **drop nodes SWIM believes are dead**,
    /// drop opaque nodes, then sort by (score, node id) — the id tiebreak makes the order
    /// deterministic. The score is the pheromone fill (max `fill_ratio` across the node's
    /// fresh load entries; no trail is 0.0, transparent) **plus this router's open calls
    /// against the node × [`RouterConfig::reservation_weight`]** — the local reservation
    /// that covers the trail's propagation lag (module doc). The returned `f32` is that
    /// score.
    ///
    /// The liveness filter is load-bearing for failover. A killed node lingers in the
    /// capability *freshness* window for ~90 s (3× the 30 s re-advertise interval) — it
    /// stops refreshing but there is no instant tombstone, so `resolve` keeps returning
    /// it. Routing to it is expensive: a mesh RPC to a dead peer has no fast connection-
    /// refused, so it blocks the whole per-attempt timeout. `peers()` is the SWIM
    /// live-membership view, from which a failed node departs within its detection window
    /// (~`swim_probe_interval + swim_suspicion_timeout`, a few seconds by default) — an
    /// order of magnitude faster than freshness. So the router routes only to nodes SWIM
    /// currently believes are alive (plus **self**, always live and never in `peers()`).
    /// A brief window remains between a node's death and SWIM detecting it, bounded by one
    /// per-attempt timeout; that is inherent to the failure detector, not the router.
    pub fn candidates(&self, q: &ModelQuery) -> Vec<(NodeId, f32)> {
        let eligible = self.eligible_with_fill(q);
        let inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner()).clone();
        score_and_pick(eligible, &inflight, self.cfg.reservation_weight, &[]).0
    }

    /// Rank **and reserve** under one lock: the chosen provider's in-flight count is
    /// incremented before the lock is released, so a concurrent caller ranking a moment
    /// later already sees this reservation. `exclude` skips providers this call has
    /// already tried (failover). Returns the chosen node, the ranking it was chosen from
    /// (for the trace), and the RAII reservation. `None` when nothing eligible remains.
    fn pick_and_reserve(
        &self,
        q: &ModelQuery,
        exclude: &[NodeId],
    ) -> Option<Pick<'_>> {
        let eligible = self.eligible_with_fill(q);
        let (chosen, ranked, key) = {
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            let (ranked, chosen) = score_and_pick(eligible, &map, self.cfg.reservation_weight, exclude);
            let chosen = chosen?;
            let key = chosen.to_string();
            *map.entry(key.clone()).or_insert(0) += 1;
            (chosen, ranked, key)
        };
        metrics::gauge!("mycelium_reason_route_inflight").increment(1.0);
        Some((chosen, ranked, Reservation { router: self, node: key }))
    }

    /// The eligible providers for `q` with their pheromone fill only (no reservation
    /// weight, no lock): resolve, `llm-meta` constraints, SWIM liveness, opacity.
    fn eligible_with_fill(&self, q: &ModelQuery) -> Vec<(NodeId, f32)> {
        let caps = self.agent.capabilities();
        let mut nodes: Vec<NodeId> =
            caps.resolve(&CapFilter::new("llm", q.model.as_str())).into_iter().map(|(n, _)| n).collect();

        if !q.constraints.is_empty() {
            // Each constraint is tested against the ad (R9-04): a `CapFilter` keeps one constraint per attribute, so
            // folding the list into one kept only the last bound of a range. A missing attribute fails, as in a filter.
            let meta_nodes: Vec<NodeId> = caps
                .resolve(&CapFilter::new("llm-meta", q.model.as_str()))
                .into_iter()
                .filter(|(_, ad)| {
                    q.constraints
                        .iter()
                        .all(|(attr, c)| ad.attributes.get(attr.as_str()).is_some_and(|v| c.matches(v)))
                })
                .map(|(n, _)| n)
                .collect();
            nodes.retain(|n| meta_nodes.contains(n));
        }

        // Liveness: keep self (always live, never listed in its own peer set) + nodes SWIM
        // currently believes are alive. Drops a killed peer an order of magnitude sooner
        // than the capability freshness window would.
        let self_id = self.agent.node_id();
        let live: HashSet<NodeId> = self.agent.peers().into_iter().collect();
        nodes.retain(|n| n == self_id || live.contains(n));

        nodes.retain(|n| !caps.is_node_opaque(n, signal_kind::LLM_INVOKE, self.cfg.load_max_age));

        // Pheromone fill per node: max fill_ratio over its fresh load entries.
        let load = caps.peer_load(self.cfg.load_max_age);
        nodes
            .into_iter()
            .map(|n| {
                let ns = n.to_string();
                let fill = load
                    .iter()
                    .filter(|(node, _, _)| node.as_ref() == ns)
                    .map(|(_, _, s)| s.fill_ratio)
                    .fold(0.0_f32, f32::max);
                (n, fill)
            })
            .collect()
    }

    /// Route one inference: walk [`candidates`](Self::candidates) up to
    /// `max_attempts`, one RPC per candidate, failing over on error replies and RPC
    /// timeouts. When `trace` is given, the route decision is recorded once and each
    /// attempt as an `llm_call` event.
    ///
    /// **This node's own action**: the RPC is framed as the node (`ServiceHandle::rpc_call`),
    /// which is right for an embedder routing in-process. A gateway door routing *for an HTTP
    /// client* uses `call_as` (feature `gateway`), so the provider sees the client as the caller and
    /// the gateway's action preflight runs.
    pub async fn call(
        &self,
        q: &ModelQuery,
        input: &str,
        context: &HashMap<String, String>,
        trace: Option<&TraceRecorder>,
    ) -> Result<Routed, RouteError> {
        self.call_inner(Dispatch::AsNode(std::marker::PhantomData), q, input, context, trace).await
    }

    /// [`call`](Self::call) **for a gateway client**: the one way a route a companion mounts
    /// dispatches protected `llm.invoke`. `caller` is what the gateway's auth layer resolved for
    /// the HTTP request (axum's `Extension<ResolvedPrincipal>`); `enforcement_point` names the
    /// route in every evidence record (`gateway:reason/route`). Per attempt, the gateway's action
    /// preflight runs for `llm.invoke` on `prompt:llm/{model}@{provider}` — a refusal is
    /// [`RouteError::Refused`] and nothing is dispatched; a permit is dispatched with the client's
    /// caller context (`ServiceHandle::rpc_call_as`: the
    /// provider's `request_principal` is `Client(<the bearer's principal>)`, never this node) and
    /// its outcome recorded. Before this the façade called `rpc_call`, so the provider saw the
    /// gateway node as the caller and no evaluator was consulted.
    ///
    /// **Per destination (post-360 row R).** The preflight sees the destination it decides on —
    /// `llm/{model}@{provider}` and the provider's declared [`llm_meta::LOCALITY`] — and, when this
    /// router classifies ([`with_data_classes`](Self::with_data_classes)), the request's class (an
    /// unclassified request is the policy's default class). A candidate the policy refuses is passed
    /// over for the next in the router's order, without counting as an attempt; so a classified
    /// request reaches a permitted model when one exists, and is refused — every candidate named —
    /// when none does. See [`call_as_classified`](Self::call_as_classified) for a declared class.
    #[cfg(feature = "gateway")]
    pub async fn call_as(
        &self,
        caller: Option<&mycelium::ResolvedPrincipal>,
        enforcement_point: &str,
        q: &ModelQuery,
        input: &str,
        context: &HashMap<String, String>,
        trace: Option<&TraceRecorder>,
    ) -> Result<Routed, RouteError> {
        self.call_as_classified(caller, enforcement_point, q, input, context, None, trace).await
    }

    /// [`call_as`](Self::call_as) with the class the client **declared** (the façade reads it from
    /// [`DATA_CLASS_HEADER`](crate::DATA_CLASS_HEADER); post-360 row R). The declaration may raise the
    /// class the caller's principal carries and never lower it ([`DataClassPolicy`](crate::DataClassPolicy)).
    /// A class the policy does not have, or any declaration to a router that classifies nothing, is
    /// [`RouteError::Unclassifiable`] and nothing is routed — a declaration this node cannot honour is
    /// not silently dropped.
    #[cfg(feature = "gateway")]
    #[allow(clippy::too_many_arguments)]
    pub async fn call_as_classified(
        &self,
        caller: Option<&mycelium::ResolvedPrincipal>,
        enforcement_point: &str,
        q: &ModelQuery,
        input: &str,
        context: &HashMap<String, String>,
        declared: Option<&str>,
        trace: Option<&TraceRecorder>,
    ) -> Result<Routed, RouteError> {
        let class = match (&self.classes, declared) {
            (Some(policy), _) => Some(
                policy
                    .classify(caller.map(|c| c.principal()), declared)
                    .map_err(|e| RouteError::Unclassifiable(e.to_string()))?,
            ),
            (None, Some(d)) => {
                return Err(RouteError::Unclassifiable(crate::classify::ClassError::NotConfigured(d.into()).to_string()));
            }
            (None, None) => None,
        };
        self.call_inner(
            Dispatch::ForClient { caller, enforcement_point, class: class.as_ref() },
            q,
            input,
            context,
            trace,
        )
        .await
    }

    async fn call_inner(
        &self,
        dispatch: Dispatch<'_>,
        q: &ModelQuery,
        input: &str,
        context: &HashMap<String, String>,
        trace: Option<&TraceRecorder>,
    ) -> Result<Routed, RouteError> {
        // Same JSON the core's `llm.invoke` dispatch parses and `gw_llm_call` speaks
        // over the gateway (the structs are pub(crate) in core; the shape is wire-public).
        let request = serde_json::json!({
            "prompt": format!("llm/{}", q.model),
            "input": input,
            "context": context,
        });
        let payload = Bytes::from(request.to_string().into_bytes());

        // Row R: where each provider declared its inference runs, read once per call.
        #[cfg(feature = "gateway")]
        let localities = match dispatch {
            Dispatch::ForClient { .. } => self.localities(&q.model),
            Dispatch::AsNode(_) => HashMap::new(),
        };
        // Row R: one operation id for the whole call, so every candidate's evidence record — the refused ones and
        // the one dispatched — joins on it (each attempt still gets its own attempt id).
        // X4: a traced run's `run_id` is its `correlation` — the same value, carried onto every evidence record the
        // preflight writes for this route, so `mycelium explain --correlation <run_id>` joins the trace and the journal.
        #[cfg(feature = "gateway")]
        let call_params = {
            let mut meta = serde_json::json!({ "operation_id": call_operation_id(self.agent.node_id()) });
            if let Some(t) = trace {
                meta["correlation"] = serde_json::Value::String(t.run_id().to_string());
            }
            serde_json::json!({ "_meta": meta })
        };
        // Row R: the destinations the policy refused for this call, in the order they were tried.
        #[cfg(feature = "gateway")]
        let mut refused: Vec<(NodeId, mycelium::RefusedDestination, mycelium::GatewayRefusal)> = Vec::new();

        // Each attempt picks-and-reserves atomically against the providers not yet tried. An
        // attempt gets the full `call_timeout` when it is the last — no untried provider remains in
        // its ranking, or the failover depth is reached — and the shorter `failover_timeout`
        // otherwise (fail over fast, don't burn the inference budget on a candidate that may have
        // just died). A destination the policy refuses is passed over without counting as an
        // attempt (row R).
        let mut tried: Vec<NodeId> = Vec::new();
        let mut failures: Vec<(NodeId, String)> = Vec::new();
        let mut attempt = 0usize;
        let mut first_pick = true;
        while attempt < self.cfg.max_attempts {
            let Some((node, ranked, reservation)) = self.pick_and_reserve(q, &tried) else {
                if first_pick {
                    metrics::counter!("mycelium_reason_route_no_provider_total").increment(1);
                    return Err(RouteError::NoProvider);
                }
                break; // every eligible provider has been tried
            };
            // #802: for a client, a provider whose caller-context marker this gateway does not yet hold is not yet one
            // it can send to (gossip can deliver its `llm` advertisement first). Passed over, not an attempt, and
            // counted on the node's `/stats`; with none left before any pick, the route answers `NoProvider` — the
            // answer for a model nobody serves — never -32021.
            #[cfg(feature = "gateway")]
            if matches!(dispatch, Dispatch::ForClient { .. }) && !self.agent.gateway_sends_to(&node) {
                self.agent.gateway_note_passed_over();
                drop(reservation);
                tried.push(node);
                continue;
            }
            let node = &node;
            if first_pick {
                if let Some(t) = trace {
                    t.route(&q.model, &ranked, node);
                }
                first_pick = false;
            }
            let untried_after = ranked.iter().filter(|(n, _)| n != node && !tried.contains(n)).count();
            let last = untried_after == 0 || attempt + 1 >= self.cfg.max_attempts;
            let per_attempt_timeout = if last { self.cfg.call_timeout } else { self.cfg.failover_timeout };
            let started = std::time::Instant::now();
            let reply: Result<Bytes, String> = {
                // Reserved for exactly the attempt: the guard drops when the reply (or the
                // timeout) comes back, whether or not we fail over.
                let _reservation = reservation;
                match dispatch {
                    Dispatch::AsNode(_) => self
                        .agent
                        .service()
                        .rpc_call(node.clone(), signal_kind::LLM_INVOKE, payload.clone(), per_attempt_timeout)
                        .await
                        .or_else(|e| match e {
                            mycelium::RpcError::Refused(r) => Ok(as_reply(&r)),
                            e => Err(e.to_string()),
                        }),
                    #[cfg(feature = "gateway")]
                    Dispatch::ForClient { caller, enforcement_point, class } => {
                        // The same preflight `/mcp`, `/a2a` and `/gateway/llm/call` run, between the
                        // auth layer and the dispatch — told, since row R, which destination it is
                        // deciding on and what the request carries.
                        let destination = mycelium::Destination::new(
                            format!("llm/{}@{node}", q.model),
                            localities.get(node).copied().unwrap_or(mycelium::Locality::Unknown),
                        );
                        let mut facts = mycelium::RouteFacts::new(destination.clone())
                            .with_refused(refused.iter().map(|(_, d, _)| d.clone()).collect());
                        if let Some(c) = class {
                            facts = facts.with_data_class(c.clone());
                        }
                        let preflight = self
                            .agent
                            .gateway_preflight_routed(
                                caller,
                                signal_kind::LLM_INVOKE,
                                &format!("prompt:llm/{}@{node}", q.model),
                                &serde_json::json!({ "input": input, "context": context }),
                                &call_params,
                                enforcement_point,
                                &facts,
                            )
                            .await;
                        if let Some(r) = preflight.refusal() {
                            if let Some(t) = trace {
                                // Nothing was sent to this destination: the trace says it was refused, not that a call failed.
                                t.llm_call(node, false, 0, 0, Some(&format!("refused by policy, not dispatched: {}", r.message)));
                            }
                            metrics::counter!("mycelium_reason_route_policy_refusals_total").increment(1);
                            // A decision that could not be recorded stops the route: trying the
                            // next destination would only multiply unrecorded decisions.
                            let unrecorded = r.reason == "evidence_not_recorded";
                            refused.push((node.clone(), mycelium::RefusedDestination::new(destination, r.reason.clone()), r));
                            if unrecorded {
                                return Err(refusal_of(&q.model, class, refused));
                            }
                            tried.push(node.clone());
                            continue; // passed over: not an attempt
                        }
                        // Round-2 review A: a classifying router's guarantee is a decision on the class and
                        // the destination. With no evaluator attached (before one is attached, or a build
                        // without `tls`), nothing decides — so nothing is dispatched, rather than anywhere.
                        if class.is_some() && preflight.is_inert() {
                            metrics::counter!("mycelium_reason_route_policy_refusals_total").increment(1);
                            return Err(RouteError::Refused {
                                code: -32031,
                                reason: "authority_not_established".into(),
                                message: "this router classifies requests, and no action evaluator is attached to \
                                          decide where a class may go: nothing is routed until one is"
                                    .into(),
                                data: serde_json::json!({
                                    "reason": "authority_not_established",
                                    "errors": ["no action evaluator is attached"],
                                    "data_class": class.map(|c| serde_json::json!({ "class": c.class, "source": c.source.label() })),
                                }),
                            });
                        }
                        let dispatched = self
                            .agent
                            .service()
                            .rpc_call_as(caller, node.clone(), signal_kind::LLM_INVOKE, payload.clone(), per_attempt_timeout)
                            .await;
                        self.agent.gateway_record_execution(&preflight, &dispatched).await;
                        dispatched.or_else(|e| match e {
                            mycelium::GatewayDispatchError::Refused(r) => Ok(as_reply(&r)),
                            e => Err(e.to_string()),
                        })
                    }
                }
            };
            let duration_ms = started.elapsed().as_millis() as u64;
            metrics::counter!("mycelium_reason_route_attempts_total").increment(1);

            let err = match reply {
                Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                    Ok(v) => {
                        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
                            let detail = v.get("detail").and_then(|d| d.as_str()).unwrap_or("");
                            // I4: a cancelled call is final — never retried on the next provider under a new term.
                            if is_cancelled(&v) {
                                if let Some(t) = trace {
                                    t.llm_call(node, false, 0, duration_ms, Some(&format!("{e}: {detail}")));
                                }
                                metrics::counter!("mycelium_reason_route_cancelled_total").increment(1);
                                return Err(RouteError::Cancelled { provider: node.clone(), detail: format!("{e}: {detail}"), failures });
                            }
                            format!("{e}: {detail}")
                        } else if !v["output"].is_string() {
                            // ER24, review round 1: a reply with no output is a failed attempt — another provider may
                            // answer — never a completion with empty content the provider did not give.
                            NO_OUTPUT_FAILURE.to_string()
                        } else {
                            let output = v["output"].as_str().unwrap_or_default().to_owned();
                            let model_used = v["model_used"].as_str().unwrap_or_default().to_owned();
                            let tokens_used = v["tokens_used"].as_u64().unwrap_or(0) as u32;
                            if let Some(t) = trace {
                                t.llm_call(node, true, tokens_used, duration_ms, None);
                            }
                            #[cfg(feature = "gateway")]
                            let (data_class, refused) = match dispatch {
                                Dispatch::ForClient { class, .. } => (
                                    class.map(|c| c.class.clone()),
                                    refused.iter().map(|(n, d, _)| (n.clone(), d.reason.clone())).collect(),
                                ),
                                Dispatch::AsNode(_) => (None, Vec::new()),
                            };
                            #[cfg(not(feature = "gateway"))]
                            let (data_class, refused) = (None, Vec::new());
                            return Ok(Routed {
                                output,
                                model_used,
                                tokens_used,
                                provider: node.clone(),
                                attempt: attempt + 1,
                                data_class,
                                refused,
                            });
                        }
                    }
                    Err(e) => format!("undecodable reply: {e}"),
                },
                Err(e) => e,
            };
            if let Some(t) = trace {
                t.llm_call(node, false, 0, duration_ms, Some(&err));
            }
            failures.push((node.clone(), err));
            tried.push(node.clone());
            attempt += 1;
            // Failover: this attempt failed and it was not the last.
            if !last {
                metrics::counter!("mycelium_reason_route_failovers_total").increment(1);
            }
        }
        // Row R: nothing dispatched and every candidate refused — the refusal, every one named.
        #[cfg(feature = "gateway")]
        if failures.is_empty() && !refused.is_empty() {
            let class = match dispatch {
                Dispatch::ForClient { class, .. } => class,
                Dispatch::AsNode(_) => None,
            };
            return Err(refusal_of(&q.model, class, refused));
        }
        metrics::counter!("mycelium_reason_route_exhausted_total").increment(1);
        Err(RouteError::Exhausted(failures))
    }
}

/// A refusal by the provider's node, as the built-in provider words its own, so that one rule decides what is final ([`is_cancelled`]).
fn as_reply(r: &mycelium::Refusal) -> bytes::Bytes {
    let mut data = if r.data.is_object() { r.data.clone() } else { serde_json::json!({}) };
    data["reason"] = r.reason.clone().into();
    serde_json::json!({ "error": r.reason, "detail": r.message, "data": data }).to_string().into()
}

/// **Is this provider reply a cancellation?** (identity-and-lifecycle I4.) The built-in `llm.invoke` provider answers a
/// call stopped while it ran with `data.reason` `cancelled`, and one whose `call:` term was already revoked when it
/// was admitted with `data.detail` `call_mandate_not_established`, `data.cause` `revoked`. Both are the gateway's
/// cancel, and final. `data.reason` `cancelled` is also the answer when the **caller's own mandate** lapses while the
/// call runs (#794's review, K7): the route stops then too — a retry would run under the same lapsed mandate. Any
/// other `call_mandate_not_established` cause is not final: another provider may admit the call.
pub(crate) fn is_cancelled(reply: &serde_json::Value) -> bool {
    let data = &reply["data"];
    data["reason"].as_str() == Some("cancelled")
        || (data["detail"].as_str() == Some("call_mandate_not_established") && data["cause"].as_str() == Some("revoked"))
}

/// A correlation id for one routed call (row R): this node, the wall clock and a process-local sequence. Not
/// authority — the gateway's own rule for `_meta.operation_id`.
#[cfg(feature = "gateway")]
fn call_operation_id(node: &NodeId) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("reason:{node}/{ms:x}/{:x}", SEQ.fetch_add(1, Ordering::Relaxed))
}

/// The refusal a route answers when the policy refused every candidate (row R). One refused
/// candidate answers exactly as the gateway's preflight did, plus `refused_destinations` and
/// `data_class` in `data`; several answer with the first's code and reason (the most preferred
/// destination's), and a message naming each.
#[cfg(feature = "gateway")]
fn refusal_of(
    model: &str,
    class: Option<&mycelium::DataClass>,
    refused: Vec<(NodeId, mycelium::RefusedDestination, mycelium::GatewayRefusal)>,
) -> RouteError {
    let listed: Vec<serde_json::Value> = refused
        .iter()
        .map(|(_, d, r)| {
            serde_json::json!({
                "destination": d.destination.name,
                "locality": d.destination.locality.label(),
                "reason": d.reason,
                "message": r.message,
            })
        })
        .collect();
    let names: Vec<String> = refused
        .iter()
        .map(|(_, d, _)| format!("{} ({}, {})", d.destination.name, d.destination.locality, d.reason))
        .collect();
    let several = refused.len() > 1;
    let Some((_, _, first)) = refused.into_iter().next() else {
        return RouteError::NoProvider;
    };
    let message = if several {
        let of_class = class.map(|c| format!(" for {} data", c.class)).unwrap_or_default();
        format!("no destination for model {model}{of_class} is permitted: {}", names.join("; "))
    } else {
        first.message.clone()
    };
    let mut data = first.data.clone();
    if let Some(obj) = data.as_object_mut() {
        obj.insert("refused_destinations".into(), serde_json::Value::Array(listed));
        if let Some(c) = class {
            obj.insert(
                "data_class".into(),
                serde_json::json!({ "class": c.class, "source": c.source.label() }),
            );
        }
    }
    RouteError::Refused { code: first.code, reason: first.reason, message, data }
}

/// Score `eligible` (pheromone fill) against the given in-flight map, rank, and choose the
/// first provider not in `exclude`. Pure — the one selection rule `candidates()` (observing,
/// on a snapshot) and `pick_and_reserve()` (acting, under the lock) both apply.
fn score_and_pick(
    eligible: Vec<(NodeId, f32)>,
    inflight: &HashMap<String, u32>,
    weight: f32,
    exclude: &[NodeId],
) -> (Vec<(NodeId, f32)>, Option<NodeId>) {
    let mut ranked: Vec<(NodeId, f32)> = eligible
        .into_iter()
        .map(|(n, fill)| {
            let reserved = inflight.get(&n.to_string()).copied().unwrap_or(0) as f32;
            (n, fill + reserved * weight)
        })
        .collect();
    rank(&mut ranked);
    let chosen = ranked.iter().map(|(n, _)| n).find(|n| !exclude.contains(n)).cloned();
    (ranked, chosen)
}

/// The candidate order: score ascending, then node-id string (deterministic ties).
fn rank(ranked: &mut [(NodeId, f32)]) {
    ranked.sort_by(|(na, fa), (nb, fb)| {
        fa.total_cmp(fb).then_with(|| na.to_string().cmp(&nb.to_string()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The candidate ordering contract, tested as a pure sort (the same comparator
    /// `candidates()` applies): score ascending, then node-id string for determinism.
    #[test]
    fn candidate_ordering_is_deterministic() {
        let n = |p: u16| NodeId::new("127.0.0.1", p).unwrap();
        let mut ranked = vec![
            (n(9003), 0.5_f32),
            (n(9002), 0.0),
            (n(9001), 0.5),
            (n(9000), 0.0),
        ];
        rank(&mut ranked);
        let order: Vec<String> = ranked.iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(
            order,
            vec!["127.0.0.1:9000", "127.0.0.1:9002", "127.0.0.1:9001", "127.0.0.1:9003"],
        );
        // Re-sorting an already-sorted list is a fixpoint (stability under repetition).
        let again = {
            let mut r = ranked.clone();
            rank(&mut r);
            r
        };
        assert_eq!(
            again.iter().map(|(n, _)| n.to_string()).collect::<Vec<_>>(),
            order,
        );
    }

    /// R9-11 (engineering review): a reserved key set with the wrong type went to `extra`, and a later correctly typed
    /// value went to the typed field while the `extra` copy stayed — written over it in the ad. "A repeated key replaces
    /// the earlier value", in either order. Seen failing first.
    #[cfg(feature = "llm")]
    #[test]
    fn a_repeated_reserved_key_replaces_the_earlier_value_in_either_order() {
        use mycelium::CapValue;
        let ad = |p: &ModelProfile, k: &str| p.meta_capability().attributes.get(k).cloned();
        // Mistyped, then corrected.
        let p = ModelProfile::new("m")
            .with(llm_meta::CTX_WINDOW, CapValue::Text(Arc::from("8k")))
            .with(llm_meta::CTX_WINDOW, CapValue::Integer(8192))
            .with(llm_meta::FAMILY, CapValue::Integer(3))
            .with(llm_meta::FAMILY, CapValue::Text(Arc::from("llama")));
        assert_eq!(ad(&p, llm_meta::CTX_WINDOW), Some(CapValue::Integer(8192)));
        assert_eq!(ad(&p, llm_meta::FAMILY), Some(CapValue::Text(Arc::from("llama"))));
        assert!(p.extra.is_empty(), "{:?}", p.extra);
        // Typed, then a value of another type: the later value is the one advertised, and the typed field is cleared.
        let p = ModelProfile::new("m")
            .with(llm_meta::CTX_WINDOW, CapValue::Integer(8192))
            .with(llm_meta::CTX_WINDOW, CapValue::Text(Arc::from("8k")))
            .with(llm_meta::FAMILY, CapValue::Text(Arc::from("llama")))
            .with(llm_meta::FAMILY, CapValue::Integer(3));
        assert_eq!(ad(&p, llm_meta::CTX_WINDOW), Some(CapValue::Text(Arc::from("8k"))));
        assert_eq!(ad(&p, llm_meta::FAMILY), Some(CapValue::Integer(3)));
        assert_eq!((p.ctx_window, p.family.as_deref()), (None, None));
    }

    #[test]
    fn a_cancelled_reply_is_final_and_no_other_refusal_is() {
        use serde_json::json;
        // The provider's answer to a call cancelled while it ran (`llm.rs`), and to one cancelled before it began.
        assert!(is_cancelled(&json!({"error": "cancelled", "detail": "cancelled: the call's authority lapsed while it ran", "code": -32603, "data": {"reason": "cancelled"}})));
        assert!(is_cancelled(&json!({"error": "authority_not_established", "code": -32031, "data": {"reason": "authority_not_established", "detail": "call_mandate_not_established", "cause": "revoked"}})));
        // Not a cancellation: another provider may run the call.
        for other in [
            json!({"error": "authority_not_established", "data": {"reason": "authority_not_established", "detail": "call_mandate_not_established", "cause": "no_call_mandate"}}),
            json!({"error": "authority_not_established", "data": {"reason": "authority_not_established", "detail": "door_cannot_stop"}}),
            json!({"error": "llm_error", "detail": "boom"}),
            json!({"error": "cancelled"}),
        ] {
            assert!(!is_cancelled(&other), "{other}");
        }
    }

    #[test]
    fn route_error_display() {
        let n = |p: u16| NodeId::new("127.0.0.1", p).unwrap();
        assert_eq!(RouteError::NoProvider.to_string(), "no provider for the requested model");
        let e = RouteError::Exhausted(vec![
            (n(9000), "timeout".into()),
            (n(9001), "llm_error: boom".into()),
        ]);
        let s = e.to_string();
        assert!(s.contains("all 2 attempted provider(s) failed"));
        assert!(s.contains("127.0.0.1:9000: timeout"));
        assert!(s.contains("127.0.0.1:9001: llm_error: boom"));
    }

    /// 0.6.1 regression gate, pure: four successive picks against two equal providers, each
    /// pick applying its own reservation before the next — the order every atomic
    /// `pick_and_reserve` sequence produces regardless of interleaving — alternate A B A B.
    /// (0.6.0 ranked from a snapshot and reserved later, so simultaneous callers could all
    /// pick A.) Also: `exclude` skips a tried provider even when it ranks first.
    #[test]
    fn score_and_pick_alternates_when_each_pick_reserves() {
        let a = NodeId::new("127.0.0.1", 9000).unwrap();
        let b = NodeId::new("127.0.0.1", 9001).unwrap();
        let eligible = || vec![(a.clone(), 0.0_f32), (b.clone(), 0.0_f32)];
        let mut inflight: HashMap<String, u32> = HashMap::new();
        let mut picks = Vec::new();
        for _ in 0..4 {
            let (_, chosen) = score_and_pick(eligible(), &inflight, 0.1, &[]);
            let chosen = chosen.unwrap();
            *inflight.entry(chosen.to_string()).or_insert(0) += 1;
            picks.push(chosen);
        }
        assert_eq!(picks, vec![a.clone(), b.clone(), a.clone(), b.clone()]);
        // failover: a ranks first (tie on id) but is excluded → b
        let (_, chosen) = score_and_pick(eligible(), &HashMap::new(), 0.1, std::slice::from_ref(&a));
        assert_eq!(chosen, Some(b.clone()));
        let (_, none) = score_and_pick(eligible(), &HashMap::new(), 0.1, &[a.clone(), b.clone()]);
        assert_eq!(none, None, "nothing left to try");
    }

    /// The reservation guard: `reserve` counts up, dropping counts down (and clears the
    /// entry at zero), and a reserved provider's score rises by `reservation_weight`
    /// per open call — enough to lose an equal-fill tie it would otherwise win on id.
    #[tokio::test]
    async fn reservations_count_and_release() {
        let node = NodeId::new("127.0.0.1", 9100).unwrap();
        let agent = Arc::new(GossipAgent::new(node.clone(), mycelium::GossipConfig::default()));
        let router = InferenceRouter::new(agent, RouterConfig::default());
        let a = NodeId::new("127.0.0.1", 9000).unwrap();
        let b = NodeId::new("127.0.0.1", 9001).unwrap();
        assert_eq!(router.inflight(&a), 0);
        {
            let _r1 = router.reserve(&a);
            let _r2 = router.reserve(&a);
            assert_eq!(router.inflight(&a), 2);
            // Scoring as candidates() does it: fill 0 for both, a carries two reservations.
            let w = router.cfg.reservation_weight;
            let mut ranked = vec![(a.clone(), 0.0 + 2.0 * w), (b.clone(), 0.0)];
            rank(&mut ranked);
            assert_eq!(ranked[0].0, b, "the reserved provider loses the tie it wins on id alone");
        }
        assert_eq!(router.inflight(&a), 0, "guards released, entry cleared");
        assert!(router.inflight.lock().unwrap().is_empty());
    }
}
