//! OSGi-style capability/requirement model with emergent group formation.
//!
//! Nodes advertise what they provide (`Capability`) under `cap/{node_id}/{ns}/{name}`
//! and declare what they need (`CapFilter`) under `req/{node_id}/{ns}/{name}`.
//! `CapFilter::matches(capability)` decides whether a provider satisfies a
//! requirement.
//!
//! `CapabilityGroupDef` defines an *emergent group*: any node whose own
//! capabilities match the def's `filter` self-joins, no operator coordination
//! required. The protocol's biological framing: each organism independently
//! determines whether it fits a niche, no coordinator assigns membership.

use crate::config::GroupTopologyPolicy;
use crate::node_id::NodeId;
use std::collections::BTreeMap;
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, sync::{Arc, atomic::{AtomicBool, Ordering as AOrdering}}};
use tokio::sync::{oneshot, Notify};

/// A typed capability/requirement attribute value.
///
/// `Text`/`Integer`/`Bool`/`Version` are totally ordered. `Float` uses
/// `f64::partial_cmp`, so NaN comparisons return `None` and fail any
/// gt/gte/lt/lte constraint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CapValue {
    Text(Arc<str>),
    Integer(i64),
    Float(f64),
    Bool(bool),
    /// Semantic version triple (major, minor, patch). Lexicographic order.
    Version([u32; 3]),
}

/// Filter operator over a single attribute.
///
/// Type-cross constraints (e.g. comparing `Integer` against `Text`) always
/// fail to match — different `CapValue` variants are incomparable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CapConstraint {
    Eq(CapValue),
    Ne(CapValue),
    Gt(CapValue),
    Gte(CapValue),
    Lt(CapValue),
    Lte(CapValue),
}

/// Sort direction for [`CapRanking`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RankingOrder {
    Ascending,
    Descending,
}

/// Optional ranking applied to filter matches after the attribute constraints
/// have all been satisfied. Sorts providers by the named attribute, in a total
/// order (ER14): numbers by value — an `Integer` beside a `Float` included — in
/// the requested direction; a value of another type after them, in a fixed type
/// order (versions, text, booleans) that the direction does not reverse; an
/// incomparable value (`Float(NaN)`) after every comparable one; providers missing
/// the attribute last. Ties keep scan order. Constraints are unchanged by this:
/// an `Integer` constraint still does not match a `Float` attribute.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapRanking {
    pub attribute: Arc<str>,
    pub order:     RankingOrder,
}

/// Discriminated filter over a `{namespace, name}` capability shape plus zero
/// or more attribute constraints. All constraints must match for the filter
/// to match a capability. An optional [`CapRanking`] post-orders the matches
/// without affecting which matches are selected.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapFilter {
    pub namespace:  Arc<str>,
    pub name:       Arc<str>,
    pub attributes: BTreeMap<Arc<str>, CapConstraint>,
    /// `#[serde(default)]` so encoded filters that pre-date Phase 6 still
    /// decode (treating absence as "no ranking").
    #[serde(default)]
    pub ranking:    Option<CapRanking>,
    /// If set, the caller's own bound on an advertisement's age: **every local
    /// entry point that takes this filter** skips a `cap/` or `gcap/` entry
    /// not refreshed within this window — `resolve` and `resolve_for_caller`,
    /// `resolve_wiring` (with or without locality), `signal_wired_via` (with or
    /// without locality), `demand` (its providers; the demanding side is a
    /// requirement's own freshness), the requirement paths, and the standing
    /// watches `watch_capabilities`, `watch_requirement`, `watch_wiring` and
    /// `watch_demand`, which also wake at the bound (decision D12, ER35,
    /// R10-04). A group projection (`gcap/`) is judged against
    /// `max(max_age, 2 × its own refresh interval)`: the library rewrites it on
    /// its own 60 s cadence, so its age inside that cycle says nothing about the
    /// member's health; a `cap/` advertisement is judged against `max_age` as
    /// given. Useful for crash-detection: a node that dies without sending
    /// tombstones ages out after `max_age` rather than the three refresh
    /// intervals every reader applies anyway. Must be larger than the
    /// `interval` passed to `advertise_capability` to avoid false positives —
    /// a multiple of 4–6× is typical.
    ///
    /// **Not gossiped** (`#[serde(skip)]`): it is the caller's acceptance
    /// criterion and is not imposed on peers. So a stored requirement (`req/`),
    /// a group's [`requires`](CapabilityGroupDef::requires) and a filter decoded
    /// from a gateway request carry none.
    #[serde(skip)]
    pub max_age:    Option<std::time::Duration>,
    /// When set, `matches` only accepts capabilities whose `schema_id` equals
    /// this value exactly. Gossip-propagated in `req/` KV entries so that
    /// requirements can declare a schema preference cluster-wide. `None` means
    /// accept any schema, including capabilities with no `schema_id` set.
    #[serde(default)]
    pub schema_id:  Option<Arc<str>>,
}

/// What a node advertises it can provide.
///
/// Stored at `cap/{node_id}/{namespace}/{name}` as bincode-encoded bytes.
/// `attributes` carries the typed values that filters match against.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capability {
    pub namespace:          Arc<str>,
    pub name:               Arc<str>,
    pub attributes:         BTreeMap<Arc<str>, CapValue>,
    /// Allowlist of caller identities that may resolve this capability.
    /// Empty = unrestricted. Non-empty = `resolve_for_caller` returns this
    /// entry only when `CallerContext::caller_id` is in the list.
    #[serde(default)]
    pub authorized_callers: Vec<Arc<str>>,
    /// Optional schema identifier for this capability's invocation contract.
    /// Gossip-propagated. Callers can filter on this via `CapFilter::with_schema`
    /// to ensure they only wire to providers whose contract matches their
    /// expectations. Format is free-form — e.g. `"acme-ml/v1.2"` or a URN.
    /// `None` means unversioned / no schema constraint.
    #[serde(default)]
    pub schema_id:          Option<Arc<str>>,
    /// JSON Schema (as a JSON string) describing the expected request payload.
    /// Gossip-propagated alongside the capability so callers can inspect the
    /// input contract without a separate KV lookup.
    #[serde(default)]
    pub input_schema:       Option<Arc<str>>,
    /// JSON Schema describing the response payload.
    #[serde(default)]
    pub output_schema:      Option<Arc<str>>,
}

/// Caller identity passed to [`CapabilitiesHandle::resolve_for_caller`](crate::CapabilitiesHandle::resolve_for_caller).
///
/// For unauthenticated internal callers use `CallerContext::unrestricted()`.
/// For language-bridge or SkillRunner callers set `caller_id` to the
/// identity string declared in `[capability.policy].authorized_callers`.
#[derive(Clone, Debug, Default)]
pub struct CallerContext {
    /// Opaque identity string for the caller. Compared against
    /// `Capability::authorized_callers` at resolve time.
    pub caller_id: Option<Arc<str>>,
}

impl CallerContext {
    /// No restriction — equivalent to the bare `resolve()` call.
    pub fn unrestricted() -> Self { Self { caller_id: None } }

    /// Named identity; only capabilities that list this ID (or are unrestricted) are returned.
    pub fn for_caller(id: impl Into<Arc<str>>) -> Self {
        Self { caller_id: Some(id.into()) }
    }

    /// Returns `true` if `cap` is visible to this caller context.
    pub(crate) fn can_see(&self, cap: &Capability) -> bool {
        if cap.authorized_callers.is_empty() { return true; }
        match &self.caller_id {
            None     => false,
            Some(id) => cap.authorized_callers.iter().any(|a| a.as_ref() == id.as_ref()),
        }
    }
}

/// Push notification delivered by `watch_capabilities`.
#[derive(Clone, Debug)]
pub enum CapabilityEvent {
    Added {
        node_id:    NodeId,
        capability: Capability,
    },
    Removed {
        node_id:   NodeId,
        namespace: Arc<str>,
        name:      Arc<str>,
    },
}

/// Outcome of a single requirement-resolution snapshot.
#[derive(Clone, Debug, PartialEq)]
pub enum RequirementStatus {
    Satisfied   { providers: Vec<(NodeId, Capability)> },
    Unsatisfied { filter:    CapFilter },
}

/// Drop to retract an advertised capability. The dropping side gossips a
/// tombstone for `cap/{node_id}/{namespace}/{name}`.
pub struct CapabilityReg {
    pub(crate) _retract: oneshot::Sender<()>,
}

/// RAII guard that signals the consolidated opacity watcher when the
/// `RequirementHandle` that owns it is dropped.
pub(crate) struct OpacityDropGuard {
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) notify:    Arc<Notify>,
}

impl Drop for OpacityDropGuard {
    fn drop(&mut self) {
        self.cancelled.store(true, AOrdering::Release);
        self.notify.notify_one();
    }
}

/// Drop to retract a declared requirement. Tombstones both `req/{…}` and any
/// `sys/load/{…}/req/{…}` opacity entry that this requirement may have
/// written when unsatisfied (see Phase 3d auto-opacity).
pub struct RequirementHandle {
    pub(crate) _retract:      oneshot::Sender<()>,
    pub(crate) _opacity_drop: OpacityDropGuard,
}

/// Definition of an emergent capability group.
///
/// A node whose own capabilities match `filter` (evaluated against every
/// known `cap/{self}/*` entry) self-joins via `join_group(name)`. When the
/// definer drops its `CapabilityGroupHandle` the def is tombstoned and all
/// members self-leave. A definer that stops or dies leaves the def in place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapabilityGroupDef {
    pub filter:          CapFilter,
    /// Optional per-group topology policy, carried with the definition. **Not read by the topology gate**
    /// (not built): the gate reads only `config.topology_policies[group]` (`ConsensusHandle::group_propose` and the
    /// gateway's `overlay_make_engine`).
    pub topology_policy: Option<GroupTopologyPolicy>,
    /// Group-level capabilities the group asserts when it has any cap-joined
    /// members. Each member writes its own per-member projection under
    /// `gcap/{group}/{ns}/{name}/{member_node_id}`. Used by
    /// `signal_wired_via` and `watch_wiring` to discover provider groups.
    #[serde(default)]
    pub provides:        Vec<Capability>,
    /// Filters that the group's signal-flow depends on. When a filter is
    /// unsatisfied the group membership task writes a
    /// `sys/load/{node}/group-req/{group}/{idx}` opacity entry, making the
    /// node opaque until the requirement is met. `signal_wired_via(filter)`
    /// is the actual send primitive.
    ///
    /// A member reads these filters from `cap-group/{group}` as gossiped, so a
    /// filter's [`max_age`](CapFilter::max_age) — never gossiped (decision D12) —
    /// does not reach it: a member judges each requirement by the `kv.expiry`
    /// window alone (ER35, R10-04).
    #[serde(default)]
    pub requires:        Vec<CapFilter>,
}

/// Drop, while the node runs, to tombstone `cap-group/{group}`. All matching members will see the
/// tombstone via gossip and self-leave the group.
///
/// **The definition is the fleet's, not its definer's**: it stays when the node that declared it stops or dies with
/// this handle alive, so a pool heals without its operator. Nothing ages it out. To remove one that nobody declares any
/// more, define the name again and drop the handle.
pub struct CapabilityGroupHandle {
    pub(crate) _kept:    Option<mycelium_core::kv_persist::KeptKey>,
    pub(crate) _retract: oneshot::Sender<()>,
    pub(crate) group:    Arc<str>,
}

/// Output of `resolve_wiring` / `watch_wiring`. The `Wired` variant lists every
/// provider that currently satisfies the filter — both group-level projections
/// (`gcap/`) and standalone node capabilities (`cap/`). `shared_locality_depth`
/// is computed in Phase 5 and is `0` for Phase 4-only matches.
#[derive(Clone, Debug, PartialEq)]
pub enum WiringStatus {
    Wired   { providers: Vec<WiringProvider> },
    Unwired { filter:    CapFilter },
}

/// Outcome of a `signal_wired_via` / `signal_wired_via_locality` call.
/// Distinguishes the two empty-set cases at the type level so the caller
/// doesn't have to query wiring separately to tell them apart:
///
/// - `Emitted { providers }` — wiring resolved; one signal was dispatched
///   per listed provider (the `providers` Vec can be empty only when a
///   locality preference filtered every candidate out — i.e., the filter
///   matched at least one provider in the raw scan but `LocalityPreference::Strict`
///   rejected all of them).
/// - `Unwired { filter }` — no `cap/` or `gcap/` entries matched the filter
///   at the moment of the call. The signal was not dispatched. Caller can
///   subscribe to `watch_wiring(filter)` to react when wiring restores.
#[derive(Clone, Debug, PartialEq)]
pub enum WiredEmitOutcome {
    Emitted { providers: Vec<WiringProvider> },
    Unwired { filter:    CapFilter },
}

/// Aggregate "how many want this vs. how many offer it" view, computed across
/// the local KV state. Surfaced by `watch_demand` / `demand` so application
/// code can decide whether to spin up a new provider, scale down, or rebalance.
/// The library itself never auto-advertises in response to high demand —
/// turning pressure into action is an application-layer decision.
///
/// `demand_pressure` is `demanding_nodes.len() / max(providers.len(), 1)` as
/// an `f32`. A pressure of `1.0` means "one declared requirement per
/// available provider"; values much above `1.0` indicate undersupply.
#[derive(Clone, Debug, PartialEq)]
pub struct DemandStatus {
    pub filter:          CapFilter,
    pub demanding_nodes: Vec<NodeId>,
    pub providers:       Vec<NodeId>,
    pub demand_pressure: f32,
}

/// One discovered provider for a wiring filter.
#[derive(Clone, Debug, PartialEq)]
pub enum WiringProvider {
    /// An emergent group whose collective `provides` projection matches the
    /// filter. `contributors` lists every member whose `gcap/{group}/...`
    /// entry contributed to the match — useful for retraction tracking but
    /// not required by `signal_wired_via` (which routes via group scope).
    Group {
        name:                  Arc<str>,
        contributors:          Vec<NodeId>,
        shared_locality_depth: usize,
    },
    /// A standalone node whose direct `cap/{node_id}/{ns}/{name}` entry
    /// satisfies the filter without going through a group projection.
    Node {
        node_id:               NodeId,
        capability:            Capability,
        shared_locality_depth: usize,
    },
}

impl CapabilityGroupHandle {
    /// Name of the group this handle defines.
    pub fn group(&self) -> &Arc<str> {
        &self.group
    }
}

// ── Comparison and matching ─────────────────────────────────────────────────

/// Total/partial ordering over two `CapValue`s.
///
/// Returns `None` when the variants disagree (e.g. comparing `Text` to
/// `Integer`, or `Integer` to `Float`) or when either value is `Float(NaN)`. All
/// gt/gte/lt/lte constraints in `CapConstraint` treat `None` as a non-match, and
/// `Ne` fails across variants too. A ranking does not use this order directly:
/// it needs a total one (`agent::wiring::cmp_optional_capvalues`).
pub(crate) fn partial_cmp_cap(a: &CapValue, b: &CapValue) -> Option<Ordering> {
    match (a, b) {
        (CapValue::Text(x),    CapValue::Text(y))    => Some(x.as_ref().cmp(y.as_ref())),
        (CapValue::Integer(x), CapValue::Integer(y)) => Some(x.cmp(y)),
        (CapValue::Float(x),   CapValue::Float(y))   => x.partial_cmp(y),
        (CapValue::Bool(x),    CapValue::Bool(y))    => Some(x.cmp(y)),
        (CapValue::Version(x), CapValue::Version(y)) => Some(x.cmp(y)),
        _ => None,
    }
}

impl CapConstraint {
    /// Tests whether `value` satisfies this constraint.
    pub fn matches(&self, value: &CapValue) -> bool {
        match self {
            CapConstraint::Eq(expected)  => value == expected,
            // Type-cross constraints always fail (the type's doc) — `Ne` included (ER14, R7-07): a value of
            // another type is not "different from" the threshold, it is not comparable with it.
            CapConstraint::Ne(expected)  => {
                std::mem::discriminant(value) == std::mem::discriminant(expected) && value != expected
            }
            CapConstraint::Gt(threshold) => matches!(partial_cmp_cap(value, threshold), Some(Ordering::Greater)),
            CapConstraint::Gte(threshold) => matches!(
                partial_cmp_cap(value, threshold),
                Some(Ordering::Greater | Ordering::Equal),
            ),
            CapConstraint::Lt(threshold) => matches!(partial_cmp_cap(value, threshold), Some(Ordering::Less)),
            CapConstraint::Lte(threshold) => matches!(
                partial_cmp_cap(value, threshold),
                Some(Ordering::Less | Ordering::Equal),
            ),
        }
    }
}

impl CapFilter {
    /// True iff `cap` shares the same `(namespace, name)`, every attribute
    /// constraint matches a present attribute value on `cap`, and — when
    /// `self.schema_id` is set — the capability's `schema_id` matches exactly.
    /// Missing attributes or mismatched schema always fail.
    pub fn matches(&self, cap: &Capability) -> bool {
        if self.namespace != cap.namespace || self.name != cap.name {
            return false;
        }
        for (attr, constraint) in &self.attributes {
            let Some(value) = cap.attributes.get(attr) else { return false; };
            if !constraint.matches(value) { return false; }
        }
        if let Some(ref sid) = self.schema_id
            && cap.schema_id.as_deref() != Some(sid.as_ref()) {
                return false;
            }
        true
    }

    /// Like [`matches`](Self::matches) but **ignores** `schema_id`. Used by the resolve path to tell
    /// a *schema-only* mismatch (everything matches except the schema version — WS-F / E2 detection)
    /// apart from an ordinary `(ns, name)` / attribute non-match.
    pub(crate) fn matches_ignoring_schema(&self, cap: &Capability) -> bool {
        if self.namespace != cap.namespace || self.name != cap.name {
            return false;
        }
        for (attr, constraint) in &self.attributes {
            let Some(value) = cap.attributes.get(attr) else { return false; };
            if !constraint.matches(value) { return false; }
        }
        true
    }

    /// Convenience constructor for a name-only filter.
    pub fn new<N: Into<Arc<str>>, S: Into<Arc<str>>>(namespace: N, name: S) -> Self {
        Self {
            namespace:  namespace.into(),
            name:       name.into(),
            attributes: BTreeMap::new(),
            ranking:    None,
            max_age:    None,
            schema_id:  None,
        }
    }

    /// Require that each matched capability was refreshed within `window`, at
    /// every local entry point this filter is passed to (see [`max_age`](Self::max_age)).
    /// Set to 4–6× the `interval` you pass to `advertise_capability`.
    pub fn with_max_age(mut self, window: std::time::Duration) -> Self {
        self.max_age = Some(window);
        self
    }

    /// Builder-style attribute addition.
    pub fn with<A: Into<Arc<str>>>(mut self, attribute: A, constraint: CapConstraint) -> Self {
        self.attributes.insert(attribute.into(), constraint);
        self
    }

    /// Builder-style ranking attachment. Replaces any previously-set ranking.
    pub fn with_ranking<A: Into<Arc<str>>>(mut self, attribute: A, order: RankingOrder) -> Self {
        self.ranking = Some(CapRanking { attribute: attribute.into(), order });
        self
    }

    /// Constrains resolution to capabilities advertising the given `schema_id`.
    ///
    /// Capabilities with no `schema_id` set will not match — the constraint is
    /// strict by design. Use this when you require a specific contract version
    /// and want to avoid silently wiring to an older or incompatible provider.
    pub fn with_schema(mut self, id: impl Into<Arc<str>>) -> Self {
        self.schema_id = Some(id.into());
        self
    }
}

/// `ns/name`, then every constraint a provider must meet to match: each attribute constraint, the `schema_id`, and
/// the `max_age` — e.g. `llm/chat where "context" >= 8000, "model" = "qwen3", schema_id = "chat/v2", max_age = 30s`.
/// Attribute names and text values are quoted, so neither can make the text ambiguous.
/// The ranking orders matches and does not decide one, so it is not shown. ER36 (R12-09): the guardrail report and
/// `PolicyViolation::RequiredCapabilityMissing` named only `ns/name`, so two requirements on one capability read
/// alike and a constraint that held planning was not shown.
impl std::fmt::Display for CapFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.namespace, self.name)?;
        let mut sep = " where ";
        for (attr, c) in &self.attributes {
            let (op, v) = match c {
                CapConstraint::Eq(v)  => ("=", v),
                CapConstraint::Ne(v)  => ("!=", v),
                CapConstraint::Gt(v)  => (">", v),
                CapConstraint::Gte(v) => (">=", v),
                CapConstraint::Lt(v)  => ("<", v),
                CapConstraint::Lte(v) => ("<=", v),
            };
            // Quoted (`{:?}`), so a name holding `, ` or ` where ` cannot make the text read as another filter.
            write!(f, "{sep}{:?} {op} ", attr.as_ref())?;
            match v {
                CapValue::Text(t)    => write!(f, "{:?}", t.as_ref())?,
                CapValue::Integer(i) => write!(f, "{i}")?,
                CapValue::Float(x)   => write!(f, "{x:?}")?,
                CapValue::Bool(b)    => write!(f, "{b}")?,
                CapValue::Version([a, b, c]) => write!(f, "{a}.{b}.{c}")?,
            }
            sep = ", ";
        }
        if let Some(id) = &self.schema_id {
            write!(f, "{sep}schema_id = {:?}", id.as_ref())?;
            sep = ", ";
        }
        if let Some(age) = self.max_age {
            write!(f, "{sep}max_age = {age:?}")?;
        }
        Ok(())
    }
}

/// The capability namespaces a door that writes an advertisement for someone else refuses, with the reason: each is
/// written by the substrate for its own decision. `schedule` (adopter-surface Y2) holds a schedule's candidacy and
/// holding (`mycelium::schedule`): an advertisement written there by anything but the schedule's loop would enter its
/// election as a candidate that runs nothing. `GossipAgent::run_schedule` advertises there through the crate's own
/// path; [`CapabilitiesHandle::advertise_capability`](crate::CapabilitiesHandle::advertise_capability), the gateway's
/// `capability/advertise` and `units/declare`, and the unit-file loader refuse it.
pub fn reserved_capability_namespace(namespace: &str) -> Option<&'static str> {
    (namespace == crate::schedule::CANDIDATE_NS).then_some(
        "`schedule` is reserved: it holds a schedule's candidacy and holding, written only by the schedule's own loop (GossipAgent::run_schedule)",
    )
}

/// Why no door that writes an advertisement for someone else may write `(namespace, name)`: a
/// [reserved namespace](reserved_capability_namespace), or a store's state (`{name}.store`,
/// [`item_ledger::role`](crate::item_ledger::role)). A store's driver alone writes that one: it is what the other nodes of
/// the namespace take as this node's word that it serves, or mirrors, and callers go where it says.
pub fn reserved_capability(namespace: &str, name: &str) -> Option<&'static str> {
    reserved_capability_namespace(namespace).or_else(|| {
        name.ends_with(crate::item_ledger::role::advert::SUFFIX).then_some(
            "a name that ends in `.store` is reserved: it holds the state of a companion's store, written only by the store itself",
        )
    })
}

/// The capability namespaces the substrate gives a meaning (security review SR9): a catalogue line providing a
/// capability in any of them is never installed, whoever signed it — the provisioner refuses it at eligibility
/// (`prov.eligible`, reason `reserved_namespace`, `mycelium_wasm_host::Provisioner`). Each holds the substrate's own
/// promise to every member, so no publisher may speak in it for the node that installs the line:
///
/// - `llm-meta` — a model's metadata ad, its `locality` above all, the serving node's own declaration
///   (`mycelium_reason::serve_model`; post-360 row R);
/// - `schedule` — a schedule's candidacy and holding ([`crate::schedule::CANDIDATE_NS`]);
/// - `prov-shed` — a stem's shed marks (`mycelium_wasm_host::provisioner::SHED_NS`);
/// - `artifact` — the librarian's ad (`mycelium_wasm_host::librarian::LIBRARIAN_NS`);
/// - `locality` — the node's own locality entry, `cap/{node}/locality/self`.
///
/// A later reserved namespace is added here, in one place. The advertise doors keep their own, narrower check
/// ([`reserved_capability`]): the substrate itself advertises in most of these namespaces.
pub const SUBSTRATE_NAMESPACES: &[&str] = &["llm-meta", "schedule", "prov-shed", "artifact", "locality"];

/// Whether `namespace` is one of [`SUBSTRATE_NAMESPACES`], in which no catalogue line may provide a capability.
pub fn is_substrate_namespace(namespace: &str) -> bool {
    SUBSTRATE_NAMESPACES.contains(&namespace)
}

/// Whether an advertised capability is the fleet's plumbing rather than a skill: a provisioning tier
/// (`{ns}/loading`, `{ns}/installable`), a stem's shed mark (`prov-shed/*`), model metadata (`llm-meta/*`), the
/// artifact librarian (`artifact/librarian`), the reason blob cache (`reason/blob-cache`), and a companion's
/// election and role marks (`{ns}/{x}.primary`, `.secondary`, `.candidate`, `.curator` — tuple space, blackboard,
/// wiki — and `{ns}/{x}.store`, the state of a store of the item ledger). Each is a node's promise about its own role, written by its own loop, and serves its own RPC or none.
/// The one list: the A2A agent card leaves these out (`is_infrastructure_capability`), and the wasm host's
/// provisioner refuses a catalogue line providing one ([`is_reserved_for_the_substrate`], SR9 review round 1, M1).
/// A new kind of plumbing capability is added here.
pub fn is_plumbing_capability(namespace: &str, name: &str) -> bool {
    matches!(namespace, "prov-shed" | "llm-meta")
        || matches!(name, "loading" | "installable")
        || (namespace, name) == ("artifact", "librarian")
        || (namespace, name) == ("reason", "blob-cache")
        || [".primary", ".secondary", ".candidate", ".curator", crate::item_ledger::role::advert::SUFFIX].iter().any(|s| name.ends_with(s))
}

/// Whether no catalogue line may provide `(namespace, name)`: its namespace is one the substrate gives a meaning
/// ([`is_substrate_namespace`]) or it names the fleet's plumbing ([`is_plumbing_capability`]). Read by the wasm
/// host's provisioner at eligibility (`prov.eligible`, reason `reserved_namespace`) and by a stem's staging; the
/// advertise doors do not read it, since the substrate advertises these itself.
pub fn is_reserved_for_the_substrate(namespace: &str, name: &str) -> bool {
    is_substrate_namespace(namespace) || is_plumbing_capability(namespace, name)
}

/// Why `(namespace, name)` cannot name a capability or a requirement, or `None` when it can.
///
/// The pair is two segments of `cap/{node}/{ns}/{name}` (and of `req/…` and
/// `gcap/{group}/{ns}/{name}/{node}`): an empty segment or one holding a `/` builds a key no reader
/// parses (`parse_cap_key` refuses it), and `("locality", "self")` *is* the node's own locality entry,
/// `cap/{node}/locality/self`, which holds a `LocalityPath`, not a `Capability` (#613's review,
/// finding 6). Every door that writes one of these keys refuses a pair this names a problem for.
pub fn capability_name_problem(namespace: &str, name: &str) -> Option<&'static str> {
    if namespace.is_empty() || name.is_empty() {
        Some("ns and name must not be empty")
    } else if namespace.contains('/') || name.contains('/') {
        Some("ns and name must contain no '/' (each is one segment of cap/{node}/{ns}/{name})")
    } else if namespace == "locality" && name == "self" {
        Some("locality/self is reserved: cap/{node}/locality/self is the node's own locality entry")
    } else {
        None
    }
}

/// **What a publisher may provide on this node** (SR5, `docs/plans/external-security-review-2026-12-17.md`): a whole
/// namespace (`text`), or one capability in it (`tool/echo`) — a namespace such as `tool` is shared by unrelated tools.
/// The operator's promise about its own node, read at the receiver (`[hosts].publisher_namespaces`, the wasm host's
/// `PublisherBindings`); never a field of a signed catalogue line.
///
/// There is no wildcard: `text` covers every name in `text` and nothing in `text.extra`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NamespacePattern {
    namespace: Arc<str>,
    name:      Option<Arc<str>>,
}

impl NamespacePattern {
    /// Parse `ns` or `ns/name`. Refused, with the reason: an empty segment, a second `/`, white space around or inside
    /// a segment, a `*` (there is no wildcard), and a pair no capability can carry ([`capability_name_problem`]).
    pub fn parse(pattern: &str) -> Result<Self, &'static str> {
        if pattern.contains('*') {
            return Err("a pattern has no wildcard: write the namespace (`ns`, every name in it) or one name (`ns/name`)");
        }
        if pattern.chars().any(char::is_whitespace) {
            return Err("a pattern holds no white space");
        }
        let (namespace, name) = match pattern.split_once('/') {
            Some((ns, name)) => (ns, Some(name)),
            None => (pattern, None),
        };
        if let Some(problem) = capability_name_problem(namespace, name.unwrap_or("_")) {
            return Err(match problem {
                p if p.starts_with("ns and name must contain no '/'") => "a pattern is `ns` or `ns/name`: one '/' at most",
                p => p,
            });
        }
        if is_substrate_namespace(namespace) {
            return Err("no publisher may provide a namespace the substrate gives a meaning (SR9 refuses every line there)");
        }
        Ok(NamespacePattern { namespace: Arc::from(namespace), name: name.map(Arc::from) })
    }

    /// Whether this pattern lets its publisher provide `namespace/name`: the namespace is equal, and so is the name
    /// where the pattern names one.
    pub fn covers(&self, namespace: &str, name: &str) -> bool {
        *self.namespace == *namespace && self.name.as_deref().is_none_or(|n| n == name)
    }

    /// The namespace this pattern names.
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// The one name it names, or `None` for every name in the namespace.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

impl std::fmt::Display for NamespacePattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{}/{name}", self.namespace),
            None => f.write_str(&self.namespace),
        }
    }
}

/// Why `group` cannot name a capability group, or `None` when it can: it is one segment of
/// `cap-group/{group}` and `gcap/{group}/{ns}/{name}/{node}`, so it must be non-empty and hold no `/`.
pub fn capability_group_name_problem(group: &str) -> Option<&'static str> {
    if group.is_empty() {
        Some("a group name must not be empty")
    } else if group.contains('/') {
        Some("a group name must contain no '/' (it is one segment of gcap/{group}/{ns}/{name}/{node})")
    } else {
        None
    }
}

impl Capability {
    /// Convenience constructor without attributes.
    pub fn new<N: Into<Arc<str>>, S: Into<Arc<str>>>(namespace: N, name: S) -> Self {
        Self {
            namespace:          namespace.into(),
            name:               name.into(),
            attributes:         BTreeMap::new(),
            authorized_callers: Vec::new(),
            schema_id:          None,
            input_schema:       None,
            output_schema:      None,
        }
    }

    /// Builder-style attribute addition.
    pub fn with<A: Into<Arc<str>>>(mut self, attribute: A, value: CapValue) -> Self {
        self.attributes.insert(attribute.into(), value);
        self
    }

    /// Restrict resolution to the named callers. Pass an empty slice to clear.
    pub fn with_authorized_callers<S: Into<Arc<str>>>(
        mut self,
        callers: impl IntoIterator<Item = S>,
    ) -> Self {
        self.authorized_callers = callers.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the schema identifier for this capability's invocation contract.
    ///
    /// Peers that declare a requirement with `CapFilter::with_schema(id)` will
    /// only resolve to providers whose `schema_id` matches exactly.
    pub fn with_schema_id(mut self, id: impl Into<Arc<str>>) -> Self {
        self.schema_id = Some(id.into());
        self
    }

    /// Embeds the JSON Schema for this capability's input payload.
    ///
    /// The schema string is gossip-propagated inside the `Capability` struct so
    /// callers can inspect the input contract from `resolve()` results without a
    /// separate KV lookup.
    ///
    /// # Size guidance
    ///
    /// Capability entries are reasserted on every TTL interval (typically 30–60 s)
    /// and gossiped to all peers on each reassertion. Keep inline schemas compact
    /// (≤ 512 bytes is a safe guideline). For larger schemas, publish the full
    /// definition to the schema registry via
    /// [`publish_schema`](crate::SchemaHandle::publish_schema) and embed only a
    /// summary or omit the inline field entirely — callers can retrieve the
    /// authoritative bytes via [`get_schema`](crate::SchemaHandle::get_schema).
    pub fn with_input_schema(mut self, schema: impl Into<Arc<str>>) -> Self {
        self.input_schema = Some(schema.into());
        self
    }

    /// Embeds the JSON Schema for this capability's output payload.
    ///
    /// See [`with_input_schema`](Self::with_input_schema) for size guidance.
    pub fn with_output_schema(mut self, schema: impl Into<Arc<str>>) -> Self {
        self.output_schema = Some(schema.into());
        self
    }
}

/// KV-wire wrapper for `cap/` and `gcap/` entries. Carries the advertiser's
/// intended refresh interval so any reader can apply the 3× evaporation
/// threshold without any global configuration.
///
/// Old-format entries (raw `Capability` bytes from pre-pheromone nodes) decode
/// via the `Capability::decode` fallback with `refresh_interval_ms = 60_000`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapEntry {
    pub capability:          Capability,
    pub refresh_interval_ms: u64,
}

impl CapEntry {
    /// True when the entry was refreshed (per its HLC timestamp) within the
    /// 3× evaporation window: `now_ms − written_ms ≤ 3 × refresh_interval_ms`.
    pub fn is_fresh(&self, hlc_ts: u64, now_ms: u64) -> bool {
        let written_ms = crate::hlc::physical_ms(hlc_ts);
        // Symmetric window: an entry stamped further in the FUTURE than the
        // evaporation window is quarantined as stale too. Without this, a
        // far-future stamp (writer with a broken clock) read as fresh until
        // the wall clock caught up — suspending evaporation, the substrate's
        // failure detector, for the full drift duration (M2 Run-19 finding).
        // A writer whose clock is persistently ahead by more than
        // 3 × refresh_interval quarantines itself — the correct outcome.
        now_ms.saturating_sub(written_ms) <= 3u64.saturating_mul(self.refresh_interval_ms)
            && written_ms.saturating_sub(now_ms) <= 3u64.saturating_mul(self.refresh_interval_ms)
    }
}

/// KV-wire wrapper for `req/` entries. Mirrors `CapEntry`'s pheromone model
/// so stale requirement declarations from crashed nodes age out automatically.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReqEntry {
    pub filter:              CapFilter,
    pub refresh_interval_ms: u64,
}

impl ReqEntry {
    pub fn is_fresh(&self, hlc_ts: u64, now_ms: u64) -> bool {
        let written_ms = crate::hlc::physical_ms(hlc_ts);
        // Symmetric window — see CapEntry::is_fresh for the rationale.
        now_ms.saturating_sub(written_ms) <= 3u64.saturating_mul(self.refresh_interval_ms)
            && written_ms.saturating_sub(now_ms) <= 3u64.saturating_mul(self.refresh_interval_ms)
    }
}

// ── Encode/decode (fixed-int codec) ──────────────────────────────────────────
// Byte-identical to the former bincode encoding (see `mycelium_core::serde_fixint`),
// so KV-stored capability bytes interop across the M11 cutover with no migration.

macro_rules! impl_fixint_codec {
    ($t:ty) => {
        impl $t {
            #[allow(dead_code)] // some types are encoded only from external callers
            pub fn encode(&self) -> Bytes {
                Bytes::from(mycelium_core::serde_fixint::to_vec(self).unwrap_or_default())
            }
            #[allow(dead_code)]
            pub fn decode(bytes: &[u8]) -> Option<Self> {
                mycelium_core::serde_fixint::from_slice(bytes).ok()
            }
        }
    };
}

impl_fixint_codec!(Capability);
impl_fixint_codec!(CapFilter);
impl_fixint_codec!(CapabilityGroupDef);
impl_fixint_codec!(CapEntry);
impl_fixint_codec!(ReqEntry);

#[cfg(test)]
mod tests {
    use super::*;

    /// SR5: a binding pattern is a namespace or one `ns/name`; it covers exactly that, and a malformed one is refused
    /// with its reason.
    #[test]
    fn a_namespace_pattern_covers_its_namespace_or_its_one_name_and_a_malformed_one_is_refused() {
        let ns = NamespacePattern::parse("text").unwrap();
        assert!(ns.covers("text", "echo") && ns.covers("text", "upper"));
        assert!(!ns.covers("text.extra", "echo") && !ns.covers("tool", "text"), "no prefix match");
        assert_eq!((ns.namespace(), ns.name(), ns.to_string()), ("text", None, "text".to_string()));
        let one = NamespacePattern::parse("tool/echo").unwrap();
        assert!(one.covers("tool", "echo") && !one.covers("tool", "grep") && !one.covers("text", "echo"));
        assert_eq!(one.to_string(), "tool/echo");
        for (bad, why) in [
            ("", "must not be empty"), ("tool/", "must not be empty"), ("/echo", "must not be empty"),
            ("a/b/c", "one '/' at most"), ("tool/*", "no wildcard"), ("*", "no wildcard"), (" text", "white space"),
            ("schedule", "substrate"), ("locality/self", "reserved"),
        ] {
            let e = NamespacePattern::parse(bad).expect_err(bad);
            assert!(e.contains(why), "{bad:?}: {e}");
        }
    }

    /// SR9: the substrate namespaces this crate names by constant are in the one list (the wasm host's `prov-shed` and
    /// `artifact` are checked there), and the list is exactly the five decided — a namespace leaves it in the open.
    #[test]
    fn the_substrate_namespaces_are_the_decided_five() {
        assert_eq!(SUBSTRATE_NAMESPACES, ["llm-meta", "schedule", "prov-shed", "artifact", "locality"]);
        assert!(is_substrate_namespace(crate::schedule::CANDIDATE_NS));
        assert!(is_substrate_namespace("locality"), "cap/{{node}}/locality/self");
        assert!(!is_substrate_namespace("llm") && !is_substrate_namespace("text"));
        // Review round 1, M1: the plumbing marks, and the union the provisioner reads.
        for (ns, name) in [("tuple", "orders.primary"), ("blackboard", "x.secondary"), ("wiki", "w.curator"), ("x", "y.candidate"), ("tuple", "orders.store"),
                           ("text", "loading"), ("data", "installable"), ("artifact", "librarian"), ("reason", "blob-cache")] {
            assert!(is_plumbing_capability(ns, name) && is_reserved_for_the_substrate(ns, name), "{ns}/{name}");
        }
        assert!(reserved_capability("tuple", "orders.store").is_some() && reserved_capability("schedule", "x").is_some());
        assert!(reserved_capability("tuple", "store").is_none() && reserved_capability("tuple", "orders.primary").is_none());
        assert!(is_reserved_for_the_substrate("schedule", "nightly") && !is_plumbing_capability("schedule", "nightly"));
        assert!(!is_reserved_for_the_substrate("text", "echo") && !is_reserved_for_the_substrate("reason", "plan"));
    }

    /// ER36 (R12-09): a filter shows every constraint a provider must meet — each attribute, the `schema_id`, the
    /// `max_age` — and not its ranking, which decides no match.
    #[test]
    fn a_filter_displays_every_constraint_it_matches_on() {
        assert_eq!(CapFilter::new("llm", "chat").to_string(), "llm/chat");
        let f = CapFilter::new("llm", "chat")
            .with("model", CapConstraint::Eq(CapValue::Text("qwen3".into())))
            .with("context", CapConstraint::Gte(CapValue::Integer(8000)))
            .with("temp", CapConstraint::Lt(CapValue::Float(1.0)))
            .with("gpu", CapConstraint::Ne(CapValue::Bool(false)))
            .with("api", CapConstraint::Gt(CapValue::Version([1, 2, 3])))
            .with_ranking("latency", RankingOrder::Ascending)
            .with_schema("chat/v2")
            .with_max_age(std::time::Duration::from_secs(30));
        assert_eq!(
            f.to_string(),
            "llm/chat where \"api\" > 1.2.3, \"context\" >= 8000, \"gpu\" != false, \"model\" = \"qwen3\", \
             \"temp\" < 1.0, schema_id = \"chat/v2\", max_age = 30s",
        );
    }

    /// ER36 review: **an attribute name cannot make the text ambiguous.** A name holding `, ` and ` where ` is quoted,
    /// so one filter with such a name reads apart from two attributes. Seen failing first: unquoted, the first filter
    /// read `ns/n where a = 1, b where c = 2`, which also reads as attributes `a` and `b where c`.
    #[test]
    fn an_attribute_name_is_quoted_in_a_filters_text() {
        let tricky = CapFilter::new("ns", "n").with("a = 1, b where c", CapConstraint::Eq(CapValue::Integer(2)));
        let plain = CapFilter::new("ns", "n")
            .with("a", CapConstraint::Eq(CapValue::Integer(1)))
            .with("b where c", CapConstraint::Eq(CapValue::Integer(2)));
        assert_eq!(tricky.to_string(), "ns/n where \"a = 1, b where c\" = 2");
        assert_ne!(tricky.to_string(), plain.to_string());
    }

    /// Regression gate for the M2 Run-19 HLC-drift finding (canary:
    /// `hlc::tests::observe_bounds_remote_clock_drift`). Freshness is a
    /// SYMMETRIC window: an entry stamped further in the future than the
    /// 3× evaporation window is quarantined as stale, so a writer with a
    /// broken (far-ahead) clock cannot suspend evaporation — the substrate's
    /// failure detector, including tuple-space secondary promotion — for the
    /// drift duration. Lives here, not in hlc.rs: Layer I must not reference
    /// the capability layer (enforced by
    /// `layer1_modules_do_not_reference_higher_layers`).
    #[test]
    fn future_stamped_entry_is_quarantined_not_fresh() {
        let cap = CapEntry {
            capability:          Capability::new("ns", "skill"),
            refresh_interval_ms: 1, // evaporates 3 ms after writing
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let week = 7 * 24 * 3600 * 1000;
        let week_ahead_stamp = crate::hlc::pack(now + week, 0);
        assert!(
            !cap.is_fresh(week_ahead_stamp, now),
            "a far-future stamp must be quarantined immediately, not fresh \
             until the wall clock catches up"
        );
        // Sanity both ways: stamps within the window stay fresh…
        let fresh_stamp = crate::hlc::pack(now, 0);
        assert!(cap.is_fresh(fresh_stamp, now + 2));
        // …and ordinary aging still applies.
        assert!(!cap.is_fresh(fresh_stamp, now + 4));
    }

    fn iv(n: i64) -> CapValue { CapValue::Integer(n) }
    fn fv(n: f64) -> CapValue { CapValue::Float(n) }
    fn tv(s: &str) -> CapValue { CapValue::Text(Arc::from(s)) }

    #[test]
    fn partial_cmp_typed_pairs() {
        assert_eq!(partial_cmp_cap(&iv(1), &iv(2)), Some(Ordering::Less));
        assert_eq!(partial_cmp_cap(&iv(2), &iv(2)), Some(Ordering::Equal));
        assert_eq!(partial_cmp_cap(&fv(1.0), &fv(2.0)), Some(Ordering::Less));
        assert_eq!(partial_cmp_cap(&tv("a"), &tv("b")), Some(Ordering::Less));
        assert_eq!(partial_cmp_cap(&CapValue::Bool(false), &CapValue::Bool(true)), Some(Ordering::Less));
        assert_eq!(partial_cmp_cap(&CapValue::Version([1,2,3]), &CapValue::Version([1,2,4])), Some(Ordering::Less));
    }

    #[test]
    fn partial_cmp_mismatched_types_is_none() {
        assert!(partial_cmp_cap(&iv(1), &tv("1")).is_none());
        assert!(partial_cmp_cap(&fv(f64::NAN), &fv(0.0)).is_none());
    }

    #[test]
    fn constraint_matches_eq_ne() {
        assert!(CapConstraint::Eq(iv(5)).matches(&iv(5)));
        assert!(!CapConstraint::Eq(iv(5)).matches(&iv(6)));
        assert!(CapConstraint::Ne(iv(5)).matches(&iv(6)));
        assert!(!CapConstraint::Ne(iv(5)).matches(&iv(5)));
    }

    #[test]
    fn constraint_matches_ordering() {
        assert!(CapConstraint::Gt(iv(5)).matches(&iv(6)));
        assert!(!CapConstraint::Gt(iv(5)).matches(&iv(5)));
        assert!(CapConstraint::Gte(iv(5)).matches(&iv(5)));
        assert!(CapConstraint::Lt(iv(5)).matches(&iv(4)));
        assert!(CapConstraint::Lte(iv(5)).matches(&iv(5)));
    }

    #[test]
    fn constraint_type_mismatch_fails_ordering() {
        assert!(!CapConstraint::Gt(iv(5)).matches(&tv("6")));
    }

    #[test]
    fn a_ne_across_types_fails_like_every_type_cross_constraint() {
        // R7-07: "type-cross constraints always fail" — `Ne` matched any value of another type.
        assert!(!CapConstraint::Ne(iv(5)).matches(&tv("x")));
        assert!(!CapConstraint::Ne(tv("eu")).matches(&iv(1)));
        assert!(!CapConstraint::Ne(iv(7)).matches(&fv(7.5)));
        assert!(!CapConstraint::Ne(CapValue::Bool(true)).matches(&CapValue::Version([1, 0, 0])));
        // Within one type it is the negation of `Eq`.
        assert!(CapConstraint::Ne(tv("eu")).matches(&tv("us")));
        assert!(!CapConstraint::Ne(tv("eu")).matches(&tv("eu")));
        // A filter through the public door.
        let cap = Capability::new("a", "b").with("region", tv("eu"));
        assert!(!CapFilter::new("a", "b").with("region", CapConstraint::Ne(iv(3))).matches(&cap));
    }

    #[test]
    fn filter_matches_capability() {
        let cap = Capability::new("compute", "gpu")
            .with("vram_gb", iv(24))
            .with("model",   tv("L40S"));
        let filter = CapFilter::new("compute", "gpu")
            .with("vram_gb", CapConstraint::Gte(iv(16)));
        assert!(filter.matches(&cap));
        let nope = CapFilter::new("compute", "gpu")
            .with("vram_gb", CapConstraint::Gte(iv(32)));
        assert!(!nope.matches(&cap));
        let wrong_name = CapFilter::new("compute", "tpu");
        assert!(!wrong_name.matches(&cap));
    }

    #[test]
    fn filter_missing_attribute_fails() {
        let cap = Capability::new("compute", "gpu");
        let filter = CapFilter::new("compute", "gpu")
            .with("vram_gb", CapConstraint::Gte(iv(16)));
        assert!(!filter.matches(&cap));
    }

    #[test]
    fn encode_decode_roundtrip() {
        let cap = Capability::new("ai", "agent")
            .with("model", tv("llama-3-70b"))
            .with("vram_gb", iv(80))
            .with("alive", CapValue::Bool(true));
        let bytes = cap.encode();
        let decoded = Capability::decode(&bytes).expect("decode");
        assert_eq!(cap, decoded);

        let filter = CapFilter::new("ai", "agent")
            .with("vram_gb", CapConstraint::Gte(iv(40)));
        let bytes = filter.encode();
        let decoded = CapFilter::decode(&bytes).expect("decode");
        assert_eq!(filter, decoded);

        let def = CapabilityGroupDef {
            filter:          filter.clone(),
            topology_policy: None,
            provides:        Vec::new(),
            requires:        Vec::new(),
        };
        let bytes = def.encode();
        let decoded = CapabilityGroupDef::decode(&bytes).expect("decode");
        assert_eq!(def, decoded);
    }

    #[test]
    fn cap_entry_encode_decode() {
        let cap   = Capability::new("compute", "gpu").with("vram_gb", iv(80));
        let entry = CapEntry { capability: cap.clone(), refresh_interval_ms: 5_000 };
        let bytes   = entry.encode();
        let decoded = CapEntry::decode(&bytes).expect("decode");
        assert_eq!(decoded.capability, cap);
        assert_eq!(decoded.refresh_interval_ms, 5_000);
    }

    #[test]
    fn cap_entry_freshness() {
        use crate::hlc::Hlc;
        let entry = CapEntry { capability: Capability::new("ai", "llm"), refresh_interval_ms: 1_000 };
        let hlc        = Hlc::new();
        let ts         = hlc.tick();
        let written_ms = crate::hlc::physical_ms(ts);
        assert!( entry.is_fresh(ts, written_ms + 2_500)); // 2.5 s < 3×1 s = 3 s
        assert!(!entry.is_fresh(ts, written_ms + 4_000)); // 4.0 s > 3 s
    }

    #[test]
    fn regression_is_fresh_saturates_on_huge_refresh_interval() {
        // A gossiped `CapEntry`/`ReqEntry` carrying `refresh_interval_ms == u64::MAX` (peer-supplied,
        // unvalidated on ingest) must NOT panic (debug/CI overflow-checks) or wrap (release) in the
        // `3 × interval` window computation — the pass-2 SWIM-overflow family, here on the freshness
        // path (audit 2026-07-15 pass 3). `saturating_mul` makes it a large but well-defined window.
        let ts = crate::hlc::pack(1_000, 0);
        let cap = CapEntry { capability: Capability::new("ai", "llm"), refresh_interval_ms: u64::MAX };
        assert!(cap.is_fresh(ts, 2_000));    // must not panic
        assert!(cap.is_fresh(ts, u64::MAX)); // extreme `now` — still no panic/wrap
        let req = ReqEntry { filter: CapFilter::new("ai", "llm"), refresh_interval_ms: u64::MAX };
        assert!(req.is_fresh(ts, 2_000));
    }

    // ── Input-fuzz gate (audit 2026-07-15): the peer-supplied-arithmetic family, deterministically.
    // refresh_interval_ms / hlc_ts / now all arrive inside a gossiped CapEntry/ReqEntry, so is_fresh
    // must never panic on ANY of them (the `3 × interval` overflow was one instance). Runs under
    // overflow-checks, so an unguarded `*`/`+` on a peer field fails it — the CI guard the individual
    // regression generalises.
    proptest::proptest! {
        #[test]
        fn fuzz_is_fresh_never_panics(
            interval in proptest::prelude::any::<u64>(),
            hlc_ts   in proptest::prelude::any::<u64>(),
            now      in proptest::prelude::any::<u64>(),
        ) {
            let cap = CapEntry { capability: Capability::new("a", "b"), refresh_interval_ms: interval };
            let _ = cap.is_fresh(hlc_ts, now);
            let req = ReqEntry { filter: CapFilter::new("a", "b"), refresh_interval_ms: interval };
            let _ = req.is_fresh(hlc_ts, now);
        }

        // Decode→process: arbitrary bytes that happen to decode as a CapEntry must not panic when the
        // decoded value is then USED (is_fresh) — the gap the decode-only fuzz targets miss (the
        // decoder can be safe while the downstream value-processing overflows).
        #[test]
        fn fuzz_decoded_cap_entry_is_fresh_never_panics(
            bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..256),
        ) {
            if let Some(entry) = CapEntry::decode(&bytes) {
                let _ = entry.is_fresh(0, u64::MAX);
                let _ = entry.is_fresh(u64::MAX, 0);
            }
        }
    }

    #[test]
    fn req_entry_freshness() {
        use crate::hlc::Hlc;
        let entry = ReqEntry { filter: CapFilter::new("ai", "llm"), refresh_interval_ms: 500 };
        let hlc        = Hlc::new();
        let ts         = hlc.tick();
        let written_ms = crate::hlc::physical_ms(ts);
        assert!( entry.is_fresh(ts, written_ms + 1_400)); // 1.4 s < 3×0.5 s = 1.5 s
        assert!(!entry.is_fresh(ts, written_ms + 1_600)); // 1.6 s > 1.5 s
    }

    #[test]
    fn capability_group_def_with_provides_roundtrip() {
        let filter = CapFilter::new("compute", "gpu");
        let def = CapabilityGroupDef {
            filter,
            topology_policy: None,
            provides: vec![
                Capability::new("storage", "durable")
                    .with("replication", CapValue::Integer(3)),
            ],
            requires: vec![
                CapFilter::new("logging", "sink"),
            ],
        };
        let bytes = def.encode();
        let decoded = CapabilityGroupDef::decode(&bytes).expect("decode");
        assert_eq!(def, decoded);
    }

    #[test]
    fn schema_id_filter_matching() {
        let cap_v2 = Capability::new("compute", "gpu")
            .with_schema_id("acme-ml/v2")
            .with_input_schema(r#"{"type":"object"}"#)
            .with_output_schema(r#"{"type":"string"}"#);
        let cap_v1 = Capability::new("compute", "gpu")
            .with_schema_id("acme-ml/v1");
        let cap_none = Capability::new("compute", "gpu");

        let filter_v2   = CapFilter::new("compute", "gpu").with_schema("acme-ml/v2");
        let filter_any  = CapFilter::new("compute", "gpu");

        // Strict match: filter_v2 accepts only v2.
        assert!( filter_v2.matches(&cap_v2));
        assert!(!filter_v2.matches(&cap_v1));
        assert!(!filter_v2.matches(&cap_none)); // no schema_id = does not satisfy versioned filter

        // Unversioned filter accepts all.
        assert!(filter_any.matches(&cap_v2));
        assert!(filter_any.matches(&cap_v1));
        assert!(filter_any.matches(&cap_none));

        // Schema fields survive encode/decode.
        let bytes   = cap_v2.encode();
        let decoded = Capability::decode(&bytes).expect("decode");
        assert_eq!(decoded.schema_id.as_deref(), Some("acme-ml/v2"));
        assert_eq!(decoded.input_schema.as_deref(), Some(r#"{"type":"object"}"#));
        assert_eq!(decoded.output_schema.as_deref(), Some(r#"{"type":"string"}"#));

        // CapFilter schema_id survives encode/decode.
        let bytes   = filter_v2.encode();
        let decoded = CapFilter::decode(&bytes).expect("decode");
        assert_eq!(decoded.schema_id.as_deref(), Some("acme-ml/v2"));
    }
}

/// **The capability-authorization authorities a node takes `sys/capauthz/` policies from** (ER35 PR B; the same shape
/// as [`crate::membership::MembershipAuthorities`]). A policy is the operator's promise, so a reader checks it against
/// an authority it was configured to trust — never against whoever wrote it: only a policy signed by one of these
/// issuers, verifying through configured keys as `Authenticity::Current`, is applied beyond `resolve`. With none
/// configured every policy applies at `resolve` / `resolve_for_caller` only. Set with
/// `GossipAgent::with_capauthz_authorities`. Under `compliance`, where capauthz is.
#[cfg(feature = "compliance")]
#[derive(Clone, Debug)]
pub struct CapAuthzAuthorities {
    authorities: std::collections::BTreeSet<crate::knowledge::IssuerId>,
    external:    crate::knowledge::issuer::SharedExternalIssuers,
}

#[cfg(feature = "compliance")]
impl CapAuthzAuthorities {
    /// Take policies from `authorities`, verified through `external` (their configured keys). `external` may be shared
    /// with the node's other holders; a client principal's key in it is never read here — an authority is configured,
    /// never a client.
    pub fn new(
        authorities: impl IntoIterator<Item = crate::knowledge::IssuerId>,
        external: impl Into<crate::knowledge::issuer::SharedExternalIssuers>,
    ) -> Self {
        Self { authorities: authorities.into_iter().collect(), external: external.into() }
    }

    /// Is `issuer` one of these authorities?
    pub fn contains(&self, issuer: &crate::knowledge::IssuerId) -> bool {
        self.authorities.contains(issuer)
    }

    /// Does `signature` over `bytes` verify as a current signature of `issuer`, one of these authorities, through
    /// configured keys only (`verify_signed_by`: an external issuer's configured key, or a `member:` issuer's current
    /// member key)?
    pub fn verify(
        &self,
        issuer: &crate::knowledge::IssuerId,
        bytes: &[u8],
        signature: &[u8],
        members: &impl crate::knowledge::issuer::MemberKeySource,
    ) -> bool {
        if !self.authorities.contains(issuer) {
            return false;
        }
        // A snapshot, so no other lock is taken under this one.
        let external = self.external.read().clone();
        matches!(
            crate::knowledge::issuer::verify_signed_by(issuer, bytes, signature, members, &external),
            crate::knowledge::issuer::Authenticity::Current { .. }
        )
    }
}
