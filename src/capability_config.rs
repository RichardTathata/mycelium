//! Declarative local capability configuration.
//!
//! A node declares what external services it hosts and what mesh capabilities
//! to advertise when those services respond to health probes. The probe-and-
//! advertise lifecycle is started by calling [`run_capability_probes`].
//!
//! ## Separation of concerns
//!
//! [`GossipConfig`](crate::GossipConfig) owns *how* this node connects to the
//! mesh (ports, peers, TTL).  [`NodeCapabilityConfig`] owns *what* this node
//! offers — which external services are co-located and what capability shape
//! to advertise when they are healthy.
//!
//! ## TOML format
//!
//! ```toml
//! # One [[capability]] block per advertised capability.
//! # Multiple blocks with the same ns/name are valid (e.g. several installable models).
//!
//! [[capability]]
//! ns                 = "llm"
//! name               = "inference"
//! probe_url          = "http://localhost:11434/api/tags"
//! probe_timeout_secs = 3
//! ttl_secs           = 30
//!
//!   [capability.attrs]
//!   model    = "llama3.2"
//!   context  = 8192
//!   backend  = "ollama"
//!   endpoint = "http://localhost:11434/v1"
//!
//! [[capability]]
//! ns       = "data"
//! name     = "realtime"
//! ttl_secs = 60
//!   # no probe_url → always-alive
//! ```
//!
//! `probe_url` is optional. When absent the capability is treated as
//! always-alive — useful for in-process capabilities (MCP tool handlers,
//! compute functions) that don't have a separate health endpoint.
//!
//! ## The unit file (design-time tooling, W1 / L1 / R1)
//!
//! The same file can carry everything a deployable **unit** declares — what it *requires*, the
//! *groups* it defines, the *lanes* it feeds or drains, the *authority* it expects, what it
//! *hosts*, and the *presence* it keeps — beside the capabilities above. Every section is optional
//! and every existing `[[capability]]`-only file loads unchanged. The plan that argues the format
//! is `docs/plans/design-time-tooling.md` §3; this is that format, and the loader is its only parser.
//!
//! ```toml
//! principal = "planner"                  # the principal this unit presents; the join key (D9)
//!
//! [[requirement]]                        # declare_requirement, in a file
//! ns   = "llm"
//! name = "inference"
//! schema_id = "llm.inference.v2"         # exact match, as CapFilter::schema_id
//!   [requirement.attrs]
//!   model   = "llama3.2"                 # a bare value is Eq
//!   context = { gte = 8192 }             # gt | gte | lt | lte | ne | eq
//!   engine  = { version = "2.1.0" }      # a Version value, anywhere a value goes
//!   [requirement.ranking]
//!   attribute = "context"
//!   order = "descending"
//!
//! [[group]]                              # define_capability_group, in a file
//! name = "routers"
//!   [group.filter]
//!   ns   = "plan"
//!   name = "route"
//!   [[group.provides]]
//!   ns   = "plan"
//!   name = "routing"
//!   [[group.requires]]
//!   ns   = "data"
//!   name = "realtime"
//!
//! [[lane]]                               # a tuple-space stage this unit touches
//! name = "stage-b"
//! role = "consumes"                      # produces | consumes
//!
//! [[mandate]]                            # the authority vocabulary this unit expects
//! holder = "planner"
//! scope  = "routers"
//! operations = ["plan.route", "plan.reroute"]
//!
//! [[rule]]                               # reference-evaluator rules, the same fields as Rule
//! actor     = "planner"
//! operation = "plan.route"
//! resource  = "*"
//! requires_mandate = "routers"
//!
//! [hosts]                                # this unit runs a provisioner (D15)
//! kinds = ["wasm-component", "blob"]
//! install_budget_bytes = 8589934592
//! headroom = 0.8
//! # a stem refuses anything but ed25519:<64 hex>; this key is the public half of the test seed 42…42
//! trusted_publishers  = ["ed25519:2152f8d19b791d24453242e15f2eab6cb7cffa7b6a5ed30097960e069881db12"]
//! operator_publishers = ["ed25519:2152f8d19b791d24453242e15f2eab6cb7cffa7b6a5ed30097960e069881db12"]
//! fuel_per_call = 50000000               # every trusted key not in operator_publishers is an agent: metered (D19)
//! placement_root = "/var/lib/mycelium/artifacts"
//!   [hosts.publisher_namespaces]         # what each trusted key may provide here (SR5): a namespace or ns/name
//!   "ed25519:2152f8d19b791d24453242e15f2eab6cb7cffa7b6a5ed30097960e069881db12" = ["llm", "route", "tool/echo"]
//!
//! [[activation]]                         # a placed blob, handed to the local runtime (X2)
//! ns   = "llm"
//! name = "storyteller-deploy"
//! command = ["ollama", "create", "storyteller", "-f", "{rendered}"]
//! probe   = ["ollama", "show", "storyteller"]
//! resolve_artifact_refs = true           # `FROM artifact:<hex>` → the placed path
//!   [activation.confine]                 # run it confined, or refuse it — never unconfined (row M)
//!   connect = ["localhost:11434"]        # TCP only to the local runtime; no other network
//!
//! [[serve]]                              # a routable skill while a local install is live (X2)
//! name     = "storyteller"               # ns defaults to "llm"
//! endpoint = "http://localhost:11434/v1"
//! model    = "storyteller"
//!   [serve.while_live]
//!   ns   = "llm"
//!   name = "storyteller-deploy"
//!
//! [[presence]]                           # keep 2–4 route optimizers alive fleet-wide (D17)
//! ns   = "route"
//! name = "optimize"
//! min_providers = 2
//! max_providers = 4
//!
//! [[schedule]]                           # declared recurring work: one holder runs each slot (Y2, D15)
//! id          = "ledger-close"           # one key segment; the run's idempotency key is sched/{id}/{slot}
//! period_secs = 3600                     # 1..=604800; slots start at the Unix epoch plus the phase
//! phase_secs  = 300                      # 0..period_secs
//! on_missed   = "run_once"               # skip | run_late | run_once — what the holder does about a gap
//!   [schedule.holders]                   # the band: hosts advertising this hold it, one at a time
//!   ns   = "ledger"
//!   name = "closer"
//! ```
//!
//! Every field, with its type and default, is in `docs/reference/unit-file.md`.
//!
//! What the loader **does**: parse, then [`NodeCapabilityConfig::validate`]. Each of these is
//! refused **by name**: an empty `principal`; an unknown constraint operator, or a constraint table
//! naming more than one; a `Version` that does not parse; a ranking with an unknown order; a group,
//! lane or rule with an empty name or field; a mandate with an empty holder or scope, or one that
//! enumerates nothing; a presence floor of zero or a ceiling below it; a `[hosts]` table naming an
//! unknown kind, a headroom outside `(0, 1]`, a `fuel_per_call`, `operator_fuel_per_call` or
//! `call_deadline_ms` or `install_deadline_secs` of `0`, a `memory_limit_bytes` of `0` or above 4 GiB,
//! a key in `trusted_publishers`, `operator_publishers`, `trusted_reviewers` or `publisher_namespaces` that is not
//! `ed25519:<64 hex>` (#1086), or `operator_publishers` that are not all in `trusted_publishers` (compared as keys), or a
//! `publisher_namespaces` key that is not in
//! `trusted_publishers` (compared as keys), bound twice or bound to nothing, or a malformed pattern; an `[[activation]]` with an
//! empty `command`, `timeout_secs = 0`, a placeholder outside `{path} {dir} {artifact} {ns} {name}
//! {rendered}`, `{rendered}` without `resolve_artifact_refs = true`, or in a unit whose `[hosts]`
//! does not name the `blob` kind; an `[activation.confine]` with an unknown key or backend, a path that
//! is relative, `..`-bearing or starts with a placeholder other than `{dir}`/`{path}`, or a `connect`
//! entry that is not `localhost:<port>` / `*:<port>`; an `[activation.confine.egress]` with an unknown key, a `hosts`
//! entry that is not one `https://host[:port]` / `http://host[:port]` (a path, userinfo or wildcard) or is listed twice,
//! or a `credentials` entry that is not a binding name; an `[activation.confine] env` entry that is not a variable
//! name or names a proxy variable or `NO_PROXY`; two `[[activation]]`s for one `ns/name`; and a `[[serve]]` with an empty `endpoint` or `model`, or whose
//! `while_live` names the skill itself.
//!
//! Who reads the file at runtime: a stem (`mycelium-stem --units <file>`, a binary of
//! `mycelium-wasm-host` built with feature `stem`) declares every section at startup. An SDK agent
//! declares the non-hosting sections through `POST /gateway/units/declare`, which refuses
//! `[hosts]`, `[[presence]]`, `[[activation]]`, `[[serve]]` and `[[schedule]]` and reports lanes, mandates and
//! rules as not enforced. A `[[schedule]]` runs while something supplies its work: the embedding application, with
//! [`GossipAgent::run_schedule`](crate::GossipAgent::run_schedule) (`mycelium::schedule`), or an SDK agent through the
//! gateway's run stream (`GET /gateway/schedules/run`, adopter-surface Y12); a stem refuses one. The `mycelium` node binary does not read the file; an application drives the
//! `[[capability]]` probe loop itself with [`run_capability_probes`]. `mycelium wire-check` reads
//! every section except `[[activation]]`, and counts a `[[serve]]` skill as an offer.

use crate::error::GossipError;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
};
use crate::{CapConstraint, CapFilter, CapRanking, CapValue, RankingOrder};
#[cfg(feature = "gateway")]
use crate::{Capability, CapabilityReg, GossipAgent};
#[cfg(feature = "gateway")]
use std::{
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::Duration,
};

// ── Config types ──────────────────────────────────────────────────────────────

/// Top-level node capability configuration.
///
/// Load with [`NodeCapabilityConfig::load_from_file`], then drive the probe
/// loop with [`run_capability_probes`].
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `NodeCapabilityConfig::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Default, Clone, Deserialize)]
// Review follow-up 3 (#636): an unknown top-level key or section is refused by name — a misspelt
// `[activations.confine]` after an `[[activation]]` would otherwise be dropped and the activation run
// unconfined; a misspelt `[[capabilty]]` would declare nothing.
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct NodeCapabilityConfig {
    /// The issuer-qualified principal this unit presents at a gateway — the one key a runtime
    /// observation also carries, and so the join between a declaration and what the fleet later
    /// reports (plan D9). Not an address.
    #[serde(default)]
    pub principal:    Option<String>,
    /// The runtime an SDK agent will load this unit with (adopter-surface X8): `python`, `typescript`,
    /// `strands` or `langgraph` — a row of the adapter contract (`adapter_contract::ADAPTERS`), so `wire-check`
    /// can say which properties this unit's runtime carries. Absent, the unit is native: a Rust embedding. Not an
    /// instruction to any node; a declaration of what will run the unit.
    #[serde(default)]
    pub runtime:      Option<String>,
    /// All capability probe entries declared for this node. An unknown key is refused here, in the unit file, and
    /// not by [`CapabilityProbeEntry`] itself: a mesh manifest's `manifest/current` KV record reads that struct too,
    /// and a key a newer writer adds must not make an older reader drop it (ER37's follow-up).
    #[serde(default, rename = "capability", deserialize_with = "strict_capabilities")]
    pub capabilities: Vec<CapabilityProbeEntry>,
    /// What this unit requires — each a [`CapFilter`] once converted.
    #[serde(default, rename = "requirement")]
    pub requirements: Vec<FilterDecl>,
    /// The capability groups this unit defines.
    #[serde(default, rename = "group")]
    pub groups:       Vec<GroupDecl>,
    /// The tuple-space lanes this unit feeds or drains, by name.
    #[serde(default, rename = "lane")]
    pub lanes:        Vec<LaneDecl>,
    /// The mandates this unit expects to hold or be checked against.
    #[serde(default, rename = "mandate")]
    pub mandates:     Vec<MandateDecl>,
    /// The reference-evaluator rules this unit expects to be admitted by.
    #[serde(default, rename = "rule")]
    pub rules:        Vec<RuleDecl>,
    /// What this unit can host — present only for a unit that runs a provisioner (D15).
    #[serde(default)]
    pub hosts:        Option<HostsDecl>,
    /// Presence policies this unit publishes — keep N..M providers alive (D17).
    #[serde(default, rename = "presence")]
    pub presence:     Vec<PresenceDecl>,
    /// How a placed blob is handed to the node-local runtime, per capability (X2): the command
    /// run after placement and the probe that gates the capability. A stem only — the offline
    /// check does not read it.
    #[serde(default, rename = "activation")]
    pub activations:  Vec<ActivationDecl>,
    /// Routable model skills this unit serves while a local install is live (X2): the declared
    /// form of `mycelium-reason`'s `serve_model` bridge. A stem only, built with `llm`.
    #[serde(default, rename = "serve")]
    pub serves:       Vec<ServeDecl>,
    /// Declared recurring work (adopter-surface Y2, D15): one holder per schedule among the hosts its
    /// `holders` filter matches, a missed run a decision. Run by the application
    /// ([`GossipAgent::run_schedule`](crate::GossipAgent::run_schedule)); `wire-check` reads it.
    #[serde(default, rename = "schedule")]
    pub schedules:    Vec<ScheduleDecl>,
}

/// A `[[schedule]]` — declared recurring work (adopter-surface Y2, D15). Not a scheduler: a band of **one
/// holder** per schedule, selected by rendezvous among the live hosts that run it and match `holders`, its
/// holding advertised as a capability that evaporates when the holder stops re-asserting it (the lease). The
/// slot due at `now` is `(now − phase) / period`, counted from the Unix epoch; its run's idempotency key is
/// `sched/{id}/{slot}`, so two holders on two sides of a partition produce one effect at a destination that
/// deduplicates (X5). What the holder does about slots no one ran is [`on_missed`](Self::on_missed).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ScheduleDecl::new(id, period_secs, holders)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ScheduleDecl {
    /// The schedule's name — one key segment, unique in the file.
    pub id: String,
    /// The period, in seconds: `1..=` [`MAX_SCHEDULE_PERIOD_SECS`].
    pub period_secs: u64,
    /// Where in the period a slot starts, in seconds: `0..period_secs`. Default 0.
    #[serde(default)]
    pub phase_secs: u64,
    /// What the holder does about slots between the last run and the one due now. Default `skip`.
    #[serde(default)]
    pub on_missed: MissedRunPolicy,
    /// The holder band: the hosts that advertise a capability this filter matches may hold the schedule.
    pub holders: FilterDecl,
}

impl ScheduleDecl {
    /// What a unit file naming only the required keys parses to: phase 0, a missed run skipped.
    pub fn new(id: impl Into<String>, period_secs: u64, holders: FilterDecl) -> Self {
        Self { id: id.into(), period_secs, phase_secs: 0, on_missed: MissedRunPolicy::default(), holders }
    }
}

/// What a schedule's holder does about **missed runs** — slots after the last run the fleet recorded and before
/// the one due now (a holder that was down, a handover, a paused process). Each is a typed outcome of the
/// `sched.missed` decision, recorded with its reason.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedRunPolicy {
    /// Run nothing for the gap; the slot due now runs. Outcome `no_action`, reason `skipped`.
    #[default]
    Skip,
    /// Run each missed slot now, oldest first, each under its own key — at most
    /// [`MAX_CATCH_UP`](crate::schedule::MAX_CATCH_UP); older ones are skipped and counted. Outcome `action`,
    /// reason `ran_late` (or `ran_late_capped`).
    RunLate,
    /// Run once for the whole gap, under the key of its newest slot, the run saying which slots it stands for.
    /// Outcome `action`, reason `ran_once`.
    RunOnce,
}

/// The longest period a `[[schedule]]` may declare: a week. A longer cycle is a calendar, which this is not.
pub const MAX_SCHEDULE_PERIOD_SECS: u64 = 7 * 86_400;

/// A `[[serve]]` — register the prompt skill `{ns}/{name}` (routable over `llm.invoke`, what an
/// `InferenceRouter` resolves) backed by an OpenAI-compatible `endpoint` serving `model`, **while**
/// this node hosts the install named by `while_live` (absent = always). When that install is
/// withdrawn — its probe failed, the floor moved — the skill is retracted with it, so a router
/// fails over to a node that still has the model. `max_tokens` / `temperature` are the template's.
///
/// Unknown keys are refused (ER37, R14-08, as #636 did for `[[activation]]`): a misspelt `max_token` or
/// `whilelive` would otherwise load as absent and the stem serve without a word. `while_live` is read by
/// `ns` and `name` alone, so `validate()` refuses a `schema_id` or `attrs` there.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ServeDecl::new(name, endpoint, model)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ServeDecl {
    #[serde(default = "default_serve_ns")]
    pub ns:   String,
    pub name: String,
    pub endpoint: String,
    pub model:    String,
    #[serde(default)]
    pub while_live: Option<CapDecl>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// The name of an environment variable holding the bearer, read **once at stem start**; an unset
    /// variable refuses the start by name. One of `api_key` / `api_key_env`, never both (zero-gaps Z2).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// The **name of a credential binding** (`[[egress_credentials]]` in the node's config, post-360
    /// plan row L): the stem holds only its placeholder, and the node's egress gate attaches the value
    /// on a request to the binding's host and nowhere else. The binding must exist on the node, or the
    /// stem refuses to start, naming it. One of `api_key` / `api_key_env` / `credential`.
    #[serde(default)]
    pub credential: Option<String>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f32>,
}

impl ServeDecl {
    /// What a unit file naming only the required keys parses to: namespace `llm`, no key, no install to wait for.
    pub fn new(name: impl Into<String>, endpoint: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            ns: default_serve_ns(),
            name: name.into(),
            endpoint: endpoint.into(),
            model: model.into(),
            while_live: None,
            api_key: None,
            api_key_env: None,
            credential: None,
            max_tokens: None,
            temperature: None,
        }
    }
}

/// `Debug` names where a key comes from, never a literal `api_key` (post-360 plan row L: a
/// `{:?}` of a unit — a log line, a panic — printed it).
impl std::fmt::Debug for ServeDecl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServeDecl")
            .field("ns", &self.ns)
            .field("name", &self.name)
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("while_live", &self.while_live)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_env", &self.api_key_env)
            .field("credential", &self.credential)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .finish()
    }
}

fn default_serve_ns() -> String {
    "llm".into()
}

/// An `[[activation]]` — after a blob providing `ns/name` is placed and verified, run `command`
/// (argv, no shell unless you name one) and gate the capability on `probe` (argv; exit 0 is
/// healthy; absent = the placed file exists). Placeholders: `{path}` the placed file, `{dir}` the
/// placement root, `{artifact}` its content address, `{ns}`, `{name}`, and — with
/// `resolve_artifact_refs` — `{rendered}`, a copy of the placed file in which every
/// `artifact:<64 hex>` reference is replaced by that artifact's placed path (a Modelfile's
/// `FROM artifact:…`). A reference not yet placed fails the activation, and the next round
/// retries: ordering without a dependency resolver, as the model demo does in code.
///
/// Unknown keys are refused (review finding 3, #636): a misspelt `[activation.confined]` would otherwise
/// load as no profile at all, and the activation run unconfined without a word.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ActivationDecl::new(ns, name, command)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ActivationDecl {
    pub ns:   String,
    pub name: String,
    pub command: Vec<String>,
    #[serde(default)]
    pub probe: Vec<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub resolve_artifact_refs: bool,
    /// The OS confinement `command` and `probe` run under (post-360 row M). Absent — the default —
    /// runs them **unconfined**, with the stem's own privileges; present, a stem runs them under the
    /// profile or refuses the activation by name, never unconfined. An empty table is the strictest
    /// profile: the placement directory read-only, no network.
    #[serde(default)]
    pub confine: Option<ConfineDecl>,
}

/// An `[activation.confine]` table — the confinement profile an activation's commands run under
/// (post-360 row M). Beyond a fixed system read set (the platform's executables and libraries, named in
/// `docs/reference/unit-file.md`) and the placement directory, which is readable, a confined command
/// may read `read`, read and write `write`, and open TCP connections to `connect` — nothing else.
/// Fixed for the stem's life: the unit file is read once, at start.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ConfineDecl::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ConfineDecl {
    /// Which mechanism applies it; `auto` (the default) is the platform's own.
    #[serde(default)]
    pub backend: ConfineBackend,
    /// Paths readable beyond the system set and the placement directory. Absolute, or starting with
    /// `{dir}` or `{path}`. Each must exist when the activation runs.
    #[serde(default)]
    pub read: Vec<String>,
    /// Paths readable and writable. Same form as `read`.
    #[serde(default)]
    pub write: Vec<String>,
    /// TCP destinations, `localhost:<port>` or `*:<port>`. Empty: no network at all. A hostname or an
    /// address is refused here — neither backend can limit a connection to one; name it in `egress`.
    #[serde(default)]
    pub connect: Vec<String>,
    /// The activation's **egress proxy** (`[activation.confine.egress]`): the stem runs a proxy on
    /// loopback for this activation, the profile lets the command connect to that one port, and the
    /// proxy carries its traffic only to `hosts` — by hostname — attaching `credentials` from the node's
    /// egress gate on the way out. Absent: no proxy.
    #[serde(default)]
    pub egress: Option<EgressDecl>,
    /// Variables passed through from the stem's environment to the confined command and probe, beyond the
    /// base set ([`ACTIVATION_EGRESS_BASE_ENV`]). **A confined command starts with a cleared environment**:
    /// the base set, these names, and — with `egress` — the proxy's address; nothing else the stem holds. A
    /// binding's `value_env` variable, or a variable whose value is a binding's value, refuses the stem's
    /// start; so do `NO_PROXY` and the proxy variables.
    #[serde(default)]
    pub env: Vec<String>,
}

/// An `[activation.confine.egress]` table: what a confined activation reaches **by hostname**, through a
/// proxy the stem runs for it on loopback, and which of the node's credential bindings that proxy attaches.
///
/// The command is started with a **cleared environment** (as every confined command is) — a fixed base set
/// ([`ACTIVATION_EGRESS_BASE_ENV`]), the variables `[activation.confine] env` names, and the proxy's address in `HTTP_PROXY`,
/// `HTTPS_PROXY`, `ALL_PROXY` (and their lower-case forms) and `MYCELIUM_EGRESS_PROXY` — so a secret in
/// the stem's environment is not in the command's. A request carrying a placeholder
/// (`mycelium-credential:<name>`) goes to the proxy over plain HTTP in absolute form
/// (`GET http://api.example.com/v1/… HTTP/1.1`, what `HTTP_PROXY` makes a client send), and the proxy sends
/// it on to the entry's scheme (https for an `https://` entry) with the value attached; an `https://` URL
/// the command dials itself goes through `CONNECT`, a tunnel the proxy limits by host and cannot look
/// inside.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `EgressDecl::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct EgressDecl {
    /// Upstreams, each `https://host[:port]` or `http://host[:port]` — a host name or an address, no path,
    /// no wildcard. The list the stem starts with; it may be replaced while the stem runs
    /// (`Stem::set_activation_egress_hosts`, or `mycelium-stem` re-reading its unit file on `SIGHUP`).
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The node's `[[egress_credentials]]` bindings this activation's requests may name by placeholder.
    /// A placeholder naming any other binding is refused at the proxy. Each must be a binding on the node
    /// (checked when the stem starts).
    #[serde(default)]
    pub credentials: Vec<String>,
}

/// The variables a confined activation keeps from the stem's environment without naming them.
pub const ACTIVATION_EGRESS_BASE_ENV: &[&str] = &["PATH", "HOME", "USER", "LOGNAME", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR"];

/// The variables the stem sets to the proxy's address for an egress-proxied activation (an `env` entry
/// naming one, in any confined activation, is refused).
pub const ACTIVATION_EGRESS_PROXY_ENV: &[&str] =
    &["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy", "MYCELIUM_EGRESS_PROXY"];

/// One `[activation.confine.egress]` `hosts` entry, parsed ([`parse_activation_egress_host`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EgressHost {
    /// `true` for an `https://` entry: the proxy originates TLS to it.
    pub https: bool,
    /// The host, lower-case; an IPv6 address without brackets.
    pub host: String,
    /// The port — written, or the scheme's default.
    pub port: u16,
}

impl EgressHost {
    /// The entry as written back: `https://host:port`.
    pub fn url_base(&self) -> String {
        let scheme = if self.https { "https" } else { "http" };
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// Parse one `hosts` entry: `https://host[:port]` or `http://host[:port]`, nothing else — no path (a
/// trailing `/` alone is allowed), query, fragment, userinfo, wildcard or leading `.`. The URL is read with
/// the HTTP client's own (WHATWG) parser, so the host is the one the proxy will dial.
pub fn parse_activation_egress_host(entry: &str) -> Result<EgressHost, String> {
    let bad = |why: &str| format!("egress host {entry:?}: {why} (write `https://host[:port]` or `http://host[:port]`)");
    if entry.contains('*') {
        return Err(bad("a wildcard names no one host"));
    }
    let u = url::Url::parse(entry).map_err(|_| bad("not a URL"))?;
    let https = match u.scheme() {
        "https" => true,
        "http" => false,
        _ => return Err(bad("the scheme must be http or https")),
    };
    if !u.username().is_empty() || u.password().is_some() {
        return Err(bad("credentials go in a binding, never in the URL"));
    }
    if u.path() != "/" || u.query().is_some() || u.fragment().is_some() || entry.trim_end_matches('/').ends_with('?') {
        return Err(bad("a host has no path, query or fragment"));
    }
    let host = match u.host() {
        Some(url::Host::Domain(d)) if !d.is_empty() && !d.starts_with('.') => d.to_ascii_lowercase(),
        Some(url::Host::Ipv4(a)) => a.to_string(),
        Some(url::Host::Ipv6(a)) => a.to_string(),
        _ => return Err(bad("no host")),
    };
    let port = u.port_or_known_default().ok_or_else(|| bad("no port"))?;
    if port == 0 {
        return Err(bad("port 0 names no endpoint"));
    }
    Ok(EgressHost { https, host, port })
}

impl EgressDecl {
    fn check(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for h in &self.hosts {
            let e = parse_activation_egress_host(h)?;
            if !seen.insert((e.host.clone(), e.port)) {
                return Err(format!("egress host {h:?}: {}:{} is listed twice", e.host, e.port));
            }
        }
        for c in &self.credentials {
            if c.is_empty() || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')) {
                return Err(format!("egress credential {c:?} is not a binding name (non-empty, only [A-Za-z0-9._-])"));
            }
        }
        Ok(())
    }
}

/// The mechanism an `[activation.confine]` profile is applied with.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfineBackend {
    /// The platform's own: Seatbelt on macOS, Landlock with seccomp on Linux, none elsewhere (refused).
    #[default]
    Auto,
    /// macOS `sandbox-exec` with a generated Seatbelt profile.
    Seatbelt,
    /// Linux Landlock (filesystem, TCP ports) with a seccomp filter (socket families and types).
    Landlock,
}

impl ConfineBackend {
    /// The name a refusal or a report uses.
    pub fn as_str(self) -> &'static str {
        match self {
            ConfineBackend::Auto => "auto",
            ConfineBackend::Seatbelt => "seatbelt",
            ConfineBackend::Landlock => "landlock",
        }
    }
}

/// The placeholders an `[activation.confine]` path may start with — the two that name paths.
pub const CONFINE_PATH_PLACEHOLDERS: &[&str] = &["dir", "path"];

/// One `connect` entry, parsed: `(host, port)` with host `localhost` or `*`.
pub fn parse_confine_connect(entry: &str) -> Result<(&str, u16), String> {
    let Some((host, port)) = entry.rsplit_once(':') else {
        return Err(format!("connect {entry:?} is not host:port (`localhost:<port>` or `*:<port>`)"));
    };
    if host != "localhost" && host != "*" {
        return Err(format!(
            "connect {entry:?} names {host:?}: a hostname or an address cannot be held by either backend \
             (Seatbelt and Landlock limit a connection by port, Seatbelt also to localhost) — write `localhost:<port>` or `*:<port>`, \
             or name the host in [activation.confine.egress] hosts, which the stem's egress proxy holds by name"
        ));
    }
    match port.parse::<u16>() {
        Ok(p) if p > 0 => Ok((host, p)),
        _ => Err(format!("connect {entry:?}: the port must be 1–65535")),
    }
}

impl ConfineDecl {
    /// Refuse a profile no backend can hold, naming the entry.
    fn check(&self) -> Result<(), String> {
        for p in self.read.iter().chain(&self.write) {
            let rest = if let Some(r) = p.strip_prefix('{') {
                let Some((name, rest)) = r.split_once('}') else {
                    return Err(format!("path {p:?}: an unclosed placeholder"));
                };
                if !CONFINE_PATH_PLACEHOLDERS.contains(&name) {
                    return Err(format!("path {p:?}: {{{name}}} is not a path (a path may start with {{dir}} or {{path}})"));
                }
                rest
            } else if p.starts_with('/') {
                p.as_str()
            } else {
                return Err(format!("path {p:?} is not absolute (start it with `/`, {{dir}} or {{path}})"));
            };
            if rest.contains('{') {
                return Err(format!("path {p:?}: a placeholder may only start a path"));
            }
            if rest.split('/').any(|seg| seg == "..") {
                return Err(format!("path {p:?}: a `..` segment — name the directory itself"));
            }
        }
        for c in &self.connect {
            parse_confine_connect(c)?;
        }
        if let Some(e) = &self.egress {
            e.check()?;
        }
        for v in &self.env {
            let ok = v.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !ok {
                return Err(format!("env {v:?} is not a variable name ([A-Za-z_][A-Za-z0-9_]*)"));
            }
            if ACTIVATION_EGRESS_PROXY_ENV.contains(&v.as_str()) || v.eq_ignore_ascii_case("NO_PROXY") {
                return Err(format!("env {v:?}: the stem sets the proxy variables itself, and NO_PROXY would route around the proxy"));
            }
        }
        Ok(())
    }
}

/// The placeholders an `[[activation]]` may use.
pub const ACTIVATION_PLACEHOLDERS: &[&str] = &["path", "dir", "artifact", "ns", "name", "rendered"];

impl ActivationDecl {
    /// What a unit file naming only the required keys parses to: no probe, and **unconfined** ([`confine`](Self::confine)).
    pub fn new(ns: impl Into<String>, name: impl Into<String>, command: Vec<String>) -> Self {
        Self {
            ns: ns.into(),
            name: name.into(),
            command,
            probe: Vec::new(),
            timeout_secs: None,
            resolve_artifact_refs: false,
            confine: None,
        }
    }

    fn placeholders(argv: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for a in argv {
            let mut rest = a.as_str();
            while let Some(i) = rest.find('{') {
                let after = &rest[i + 1..];
                let Some(j) = after.find('}') else { break };
                out.push(after[..j].to_string());
                rest = &after[j + 1..];
            }
        }
        out
    }
}

/// A semantic-version triple written as `"major.minor.patch"`; parsed at load so a
/// malformed one is refused by the loader, not discovered by a filter that never matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SemverTriple(pub [u32; 3]);

impl<'de> Deserialize<'de> for SemverTriple {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let parts: Vec<&str> = s.trim().split('.').collect();
        if parts.len() != 3 {
            return Err(serde::de::Error::custom(format!(
                "version {s:?} is not major.minor.patch"
            )));
        }
        let mut out = [0u32; 3];
        for (i, part) in parts.iter().enumerate() {
            out[i] = part.parse().map_err(|_| {
                serde::de::Error::custom(format!("version {s:?}: {part:?} is not a number"))
            })?;
        }
        Ok(Self(out))
    }
}

/// A single probe-and-advertise declaration.
///
/// On startup and every 10 s thereafter, [`run_capability_probes`] GETs
/// `probe_url` (if set).  A 2xx response causes the capability to be
/// advertised (or kept alive); any other outcome tombstones it until the
/// probe recovers.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `CapabilityProbeEntry::new(ns, name)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[non_exhaustive]
pub struct CapabilityProbeEntry {
    /// Capability namespace, e.g. `"llm"`.
    pub ns: String,
    /// Capability name, e.g. `"inference"`.
    pub name: String,
    /// HTTP GET URL to probe for liveness. 2xx = service alive.
    /// Absent = always-alive (no external dependency to check).
    pub probe_url: Option<String>,
    /// Probe request timeout. Default: 3 s.
    #[serde(default = "default_probe_timeout_secs")]
    pub probe_timeout_secs: u64,
    /// Capability re-assertion TTL passed to [`CapabilitiesHandle::advertise_capability`](crate::CapabilitiesHandle::advertise_capability).
    /// Default: 30 s.
    #[serde(default = "default_ttl_secs")]
    pub ttl_secs: u64,
    /// Static capability attributes announced to the mesh on probe success.
    #[serde(default)]
    pub attrs: BTreeMap<String, TomlCapValue>,
    /// The schema this capability advertises (guide 12), if any — the exact id a requirement's
    /// `schema_id` must match. Absent means *no schema*, which a requirement with a `schema_id`
    /// never matches.
    #[serde(default)]
    pub schema_id: Option<String>,
}

fn default_probe_timeout_secs() -> u64 { 3 }
fn default_ttl_secs()            -> u64 { 30 }

/// A unit file's `[[capability]]`: [`CapabilityProbeEntry`]'s keys, an unknown one refused by name (ER37's
/// follow-up). A mirror rather than an attribute on the shared struct — see [`NodeCapabilityConfig::capabilities`].
/// The conversion below names every field of the struct, so a field added there fails to compile until it is here.
/// Serde attributes on the shared struct (an `alias`, a `default` fn) do not carry over: repeat them here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitCapabilityEntry {
    ns: String,
    name: String,
    #[serde(default)]
    probe_url: Option<String>,
    #[serde(default = "default_probe_timeout_secs")]
    probe_timeout_secs: u64,
    #[serde(default = "default_ttl_secs")]
    ttl_secs: u64,
    #[serde(default)]
    attrs: BTreeMap<String, TomlCapValue>,
    #[serde(default)]
    schema_id: Option<String>,
}

impl From<UnitCapabilityEntry> for CapabilityProbeEntry {
    fn from(e: UnitCapabilityEntry) -> Self {
        let UnitCapabilityEntry { ns, name, probe_url, probe_timeout_secs, ttl_secs, attrs, schema_id } = e;
        Self { ns, name, probe_url, probe_timeout_secs, ttl_secs, attrs, schema_id }
    }
}

fn strict_capabilities<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CapabilityProbeEntry>, D::Error> {
    Ok(Vec::<UnitCapabilityEntry>::deserialize(d)?.into_iter().map(CapabilityProbeEntry::from).collect())
}

/// TOML-deserializable capability attribute value.
///
/// Converts directly into [`CapValue`] via [`From`].
///
/// Variant order is load-bearing: serde's untagged deserialization tries
/// each variant in declaration order, so `Bool` must precede `Integer`
/// (otherwise `true`/`false` would be attempted as integers first).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum TomlCapValue {
    /// `{ version = "2.1.0" }` — a [`CapValue::Version`]. A bare string stays `Text`, so every
    /// existing file keeps its meaning; a version is a version only when written as one.
    Version { version: SemverTriple },
    Bool(bool),
    Integer(i64),
    Float(f64),
    Text(String),
}

impl From<TomlCapValue> for CapValue {
    fn from(v: TomlCapValue) -> Self {
        match v {
            TomlCapValue::Version { version } => CapValue::Version(version.0),
            TomlCapValue::Bool(b)    => CapValue::Bool(b),
            TomlCapValue::Integer(n) => CapValue::Integer(n),
            TomlCapValue::Float(f)   => CapValue::Float(f),
            TomlCapValue::Text(s)    => CapValue::Text(s.into()),
        }
    }
}

// ── Unit declarations ─────────────────────────────────────────────────────────

fn invalid(field: &'static str, reason: impl Into<String>) -> GossipError {
    GossipError::InvalidField { field, reason: reason.into() }
}

/// #1086 (`docs/guide/deprecations.md` §252): a `[hosts]` publisher or reviewer key — `ed25519:<64 hex>`, exactly as the
/// stem reads it: the lower-case prefix, no white space, 64 ASCII hex digits (either case). Anything else is refused
/// under `field`, with the stem's wording, so `wire-check`, `test --faults`, `declare`, the declare route and the stem
/// read one unit file one way: a string that is not a key promises nothing, and the loader refuses what a reader would
/// ignore (ER37, §219). The length is checked before the digits, and the digits before decoding, so a multi-byte
/// character or a sign (`+f`, which `u8::from_str_radix` takes) is refused rather than sliced or decoded.
pub(crate) fn parse_publisher_key(field: &'static str, s: &str) -> Result<[u8; 32], GossipError> {
    let hex = s.strip_prefix("ed25519:").ok_or_else(|| invalid(field, format!("{s:?} must be ed25519:<64 hex>")))?;
    if hex.len() != 64 {
        return Err(invalid(field, format!("{s:?} must carry 64 hex characters")));
    }
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(field, format!("{s:?} is not hex")));
    }
    let mut key = [0u8; 32];
    for (i, b) in key.iter_mut().enumerate() {
        // Every byte is an ASCII hex digit (checked above), so the slice is on a character boundary and decodes.
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| invalid(field, format!("{s:?} is not hex")))?;
    }
    Ok(key)
}

/// SR5: `[hosts].publisher_namespaces` — every key a key of `trusted_publishers` (compared as keys, so
/// `ed25519:AB…` and `ed25519:ab…` are one), none bound twice (two spellings of one key) or to nothing, every pattern
/// a namespace or `ns/name` ([`crate::capability::NamespacePattern::parse`]). Each refusal names the key.
fn validate_publisher_namespaces(h: &HostsDecl) -> Result<(), GossipError> {
    use crate::agent::host_policy::PublisherKey;
    const FIELD: &str = "hosts.publisher_namespaces";
    let trusted: Vec<PublisherKey> = h.trusted_publishers.iter().map(|k| PublisherKey::parse(k)).collect();
    let mut seen: Vec<PublisherKey> = Vec::new();
    for (k, patterns) in &h.publisher_namespaces {
        // Review round 1, L3: the comparison below trims, the stem's parser does not — a key written with white space
        // would validate here and fail the stem's start. Refused here, so both read one rule.
        if k.chars().any(char::is_whitespace) {
            return Err(invalid(FIELD, format!("{k:?} holds white space: write the key as `ed25519:<64 hex>`, as in hosts.trusted_publishers")));
        }
        // #1086: a binding key that is not a key is refused by name, before the comparison, which would otherwise match
        // it against an identical non-key in `trusted_publishers` (`PublisherKey::Unparsed` compares the strings).
        parse_publisher_key(FIELD, k)?;
        let key = PublisherKey::parse(k);
        if !trusted.contains(&key) {
            return Err(invalid(FIELD, format!("{k:?} is not in hosts.trusted_publishers (only a trusted key can be bound to a namespace)")));
        }
        if seen.contains(&key) {
            return Err(invalid(FIELD, format!("{k:?} is bound twice, under two spellings of one key: bind it once")));
        }
        if patterns.is_empty() {
            return Err(invalid(FIELD, format!("{k:?} is bound to no namespace, so it would provide nothing: leave it out of hosts.trusted_publishers instead")));
        }
        for p in patterns {
            if let Err(why) = crate::capability::NamespacePattern::parse(p) {
                return Err(invalid(FIELD, format!("{k:?}: the pattern {p:?} is refused: {why}")));
            }
        }
        seen.push(key);
    }
    Ok(())
}

/// One attribute constraint as written: a bare value means `Eq`; an operator table
/// (`{ gte = 8192 }`) names one of `eq · ne · gt · gte · lt · lte`. The two forms are told apart
/// by shape; an operator the substrate does not have is refused by [`NodeCapabilityConfig::validate`].
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum TomlConstraint {
    Bare(TomlCapValue),
    Op(BTreeMap<String, TomlCapValue>),
}

impl TomlConstraint {
    /// The [`CapConstraint`] this writes, or why it cannot.
    pub fn to_constraint(&self) -> Result<CapConstraint, String> {
        match self {
            Self::Bare(v) => Ok(CapConstraint::Eq(v.clone().into())),
            Self::Op(map) => {
                if map.len() != 1 {
                    return Err(format!(
                        "a constraint table names exactly one operator; got {} keys ({})",
                        map.len(),
                        map.keys().cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
                let (op, v) = map.iter().next().expect("one entry");
                let v: CapValue = v.clone().into();
                Ok(match op.as_str() {
                    "eq"  => CapConstraint::Eq(v),
                    "ne"  => CapConstraint::Ne(v),
                    "gt"  => CapConstraint::Gt(v),
                    "gte" => CapConstraint::Gte(v),
                    "lt"  => CapConstraint::Lt(v),
                    "lte" => CapConstraint::Lte(v),
                    other => return Err(format!(
                        "unknown constraint operator {other:?} (eq · ne · gt · gte · lt · lte)"
                    )),
                })
            }
        }
    }
}

/// A ranking over one attribute, `order = "ascending" | "descending"`. An unknown key is refused (ER37's follow-up).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RankingDecl {
    pub attribute: String,
    pub order:     String,
}

/// A filter as written — a `[[requirement]]`, a `[group.filter]`, a `[[group.requires]]`, or the
/// filter half of a `[[presence]]`. Converts to a [`CapFilter`] with [`to_filter`](Self::to_filter).
///
/// An unknown key is refused (ER37's follow-up): a misspelt `atrs` or `schema` would otherwise load as a filter that
/// matches more than its author wrote. Flattened into a `[[presence]]`, serde cannot refuse for it — there
/// [`PresenceDecl`] reads through its own mirror, which does.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `FilterDecl::new(ns, name)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FilterDecl {
    pub ns:   String,
    pub name: String,
    #[serde(default)]
    pub schema_id: Option<String>,
    #[serde(default)]
    pub attrs:   BTreeMap<String, TomlConstraint>,
    #[serde(default)]
    pub ranking: Option<RankingDecl>,
}

impl FilterDecl {
    /// What a unit file naming only the required keys parses to: any schema, any attributes.
    pub fn new(ns: impl Into<String>, name: impl Into<String>) -> Self {
        Self { ns: ns.into(), name: name.into(), schema_id: None, attrs: BTreeMap::new(), ranking: None }
    }

    /// The [`CapFilter`] this declares — the same value `declare_requirement` takes, so
    /// `CapFilter::matches` on it is the mesh's own rule and not a re-implementation.
    pub fn to_filter(&self) -> Result<CapFilter, String> {
        let mut f = CapFilter::new(self.ns.as_str(), self.name.as_str());
        for (attr, c) in &self.attrs {
            f = f.with(attr.as_str(), c.to_constraint().map_err(|e| format!("attr {attr:?}: {e}"))?);
        }
        if let Some(sid) = &self.schema_id {
            f = f.with_schema(sid.as_str());
        }
        if let Some(r) = &self.ranking {
            let order = match r.order.as_str() {
                "ascending"  => RankingOrder::Ascending,
                "descending" => RankingOrder::Descending,
                other => return Err(format!("ranking order {other:?} is not ascending | descending")),
            };
            f.ranking = Some(CapRanking { attribute: r.attribute.as_str().into(), order });
        }
        Ok(f)
    }
}

/// A capability as written: what a group asserts once it has members (`[[group.provides]]`), what an
/// artifact description provides (`[provides]`), and the install a `[[serve]]` waits for (`while_live`).
/// Unknown keys are refused (ER37, R14-08): a misspelt `atrs` would otherwise declare a capability with none.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `CapDecl::new(ns, name)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CapDecl {
    pub ns:   String,
    pub name: String,
    #[serde(default)]
    pub schema_id: Option<String>,
    #[serde(default)]
    pub attrs: BTreeMap<String, TomlCapValue>,
}

impl CapDecl {
    /// What a unit file naming only the required keys parses to: no schema, no attributes.
    pub fn new(ns: impl Into<String>, name: impl Into<String>) -> Self {
        Self { ns: ns.into(), name: name.into(), schema_id: None, attrs: BTreeMap::new() }
    }

    /// The [`Capability`] this declares.
    pub fn to_capability(&self) -> crate::Capability {
        let mut cap = crate::Capability::new(self.ns.as_str(), self.name.as_str());
        for (k, v) in &self.attrs {
            cap = cap.with(k.as_str(), v.clone().into());
        }
        if let Some(sid) = &self.schema_id {
            cap = cap.with_schema_id(sid.as_str());
        }
        cap
    }
}

/// A `[[group]]` — the fields of [`CapabilityGroupDef`](crate::CapabilityGroupDef) plus its name. An unknown key is
/// refused (ER37's follow-up).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `GroupDecl::new(name, filter)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GroupDecl {
    pub name:   String,
    pub filter: FilterDecl,
    /// An unknown key is refused here, in the unit file, through a strict mirror (ER37's follow-up). The struct itself
    /// stays lenient: its other keyed reader is the node configuration's `topology_policies`, and whether
    /// `GossipConfig` refuses unknown keys is a decision for the whole node configuration, not taken here — so a
    /// misspelt key there still loads as the default (*Not built*). (A group's gossiped definition, `cap-group/`, is
    /// the fixint codec, which carries no keys.)
    #[serde(default, deserialize_with = "strict_topology_policy")]
    pub topology_policy: Option<crate::GroupTopologyPolicy>,
    #[serde(default)]
    pub provides: Vec<CapDecl>,
    #[serde(default)]
    pub requires: Vec<FilterDecl>,
}

/// A unit file's `[group.topology_policy]`: [`GroupTopologyPolicy`](crate::GroupTopologyPolicy)'s keys, an unknown one
/// refused. Each absent key takes the policy's own default. The policy is `#[non_exhaustive]` in another crate, so no
/// expression here can be made to name every field of it: a field added there and not here fails
/// `the_unit_files_topology_policy_names_every_key_of_the_policy` instead. Serde attributes on the shared struct (an
/// `alias`, a `default` fn) do not carry over: repeat them here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnitTopologyPolicy {
    #[serde(default)]
    prefer_shared_depth: Option<usize>,
    #[serde(default)]
    spread_depth: Option<usize>,
    #[serde(default)]
    spread_min_distinct: Option<usize>,
    #[serde(default)]
    enforcement: Option<crate::config::TopologyEnforcement>,
}

impl From<UnitTopologyPolicy> for crate::GroupTopologyPolicy {
    fn from(p: UnitTopologyPolicy) -> Self {
        let UnitTopologyPolicy { prefer_shared_depth, spread_depth, spread_min_distinct, enforcement } = p;
        let mut d = Self::default();
        d.prefer_shared_depth = prefer_shared_depth.unwrap_or(d.prefer_shared_depth);
        d.spread_depth = spread_depth.or(d.spread_depth);
        d.spread_min_distinct = spread_min_distinct.unwrap_or(d.spread_min_distinct);
        d.enforcement = enforcement.unwrap_or(d.enforcement);
        d
    }
}

fn strict_topology_policy<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::GroupTopologyPolicy>, D::Error> {
    Ok(Option::<UnitTopologyPolicy>::deserialize(d)?.map(crate::GroupTopologyPolicy::from))
}

impl GroupDecl {
    /// What a unit file naming only the required keys parses to: no topology policy, nothing provided or required.
    pub fn new(name: impl Into<String>, filter: FilterDecl) -> Self {
        Self { name: name.into(), filter, topology_policy: None, provides: Vec::new(), requires: Vec::new() }
    }

    /// The definition `define_capability_group` takes.
    pub fn to_def(&self) -> Result<crate::CapabilityGroupDef, String> {
        Ok(crate::CapabilityGroupDef {
            filter:          self.filter.to_filter().map_err(|e| format!("group {:?} filter: {e}", self.name))?,
            topology_policy: self.topology_policy.clone(),
            provides:        self.provides.iter().map(CapDecl::to_capability).collect(),
            requires:        self
                .requires
                .iter()
                .enumerate()
                .map(|(i, r)| r.to_filter().map_err(|e| format!("group {:?} requires[{i}]: {e}", self.name)))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Which side of a lane a unit is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LaneRole {
    Produces,
    Consumes,
}

/// A `[[lane]]` — a tuple-space stage by name and the role this unit takes on it. Lanes match
/// nothing on content, so a declaration is a name and a side and nothing more (plan D5). An unknown key is refused
/// (ER37's follow-up).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaneDecl {
    pub name: String,
    pub role: LaneRole,
}

/// A `[[mandate]]` — the authority vocabulary a unit expects: who holds it, over which scope,
/// which **enumerated** operations. Absence is denial and there is no wildcard, as in
/// [`Mandate`](crate::mandate::Mandate). Epoch, term and validity are runtime facts a
/// declaration does not carry.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `MandateDecl::new(holder, scope)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MandateDecl {
    pub holder: String,
    pub scope:  String,
    #[serde(default)]
    pub operations: Vec<String>,
    #[serde(default)]
    pub established_by: Option<String>,
    #[serde(default)]
    pub purpose: Option<String>,
}

impl MandateDecl {
    /// What a unit file naming only the required keys parses to: **no operation permitted** until [`operations`](Self::operations) names it.
    pub fn new(holder: impl Into<String>, scope: impl Into<String>) -> Self {
        Self { holder: holder.into(), scope: scope.into(), operations: Vec::new(), established_by: None, purpose: None }
    }

    /// Does the declared mandate enumerate `operation`?
    pub fn permits(&self, operation: &str) -> bool {
        self.operations.iter().any(|o| o == operation)
    }
}

/// A `[[rule]]` — the reference evaluator's [`Rule`](crate::Rule), as written: `*` is any;
/// `requires_values` are compared for equality by name. An unknown key is refused by name (adopter-surface X3,
/// fourth PR): a misspelt `requires_grant` or `requires_mandate` would otherwise load as a rule that requires
/// nothing, and admit without a word.
///
/// `#[non_exhaustive]` (#810's review, finding 6; as critique plan CR12 did for the configuration structs): outside
/// this crate a `RuleDecl` comes from a unit file, or from [`RuleDecl::new`] with the fields you set assigned after,
/// so a key added later breaks no caller. A struct literal is refused (`docs/guide/deprecations.md` §118).
///
/// ```
/// let mut r = mycelium::RuleDecl::new("token:fleet/treasurer", "grant.issue", "tool:weather.forecast");
/// r.signed_with = vec!["service".into()];
/// # let _ = r;
/// ```
///
/// The same rule as a literal does not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let r = mycelium::RuleDecl { signed_with: vec!["service".into()], ..mycelium::RuleDecl::new("token:fleet/treasurer", "grant.issue", "tool:weather.forecast") };
/// # let _ = r;
/// ```
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct RuleDecl {
    pub actor:     String,
    pub operation: String,
    pub resource:  String,
    #[serde(default)]
    pub requires_scopes: Vec<String>,
    #[serde(default)]
    pub requires_facts: Vec<String>,
    #[serde(default)]
    pub requires_mandate: Option<String>,
    /// The rule applies only under a **grant** (adopter-surface X3) — a mandate in the `grant:` family a supervisor
    /// issues for one call; `mycelium test --faults grant` drives the first such rule. One of this and
    /// `requires_mandate`, never both: a grant is a mandate whose scope is its own.
    #[serde(default)]
    pub requires_grant: bool,
    #[serde(default)]
    pub requires_values: BTreeMap<String, toml::Value>,
    /// The call this allowance permits must be **cancellable** (identity-and-lifecycle I4, D-2): an enforcing
    /// provider runs it only with its gateway's `call:` mandate established, and refuses it otherwise. A reader
    /// before this key refuses the file by name (unknown keys are refused); declare it once every node is upgraded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancellable: bool,
    /// **The grades this rule accepts** for a signed grant decision (identity-and-lifecycle I7): the rule applies only
    /// to a decision signed with one of them — `service`, `os_presence(macos, unbound)`, `tty`, `recording`. A set,
    /// never a minimum: the grades are not ordered. A consent grade is what the operator who issued the consent
    /// certificate was told, which no verifier can check. An unknown grade is refused by name; a reader before this
    /// key refuses the file by name (unknown keys are refused), so declare it once every node is upgraded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signed_with: Vec<String>,
    /// **An exposure rule** (adopter-surface Y5): with this table the rule is not an allowance — it holds new dependent
    /// work it selects while the actor's unresolved closure is past a threshold, and carries no `requires_*` clause.
    /// Loaded into [`ExposurePolicy`](crate::exposure::ExposurePolicy), never into the evaluator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exposure: Option<ExposureDecl>,
}

/// `[rule.exposure]` — the two thresholds and the scope of an exposure rule (Y5). An unknown key is refused by name.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `ExposureDecl::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ExposureDecl {
    /// Hold new dependent work once the actor's closure holds this many unresolved effects (at least 1).
    #[serde(default)]
    pub max_unresolved: Option<u32>,
    /// Hold it once the oldest unresolved effect is older than this, in milliseconds (more than 0).
    #[serde(default)]
    pub max_oldest_age_ms: Option<u64>,
    /// `"enforcement_point"` (the default: this node's source) or `"fleet_tally"` (every node's published summary,
    /// approximate). `"fleet_consensus"` is not built and refused.
    #[serde(default = "ExposureDecl::default_scope")]
    pub scope: String,
}

/// An empty `[rule.exposure]` table: no threshold yet, which the rule's build refuses, at the default scope.
impl Default for ExposureDecl {
    fn default() -> Self {
        Self { max_unresolved: None, max_oldest_age_ms: None, scope: Self::default_scope() }
    }
}

impl ExposureDecl {
    fn default_scope() -> String {
        "enforcement_point".into()
    }
}

impl RuleDecl {
    /// An allowance for `actor` to do `operation` on `resource` (`*` is any), with no further clause: what a
    /// `[[rule]]` naming only those three keys parses to.
    pub fn new(actor: impl Into<String>, operation: impl Into<String>, resource: impl Into<String>) -> Self {
        Self {
            actor: actor.into(),
            operation: operation.into(),
            resource: resource.into(),
            requires_scopes: Vec::new(),
            requires_facts: Vec::new(),
            requires_mandate: None,
            requires_grant: false,
            requires_values: BTreeMap::new(),
            cancellable: false,
            signed_with: Vec::new(),
            exposure: None,
        }
    }

    /// Is this an exposure rule (Y5) rather than an allowance?
    pub fn is_exposure(&self) -> bool {
        self.exposure.is_some()
    }

    /// The exposure rule this declares, checked — `None` for an allowance. An exposure rule carries no `requires_*`
    /// clause: it selects, and holds on its thresholds; it admits nothing.
    pub fn to_exposure_rule(&self) -> Option<Result<crate::exposure::ExposureRule, String>> {
        let e = self.exposure.as_ref()?;
        if !self.requires_scopes.is_empty() || !self.requires_facts.is_empty() || self.requires_mandate.is_some() || self.requires_grant || !self.requires_values.is_empty() {
            return Some(Err("an exposure rule selects and holds; it carries no requires_* clause, which belongs to an allowance — write the allowance as its own [[rule]]".into()));
        }
        if self.cancellable {
            return Some(Err("an exposure rule selects and holds; `cancellable` belongs to an allowance — write the allowance as its own [[rule]]".into()));
        }
        if !self.signed_with.is_empty() {
            return Some(Err("an exposure rule selects and holds; `signed_with` belongs to an allowance — write the allowance as its own [[rule]]".into()));
        }
        Some(
            crate::exposure::ExposureLimit::new(e.max_unresolved, e.max_oldest_age_ms, &e.scope)
                .map(|limit| crate::exposure::ExposureRule { actor: self.actor.clone(), operation: self.operation.clone(), resource: self.resource.clone(), limit })
                .map_err(|err| err.to_string()),
        )
    }
    /// Does this rule admit someone to issue a grant for `resource` (adopter-surface X3)? The reference evaluator's
    /// `*` is any operation and any resource, and a `tool:<name>` names the tool wherever it runs — a `@<node>`
    /// suffix on either side is not part of the match. One reading for `wire-check` and `test --faults grant`, so the
    /// two never disagree about whether a grant could be issued (#680's review, findings 2 and 3).
    pub fn admits_grant_issue_for(&self, resource: &str) -> bool {
        if self.is_exposure() {
            return false; // an exposure rule admits nothing (Y5)
        }
        let bare = |r: &str| r.split('@').next().unwrap_or(r).to_string();
        (self.operation == "grant.issue" || self.operation == "*") && (self.resource == "*" || bare(&self.resource) == bare(resource))
    }

    /// `requires_mandate` naming a `call:` scope, refused by name (identity-and-lifecycle I4, D-1): a `call:` mandate
    /// is a gateway's cancellation handle, never authority a rule can require — no caller can present one, so the
    /// rule would permit nothing. What the author wants is `cancellable = true`.
    pub fn call_scope_required(&self) -> Option<String> {
        // The literal, not `mandate::grant::CALL_SCOPE_PREFIX`: that module is built only with `tls`, and a unit file is
        // validated in every build. The test below holds the two equal.
        self.requires_mandate.as_deref().filter(|s| s.starts_with("call:")).map(|s| {
            format!("requires_mandate = \"{s}\" names a call: scope, which no rule can require: a call: mandate is the gateway's cancellation handle for one call, not authority a caller presents — use `cancellable = true` to require one at the provider")
        })
    }

    /// The grades a `signed_with` clause may name (identity-and-lifecycle I7): `service` and the consent grades. The
    /// literals, not `tls::ConsentGrade`: a unit file is validated in every build. The test below holds them equal.
    pub const SIGNED_WITH_GRADES: [&'static str; 4] = crate::agent::grant_decision::KNOWN_GRADES;

    /// A `signed_with` clause naming a grade that does not exist, refused by name: such a rule would match no
    /// decision, and its author meant one that does.
    pub fn unknown_grade(&self) -> Option<String> {
        self.signed_with.iter().find(|g| !Self::SIGNED_WITH_GRADES.contains(&g.as_str())).map(|g| {
            format!("signed_with names the grade \"{g}\", which is none of {:?}: the rule would apply to no decision", Self::SIGNED_WITH_GRADES)
        })
    }

    /// The evaluator's own rule type, where the evaluator exists (a gateway that can attest).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn to_rule(&self) -> Result<crate::Rule, String> {
        if self.requires_grant && self.requires_mandate.is_some() {
            return Err("requires_grant and requires_mandate are one or the other: a grant is a mandate in the grant: family".into());
        }
        if self.is_exposure() {
            return Err("an exposure rule (Y5) is not an allowance: load it into an ExposurePolicy (RuleDecl::to_exposure_rule)".into());
        }
        let mut rule = crate::Rule::new(self.actor.as_str(), self.operation.as_str(), self.resource.as_str());
        rule.requires_scopes = self.requires_scopes.clone();
        rule.requires_facts = self.requires_facts.clone();
        if let Some(why) = self.call_scope_required() {
            return Err(why);
        }
        rule.requires_mandate = self.requires_mandate.clone();
        rule.cancellable = self.cancellable;
        rule = rule.accepting_grades(self.signed_with.iter().cloned())?;
        if self.requires_grant {
            rule = rule.requiring_grant();
        }
        rule.requires_values = self
            .requires_values
            .iter()
            .map(|(k, v)| serde_json::to_value(v).map(|j| (k.clone(), j)).map_err(|e| format!("requires_values.{k}: {e}")))
            .collect::<Result<_, _>>()?;
        Ok(rule)
    }
}

/// The largest `[hosts].memory_limit_bytes` a unit may set: 4 GiB. The cap is a total across an instance's memories,
/// so a larger value is not meaningless, but SR3's lead decided (2026-12-18, under the maintainer's delegation) that a
/// cap a profile can call *bounded* stays at most the wasm32 address space; a larger value is refused, not clamped.
pub const MAX_HOSTED_MEMORY_LIMIT_BYTES: u64 = 4 << 30;

/// The artifact kinds a hosting unit may name — the names of `ArtifactKind` in the wasm-host
/// crate, which this crate does not depend on.
pub const HOSTABLE_KINDS: &[&str] = &["wasm-component", "blob"];

/// `[hosts]` — what a unit that runs a provisioner can host (plan D15): the kinds it has runtimes
/// for, its install budget, its headroom fraction, the publisher keys it trusts, its placement
/// root, and the fuel rule (D19). These are the provisioner's own settings written down; the
/// stem (`mycelium-stem`, the wasm-host crate) reads them at start.
///
/// **Fuel (D19).** `fuel_per_call` is the budget, in wasm instructions, that an entry published by
/// an *agent* principal runs under: a call that runs past it is stopped and recorded as *fuel
/// exhausted*. `operator_publishers` names the keys whose entries are the operator's own; they
/// run under `operator_fuel_per_call` (absent = unbounded). The classification is the entry's
/// verified signer, so `operator_publishers` must be a subset of `trusted_publishers` — without
/// provenance a signer is a claim, and `validate()` refuses the combination by name.
///
/// **An unknown key is refused** (ER37's follow-up): every field here bounds or admits, and absent is the open
/// reading — a misspelt `install_budget_bytes` left the budget unbounded, a misspelt `fuel_per_call` left
/// agent-signed components unmetered, a misspelt `trusted_reviewers` left a proposal never loading.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `HostsDecl::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct HostsDecl {
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub install_budget_bytes: Option<u64>,
    #[serde(default)]
    pub headroom: Option<f64>,
    #[serde(default)]
    pub trusted_publishers: Vec<String>,
    #[serde(default)]
    pub placement_root: Option<String>,
    #[serde(default)]
    pub fuel_per_call: Option<u64>,
    #[serde(default)]
    pub operator_publishers: Vec<String>,
    #[serde(default)]
    pub operator_fuel_per_call: Option<u64>,
    /// Row D: the wall-clock bound, in milliseconds, on each call into a hosted component (and on
    /// its instantiation), whoever published it — a call past it is interrupted and recorded as
    /// *deadline exceeded*. Absent = the wasm host's default (5 s). `0` is refused.
    #[serde(default)]
    pub call_deadline_ms: Option<u64>,
    /// ER4-F1: the bound, in seconds, on each install — the pull, the verify, the placement and the activation —
    /// after which it fails and the capability name it held is free for a later round. Absent = the provisioner's
    /// default (`mycelium_wasm_host::DEFAULT_INSTALL_DEADLINE`, 3 600 s). `0` is refused.
    #[serde(default)]
    pub install_deadline_secs: Option<u64>,
    /// SR3: the most linear memory one hosted wasm component instance may hold, in bytes, in total across its
    /// memories — the operator's cap. An entry's signed `mem_bytes` is a request honoured only **downward** (the
    /// instance gets the lesser of the two; `0` = undeclared gets the cap), and an entry whose `mem_bytes` is above
    /// the cap is refused at election (`prov.eligible`, reason `memory_cap`). Absent = the wasm host's
    /// `DEFAULT_MEMORY_LIMIT_BYTES` (256 MiB). `0` (no component could start) and anything above
    /// [`MAX_HOSTED_MEMORY_LIMIT_BYTES`] (4 GiB, the bound SR3 decided a cap must keep) are refused. Blob entries' memory
    /// is not set by it.
    #[serde(default)]
    pub memory_limit_bytes: Option<u64>,
    /// D20: the reviewer keys whose acceptance promotes a proposed entry from the shadow lane
    /// to a real load. Absent = a proposal never loads for real on this host.
    #[serde(default)]
    pub trusted_reviewers: Vec<String>,
    /// SR5: what each key in `trusted_publishers` may provide on this node — a table from the key, as written there,
    /// to its namespaces (`"text"`, every name in it) or `ns/name` patterns (`"tool/echo"`, since a namespace such as
    /// `tool` is shared by unrelated tools). The operator's promise about its own node, read at the receiver; never a
    /// field of the signed line. A line whose signer is bound, but not to its namespace or name, is refused
    /// `namespace_not_bound`; where two bound keys hold lines for one name, a new install takes the line of the key
    /// first in `trusted_publishers` (a held install stays). Like `trusted_publishers`, read at start: SIGHUP does not re-read it.
    /// A trusted key it does not name provides nothing: every line it signs is refused `namespace_not_bound`, counted
    /// and warned (#1060, `deprecations.md` §243; in 2.44.0 it was admitted and counted, §240). `validate()` refuses a key
    /// that is not in `trusted_publishers`, one bound twice or to nothing, and a malformed pattern, each by name.
    #[serde(default)]
    pub publisher_namespaces: BTreeMap<String, Vec<String>>,
    /// Say on purpose that this host installs entries with no provenance. An empty
    /// `trusted_publishers` is otherwise refused by `validate()` — with no key, any entry any peer
    /// gossips installs here — and a stem warns once at start when this is set. Refused beside a
    /// non-empty `trusted_publishers` (one or the other names the policy).
    #[serde(default)]
    pub accept_unsigned: bool,
}

impl HostsDecl {
    /// Can this host run an entry of `kind`, with a signed footprint of `bytes`? Eligibility only:
    /// which host installs stays the provisioner's runtime self-election.
    pub fn can_host(&self, kind: &str, bytes: u64) -> bool {
        self.kinds.iter().any(|k| k == kind) && self.install_budget_bytes.is_none_or(|b| bytes <= b)
    }
}

/// A `[[presence]]` — keep between `min_providers` and `max_providers` live providers of a filter
/// across the fleet, independent of demand (the wasm-host `SupervisionPolicy`, plan D17).
///
/// **An unknown key is refused** (ER37's follow-up): a misspelt `max_providers` left the band without a ceiling. The
/// filter is written flat beside the counts, and serde's `deny_unknown_fields` does not work across a flatten, so a
/// `[[presence]]` is read through a mirror that names every key and refuses the rest (`PresenceToml`).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `PresenceDecl::new(filter, min_providers)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(from = "PresenceToml")]
#[non_exhaustive]
pub struct PresenceDecl {
    #[serde(flatten)]
    pub filter: FilterDecl,
    pub min_providers: usize,
    #[serde(default)]
    pub max_providers: Option<usize>,
}

impl PresenceDecl {
    /// What a unit file naming only the required keys parses to: no ceiling.
    pub fn new(filter: FilterDecl, min_providers: usize) -> Self {
        Self { filter, min_providers, max_providers: None }
    }
}

/// A `[[presence]]` as written, flat — every key of [`FilterDecl`] and the two counts, nothing else. The conversion
/// names every field of both structs, so a field added to either fails to compile until it is here. Serde attributes
/// on those structs (an `alias`, a `default` fn) do not carry over: repeat them here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PresenceToml {
    ns:   String,
    name: String,
    #[serde(default)]
    schema_id: Option<String>,
    #[serde(default)]
    attrs: BTreeMap<String, TomlConstraint>,
    #[serde(default)]
    ranking: Option<RankingDecl>,
    min_providers: usize,
    #[serde(default)]
    max_providers: Option<usize>,
}

impl From<PresenceToml> for PresenceDecl {
    fn from(p: PresenceToml) -> Self {
        let PresenceToml { ns, name, schema_id, attrs, ranking, min_providers, max_providers } = p;
        Self { filter: FilterDecl { ns, name, schema_id, attrs, ranking }, min_providers, max_providers }
    }
}

/// The longest period a declared or client-supplied re-assertion timer may run at, in seconds — a
/// `[[capability]]`'s `ttl_secs`, and the gateway's `interval_secs` and `lease_secs` (post-360
/// hardening row E). An hour: an advert or a requirement refreshed less often than that is one its
/// readers time as alive for three hours after its refresher died (the 3× evaporation window), and a
/// zero period is a busy loop (the timer seam floors it at 1 ms). On the two routes this bounds
/// (`capability/advertise`, `units/declare`) and in a unit file, a value outside `1..=` this is refused by
/// name, never clamped; the gateway's other timers (`overlay/lock/acquire` and `overlay/elect`'s
/// `ttl_secs`, `rpc/call`'s `timeout_secs`) still clamp.
pub const MAX_TIMER_PERIOD_SECS: u64 = 3_600;

impl NodeCapabilityConfig {
    /// **Two `[[requirement]]`s of one `ns/name` with different filters**, named — `None` when there are none (ER10,
    /// R21 "two editions"). A node publishes one requirement record per capability name (`req/{node}/{ns}/{name}`),
    /// which carries one filter, so a node that declared both would show the fleet one edition, and a gap in the
    /// other would go unreported. The doors that **declare** a unit on a node refuse it with this sentence — a stem's
    /// `Stem::start` and `POST /gateway/units/declare`. The loader does not: `wire-check` reads such a file as a
    /// statement of shapes, and checks each filter on its own. The same filter twice is one requirement.
    pub fn requirement_filters_conflict(&self) -> Option<String> {
        let filters: Vec<Option<CapFilter>> = self.requirements.iter().map(|r| r.to_filter().ok()).collect();
        for (i, r) in self.requirements.iter().enumerate() {
            if let Some(j) = self.requirements[..i].iter().enumerate()
                .position(|(j, q)| q.ns == r.ns && q.name == r.name && filters[j] != filters[i])
            {
                return Some(format!(
                    "requirement [{i}] {}/{} is declared at [{j}] with a different filter — a node publishes one requirement per capability name (req/{{node}}/{}/{}), so only one filter would be seen; declare one [[requirement]] per name on a node",
                    r.ns, r.name, r.ns, r.name
                ));
            }
        }
        None
    }

    /// **Two `[[serve]]` sections of one `ns/name` whose serving settings differ**, named — `None` when there are none
    /// (the engineering review's bucket C, beside ER10's R21). A node holds one prompt skill per name, and its template
    /// and backend are the newest registration's, so while both sections' installs are live the newer section's
    /// `endpoint`, `model`, key, `max_tokens` and `temperature` would serve calls the older one declared. The settings
    /// compared are those; `while_live` is not one — two sections of one name with the same settings and two
    /// installs to wait for keep the skill while either is live. A stem's `Stem::start` refuses such a unit with this
    /// sentence; the loader does not (`wire-check` reads the file as shapes). Only field names are said, never a key.
    pub fn serve_settings_conflict(&self) -> Option<String> {
        let settings = |s: &ServeDecl| (
            s.endpoint.clone(), s.model.clone(), s.api_key.clone(), s.api_key_env.clone(), s.credential.clone(),
            s.max_tokens, s.temperature.map(f32::to_bits),
        );
        for (i, s) in self.serves.iter().enumerate() {
            if let Some(j) = self.serves[..i].iter().position(|t| t.ns == s.ns && t.name == s.name && settings(t) != settings(s)) {
                return Some(format!(
                    "[[serve]] [{i}] {}/{} is declared at [{j}] with different settings (endpoint, model, key, max_tokens or temperature) — a node serves one prompt skill per name, with the newest registration's template and backend, so one section's settings would answer the other's calls; give both sections the same settings, or different names",
                    s.ns, s.name
                ));
            }
        }
        None
    }

    /// Every refusal the loader makes, by name. Called by [`load_from_file`](Self::load_from_file)
    /// after parsing; call it yourself on a config built in code.
    pub fn validate(&self) -> Result<(), GossipError> {
        // Every (ns, name) the file would write as a key, and every group name (#613's review, finding 6).
        let named = self.capabilities.iter().map(|c| ("capability", c.ns.as_str(), c.name.as_str()))
            .chain(self.requirements.iter().map(|r| ("requirement", r.ns.as_str(), r.name.as_str())))
            .chain(self.groups.iter().flat_map(|g| g.provides.iter().map(|p| ("group.provides", p.ns.as_str(), p.name.as_str()))));
        for (section, ns, name) in named {
            if let Some(problem) = crate::capability::capability_name_problem(ns, name) {
                return Err(invalid(section, format!("{ns:?}/{name:?}: {problem}")));
            }
            if section != "requirement"
                && let Some(problem) = crate::capability::reserved_capability_namespace(ns)
            {
                return Err(invalid(section, format!("{ns:?}/{name:?}: {problem}")));
            }
        }
        for g in &self.groups {
            if let Some(problem) = crate::capability::capability_group_name_problem(&g.name) {
                return Err(invalid("group", format!("{:?}: {problem}", g.name)));
            }
        }
        for c in &self.capabilities {
            if !(1..=MAX_TIMER_PERIOD_SECS).contains(&c.ttl_secs) {
                return Err(invalid("capability", format!(
                    "{}/{}: ttl_secs = {} is outside 1..={MAX_TIMER_PERIOD_SECS} (it is the period the capability re-asserts at)",
                    c.ns, c.name, c.ttl_secs
                )));
            }
        }
        if let Some(p) = &self.principal
            && p.trim().is_empty()
        {
            return Err(invalid("principal", "must not be empty when present"));
        }
        // An unknown runtime is `wire-check`'s finding, by name, so a declaration directory reports every unit's
        // standing in one run; the loader refuses only the empty value, as it does for `principal`.
        if let Some(r) = &self.runtime
            && r.trim().is_empty()
        {
            return Err(invalid("runtime", "must not be empty when present"));
        }
        for (i, r) in self.requirements.iter().enumerate() {
            r.to_filter().map_err(|e| invalid("requirement", format!("[{i}] {}/{}: {e}", r.ns, r.name)))?;
        }
        for g in &self.groups {
            if g.name.trim().is_empty() {
                return Err(invalid("group", "a group needs a name"));
            }
            g.to_def().map_err(|e| invalid("group", e))?;
        }
        for l in &self.lanes {
            if l.name.trim().is_empty() {
                return Err(invalid("lane", "a lane needs a name"));
            }
        }
        for m in &self.mandates {
            if m.holder.trim().is_empty() || m.scope.trim().is_empty() {
                return Err(invalid("mandate", "holder and scope must not be empty"));
            }
            if m.operations.is_empty() {
                return Err(invalid("mandate", format!(
                    "{:?} over {:?} enumerates no operations — absence is denial, so it grants nothing",
                    m.holder, m.scope
                )));
            }
        }
        for r in &self.rules {
            if r.actor.is_empty() || r.operation.is_empty() || r.resource.is_empty() {
                return Err(invalid("rule", "actor, operation and resource must not be empty (use \"*\" for any)"));
            }
            // Refused where every reader loads the file, so `wire-check` and `test` agree (#680's review, finding 5).
            if r.requires_grant && r.requires_mandate.is_some() {
                return Err(invalid("rule", "requires_grant and requires_mandate are one or the other: a grant is a mandate in the grant: family"));
            }
            // I4, D-1: a rule cannot require a call: mandate.
            if let Some(why) = r.call_scope_required() {
                return Err(invalid("rule.requires_mandate", why));
            }
            // I7: a grade that does not exist, refused where every reader loads the file.
            if let Some(why) = r.unknown_grade() {
                return Err(invalid("rule.signed_with", why));
            }
            // Y5: an exposure rule is refused where every reader loads the file, by name.
            if let Some(Err(why)) = r.to_exposure_rule() {
                return Err(invalid("rule.exposure", why));
            }
        }
        if let Some(h) = &self.hosts {
            for k in &h.kinds {
                if !HOSTABLE_KINDS.contains(&k.as_str()) {
                    return Err(invalid("hosts.kinds", format!(
                        "unknown artifact kind {k:?} ({})",
                        HOSTABLE_KINDS.join(" | ")
                    )));
                }
            }
            if let Some(hr) = h.headroom
                && !(hr > 0.0 && hr <= 1.0)
            {
                return Err(invalid("hosts.headroom", format!("{hr} is outside (0, 1]")));
            }
            if h.fuel_per_call == Some(0) {
                return Err(invalid("hosts.fuel_per_call", "a budget of 0 stops every call before its first instruction"));
            }
            if h.operator_fuel_per_call == Some(0) {
                return Err(invalid("hosts.operator_fuel_per_call", "a budget of 0 stops every call before its first instruction"));
            }
            if h.call_deadline_ms == Some(0) {
                return Err(invalid("hosts.call_deadline_ms", "a deadline of 0 stops every call before its first instruction"));
            }
            if h.install_deadline_secs == Some(0) {
                return Err(invalid("hosts.install_deadline_secs", "a deadline of 0 fails every install before it starts"));
            }
            match h.memory_limit_bytes {
                Some(0) => return Err(invalid("hosts.memory_limit_bytes", "a memory limit of 0 admits no component's start-up")),
                Some(m) if m > MAX_HOSTED_MEMORY_LIMIT_BYTES => return Err(invalid(
                    "hosts.memory_limit_bytes",
                    format!("{m} is above 4 GiB ({MAX_HOSTED_MEMORY_LIMIT_BYTES}), the most a hosted component's memory cap may be (SR3: at most the wasm32 address space)"),
                )),
                _ => {}
            }
            if !h.operator_publishers.is_empty() && h.trusted_publishers.is_empty() {
                return Err(invalid(
                    "hosts.operator_publishers",
                    "names operator keys but hosts.trusted_publishers is empty: without provenance a signer is a claim, so nothing could tell an operator's entry from an agent's",
                ));
            }
            // #1086 (§252): every key in the four key-bearing fields is `ed25519:<64 hex>`, refused by field name
            // otherwise — the stem refuses such a key at start, so wire-check and every other loader must too. The
            // binding keys are parsed in `validate_publisher_namespaces`, after its white-space refusal.
            let mut trusted = Vec::with_capacity(h.trusted_publishers.len());
            for k in &h.trusted_publishers {
                trusted.push(parse_publisher_key("hosts.trusted_publishers", k)?);
            }
            for k in &h.trusted_reviewers {
                parse_publisher_key("hosts.trusted_reviewers", k)?;
            }
            for k in &h.operator_publishers {
                // #1086: compared as keys, as the stem and `admits_non_operator` read them — `ed25519:AB…` and
                // `ed25519:ab…` are one key (before, the raw strings were compared and two spellings were refused).
                if !trusted.contains(&parse_publisher_key("hosts.operator_publishers", k)?) {
                    return Err(invalid(
                        "hosts.operator_publishers",
                        format!("{k:?} is not in hosts.trusted_publishers (an operator key must be a trusted key)"),
                    ));
                }
            }
            validate_publisher_namespaces(h)?;
        }
        for (i, a) in self.activations.iter().enumerate() {
            let at = format!("[{i}] {}/{}", a.ns, a.name);
            // #644's review, finding 9: one `ns/name`, one activation — the hook dispatches by it and the
            // stem's egress accessors look it up by it.
            if self.activations[..i].iter().any(|b| b.ns == a.ns && b.name == a.name) {
                return Err(invalid("activation", format!("{at}: {}/{} is declared twice — one [[activation]] per capability", a.ns, a.name)));
            }
            if a.command.is_empty() {
                return Err(invalid("activation.command", format!("{at}: an activation with no command does nothing")));
            }
            if a.timeout_secs == Some(0) {
                return Err(invalid("activation.timeout_secs", format!("{at}: a timeout of 0 fails every activation")));
            }
            for p in ActivationDecl::placeholders(&a.command).into_iter().chain(ActivationDecl::placeholders(&a.probe)) {
                if !ACTIVATION_PLACEHOLDERS.contains(&p.as_str()) {
                    return Err(invalid("activation", format!("{at}: unknown placeholder {{{p}}} ({})", ACTIVATION_PLACEHOLDERS.join(" | "))));
                }
                if p == "rendered" && !a.resolve_artifact_refs {
                    return Err(invalid("activation", format!("{at}: {{rendered}} needs resolve_artifact_refs = true")));
                }
            }
            if !self.hosts.as_ref().is_some_and(|h| h.kinds.iter().any(|k| k == "blob")) {
                return Err(invalid("activation", format!("{at}: activations are for placed blobs, and this unit's [hosts] does not name the blob kind")));
            }
            if let Some(c) = &a.confine {
                c.check().map_err(|e| invalid("activation.confine", format!("{at}: {e}")))?;
            }
        }
        for (i, sv) in self.serves.iter().enumerate() {
            let at = format!("[{i}] {}/{}", sv.ns, sv.name);
            // A served skill is a prompt skill: its template key is `prompts/{ns}/{name}`, which a `/` (or an
            // empty part) would share with another pair — `register_prompt_skill` refuses it, so refuse it at
            // load rather than on every reconcile tick (#613's review, finding 5).
            // It also advertises `cap/{node}/{ns}/{name}`, so the reserved locality pair is refused with the rest
            // (#629's review, finding 2).
            if let Some(problem) = crate::capability::capability_name_problem(&sv.ns, &sv.name) {
                return Err(invalid("serve", format!("{at}: {problem} (a served skill is a prompt skill and a capability)")));
            }
            if sv.endpoint.trim().is_empty() || sv.model.trim().is_empty() {
                return Err(invalid("serve", format!("{at}: an endpoint and a model are both required")));
            }
            if [sv.api_key.is_some(), sv.api_key_env.is_some(), sv.credential.is_some()].into_iter().filter(|s| *s).count() > 1 {
                return Err(invalid("serve.api_key", format!("{at}: set one of api_key (a literal), api_key_env (a variable name) or credential (a binding name), not more")));
            }
            if let Some(c) = &sv.credential
                && (c.is_empty() || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')))
            {
                return Err(invalid("serve.credential", format!("{at}: credential {c:?} is not a binding name ([A-Za-z0-9._-]+)")));
            }
            if sv.api_key_env.as_deref().is_some_and(|v| v.trim().is_empty()) {
                return Err(invalid("serve.api_key_env", format!("{at}: api_key_env is empty — name the variable that holds the key")));
            }
            // ER37 (R14-08): the stem waits on the install by `ns`/`name` alone (`serve::is_live_here`), so a
            // qualifier here would narrow nothing; refused rather than read as a promise the stem does not keep.
            if let Some(w) = &sv.while_live
                && (w.schema_id.is_some() || !w.attrs.is_empty())
            {
                return Err(invalid("serve.while_live", format!(
                    "{at}: while_live names an install by ns and name only — the stem does not read its {}; remove it",
                    if w.schema_id.is_some() { "schema_id" } else { "attrs" }
                )));
            }
            if let Some(w) = &sv.while_live
                && w.ns == sv.ns
                && w.name == sv.name
            {
                return Err(invalid("serve.while_live", format!(
                    "{at}: the skill and the install it waits for share a capability key and would overwrite each other — name the install differently (e.g. `{}-deploy`)", sv.name
                )));
            }
        }
        for (i, p) in self.presence.iter().enumerate() {
            p.filter.to_filter().map_err(|e| invalid("presence", format!("[{i}]: {e}")))?;
            if p.min_providers == 0 {
                return Err(invalid("presence.min_providers", format!(
                    "[{i}] {}/{}: a floor of zero keeps nothing alive", p.filter.ns, p.filter.name
                )));
            }
            if let Some(max) = p.max_providers
                && max < p.min_providers
            {
                return Err(invalid("presence.max_providers", format!(
                    "[{i}] {}/{}: ceiling {max} is below floor {}", p.filter.ns, p.filter.name, p.min_providers
                )));
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for (i, sc) in self.schedules.iter().enumerate() {
            let at = format!("[{i}] {:?}", sc.id);
            if let Some(problem) = crate::schedule::id_problem(&sc.id) {
                return Err(invalid("schedule.id", format!("{at}: {problem}")));
            }
            if !ids.insert(sc.id.as_str()) {
                return Err(invalid("schedule.id", format!("{at}: another [[schedule]] in this file has the same id, and one id is one run per slot")));
            }
            if !(1..=MAX_SCHEDULE_PERIOD_SECS).contains(&sc.period_secs) {
                return Err(invalid("schedule.period_secs", format!(
                    "{at}: {} is outside 1..={MAX_SCHEDULE_PERIOD_SECS} (a period and a phase, no calendar)", sc.period_secs
                )));
            }
            if sc.phase_secs >= sc.period_secs {
                return Err(invalid("schedule.phase_secs", format!(
                    "{at}: {} is not below the period {} — a phase is where in the period a slot starts", sc.phase_secs, sc.period_secs
                )));
            }
            if let Some(problem) = crate::capability::capability_name_problem(&sc.holders.ns, &sc.holders.name) {
                return Err(invalid("schedule.holders", format!("{at}: {:?}/{:?}: {problem}", sc.holders.ns, sc.holders.name)));
            }
            if sc.holders.ranking.is_some() {
                return Err(invalid("schedule.holders", format!("{at}: a ranking means nothing here — the holder is the rendezvous winner, never the best-ranked host")));
            }
            sc.holders.to_filter().map_err(|e| invalid("schedule.holders", format!("{at}: {e}")))?;
        }
        // Last, so every other `[hosts]` refusal keeps its own name: a hosting unit with no
        // provenance policy. An empty trusted list is not "provenance not required" — it is "any
        // entry any peer publishes installs here", and the 2.18.1 rule is that a setting a node
        // cannot be seen to mean is refused at start rather than run silently.
        if let Some(h) = &self.hosts {
            if h.accept_unsigned && !h.trusted_publishers.is_empty() {
                return Err(invalid(
                    "hosts.accept_unsigned",
                    "is set beside a non-empty hosts.trusted_publishers: one names the policy — list the keys, or accept unsigned entries, not both",
                ));
            }
            if h.trusted_publishers.is_empty() && !h.accept_unsigned {
                return Err(invalid(
                    "hosts.trusted_publishers",
                    "is empty: with no publisher key, any entry any peer gossips installs here with no provenance — list the keys this host installs from, or set hosts.accept_unsigned = true to run that way on purpose",
                ));
            }
        }
        Ok(())
    }
}

impl NodeCapabilityConfig {
    /// Loads and parses a TOML capability config file.
    ///
    /// The file uses the `[[capability]]` array-of-tables format described in
    /// the module documentation.
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, GossipError> {
        let s = std::fs::read_to_string(path).map_err(GossipError::Io)?;
        Self::from_toml_str(&s)
    }

    /// Parse and [`validate`](Self::validate) a unit file's text.
    pub fn from_toml_str(s: &str) -> Result<Self, GossipError> {
        let cfg: Self = toml::from_str(s).map_err(GossipError::Toml)?;
        cfg.validate()?;
        Ok(cfg)
    }
}

impl CapabilityProbeEntry {
    /// What a unit file naming only the required keys parses to: no probe URL, so always alive.
    pub fn new(ns: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            ns: ns.into(),
            name: name.into(),
            probe_url: None,
            probe_timeout_secs: default_probe_timeout_secs(),
            ttl_secs: default_ttl_secs(),
            attrs: BTreeMap::new(),
            schema_id: None,
        }
    }

    /// The [`Capability`] this entry advertises once its probe passes — the
    /// declared offer the offline check (W2) matches requirements against.
    pub fn build_capability_public(&self) -> crate::Capability {
        let mut cap = crate::Capability::new(self.ns.as_str(), self.name.as_str());
        for (k, v) in &self.attrs {
            cap = cap.with(k.as_str(), v.clone().into());
        }
        if let Some(sid) = &self.schema_id {
            cap = cap.with_schema_id(sid.as_str());
        }
        cap
    }

    #[cfg(feature = "gateway")]
    pub(crate) fn build_capability(&self) -> Capability {
        self.build_capability_public()
    }

    #[cfg(feature = "gateway")]
    pub(crate) async fn passes_probe(
        &self,
        client: &reqwest::Client,
        egress: &crate::config::EgressPolicy,
    ) -> bool {
        let Some(url) = &self.probe_url else { return true };
        // WS3 egress gate: a probe is an outbound reach the node *chooses*.
        if !egress.permits_url(url) {
            tracing::warn!(url = %url, "capability probe blocked by egress policy");
            return false;
        }
        client
            .get(url)
            .timeout(Duration::from_secs(self.probe_timeout_secs))
            .send().await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }
}

// ── Probe events ──────────────────────────────────────────────────────────────

/// Emitted by [`run_capability_probes`] whenever a capability transitions
/// between live and tombstoned.
pub struct ProbeEvent {
    /// Namespace of the capability that changed state.
    pub ns:    String,
    /// Name of the capability that changed state.
    pub name:  String,
    /// New state.
    pub state: ProbeState,
}

/// Whether the probe passed or failed.
pub enum ProbeState {
    /// Probe passed — capability is advertised on the mesh.
    Up,
    /// Probe failed — capability handle dropped (KV tombstoned).
    Down,
}

// ── Probe loop ────────────────────────────────────────────────────────────────

#[cfg(feature = "gateway")]
const HEALTH_INTERVAL_SECS: u64 = 10;

/// Runs the probe-and-advertise loop for all entries in `config`.
///
/// For each entry the loop:
/// - Probes the declared URL immediately on startup (always-alive when no URL).
/// - Calls [`CapabilitiesHandle::advertise_capability`](crate::CapabilitiesHandle::advertise_capability) and fires
///   `on_event(ProbeEvent { state: Up })` when the probe passes.
/// - Re-probes every 10 s; drops the [`CapabilityReg`] (tombstoning the
///   KV entry) and fires `on_event(ProbeEvent { state: Down })` on failure.
/// - Re-advertises and fires `Up` on the next successful probe after a failure.
///
/// **`pause_flag`** — when set to `true` (e.g. by a manifest control watcher),
/// the loop drops all active handles (tombstoning their KV entries) and skips
/// re-advertisement until the flag is cleared.  On clearance the next iteration
/// runs a full probe pass and re-advertises any capabilities whose probes pass.
/// Pass `Arc::new(AtomicBool::new(false))` for normal always-on operation.
///
/// `on_event` is called synchronously within the probe loop — keep it cheap
/// (e.g., push to a channel or append to a `Mutex<Vec>`). It must be `Send`
/// since the loop runs inside a `tokio::spawn`.
///
/// This function never returns. Call it inside `tokio::spawn`:
///
/// ```no_run
/// # use std::sync::{Arc, atomic::AtomicBool};
/// # use mycelium::{GossipAgent, GossipConfig, NodeId, NodeCapabilityConfig, ProbeState, run_capability_probes};
/// # let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", 7000).unwrap(), GossipConfig::default()));
/// # let config = NodeCapabilityConfig::default();
/// # let pause_flag = Arc::new(AtomicBool::new(false));
/// tokio::spawn(run_capability_probes(agent, config, pause_flag, |e| {
///     println!("{}/{} is {}", e.ns, e.name,
///              if matches!(e.state, ProbeState::Up) { "up" } else { "down" });
/// }));
/// ```
#[cfg(feature = "gateway")]
pub async fn run_capability_probes<F>(
    agent:      Arc<GossipAgent>,
    config:     NodeCapabilityConfig,
    pause_flag: Arc<AtomicBool>,
    on_event:   F,
) where
    F: Fn(ProbeEvent) + Send + 'static,
{
    // Probe URLs are gated one by one; redirects are re-checked against the same policy
    // (realignment repairs R3).
    let client = crate::agent::egress_client::build_or_none(
        crate::agent::egress_client::with_policy(agent.egress_policy()),
    );
    let n = config.capabilities.len();
    let mut handles: Vec<Option<CapabilityReg>> = (0..n).map(|_| None).collect();

    // ── Initial probe pass ────────────────────────────────────────────────────
    if !pause_flag.load(Ordering::Relaxed) {
        for (i, entry) in config.capabilities.iter().enumerate() {
            if entry.passes_probe(&client, agent.egress_policy()).await {
                handles[i] = Some(agent.capabilities().advertise_capability(
                    entry.build_capability(),
                    Duration::from_secs(entry.ttl_secs),
                ));
                tracing::info!(ns = %entry.ns, name = %entry.name, "capability up");
                on_event(ProbeEvent {
                    ns: entry.ns.clone(), name: entry.name.clone(), state: ProbeState::Up,
                });
            } else {
                tracing::warn!(
                    ns = %entry.ns, name = %entry.name,
                    probe_url = ?entry.probe_url,
                    "capability probe failed — will retry every {HEALTH_INTERVAL_SECS}s",
                );
                on_event(ProbeEvent {
                    ns: entry.ns.clone(), name: entry.name.clone(), state: ProbeState::Down,
                });
            }
        }
    }

    // ── Health loop ───────────────────────────────────────────────────────────
    loop {
        tokio::time::sleep(Duration::from_secs(HEALTH_INTERVAL_SECS)).await;

        if pause_flag.load(Ordering::Relaxed) {
            // Paused: tombstone all live handles.
            for (i, entry) in config.capabilities.iter().enumerate() {
                if handles[i].is_some() {
                    handles[i] = None;
                    tracing::info!(ns = %entry.ns, name = %entry.name,
                                   "capability paused — tombstoned");
                    on_event(ProbeEvent {
                        ns: entry.ns.clone(), name: entry.name.clone(), state: ProbeState::Down,
                    });
                }
            }
            continue;
        }

        for (i, entry) in config.capabilities.iter().enumerate() {
            let was_up = handles[i].is_some();
            let is_up  = entry.passes_probe(&client, agent.egress_policy()).await;

            match (was_up, is_up) {
                (true, false) => {
                    handles[i] = None;
                    tracing::warn!(ns = %entry.ns, name = %entry.name,
                                   "capability probe failed — tombstoned");
                    on_event(ProbeEvent {
                        ns: entry.ns.clone(), name: entry.name.clone(), state: ProbeState::Down,
                    });
                }
                (false, true) => {
                    handles[i] = Some(agent.capabilities().advertise_capability(
                        entry.build_capability(),
                        Duration::from_secs(entry.ttl_secs),
                    ));
                    tracing::info!(ns = %entry.ns, name = %entry.name,
                                   "capability recovered — re-advertised");
                    on_event(ProbeEvent {
                        ns: entry.ns.clone(), name: entry.name.clone(), state: ProbeState::Up,
                    });
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod unit_file_tests {
    use super::*;
    use crate::Capability;

    /// The three shipped `[[capability]]`-only files load exactly as before: the same entries,
    /// and every new section empty. This is the pin that says the format grew without moving.
    #[test]
    fn existing_capability_files_load_unchanged() {
        for (file, ns, name, ttl) in [
            ("examples/node_n0.toml", "data", "realtime", 60),
            ("examples/node_n1.toml", "", "", 0),
            ("examples/node_n2.toml", "", "", 0),
        ] {
            let cfg = NodeCapabilityConfig::load_from_file(file).unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(!cfg.capabilities.is_empty(), "{file} declares capabilities");
            if !ns.is_empty() {
                let e = &cfg.capabilities[0];
                assert_eq!((e.ns.as_str(), e.name.as_str(), e.ttl_secs), (ns, name, ttl));
            }
            assert!(cfg.principal.is_none() && cfg.requirements.is_empty() && cfg.groups.is_empty()
                && cfg.lanes.is_empty() && cfg.mandates.is_empty() && cfg.rules.is_empty()
                && cfg.hosts.is_none() && cfg.presence.is_empty(), "{file}: no new section appears from nowhere");
        }
    }

    const PLAN_EXAMPLE: &str = r#"
principal = "planner"

[[capability]]
ns = "plan"
name = "route"
ttl_secs = 30
  [capability.attrs]
  region = "north"
  engine = { version = "2.1.0" }

[[requirement]]
ns = "llm"
name = "inference"
schema_id = "llm.inference.v2"
  [requirement.attrs]
  model = "llama3.2"
  context = { gte = 8192 }
  [requirement.ranking]
  attribute = "context"
  order = "descending"

[[group]]
name = "routers"
  [group.filter]
  ns = "plan"
  name = "route"
  [[group.provides]]
  ns = "plan"
  name = "routing"
  [[group.requires]]
  ns = "data"
  name = "realtime"

[[lane]]
name = "stage-b"
role = "consumes"

[[mandate]]
holder = "planner"
scope = "routers"
operations = ["plan.route", "plan.reroute"]

[[rule]]
actor = "planner"
operation = "plan.route"
resource = "*"
requires_mandate = "routers"
  [rule.requires_values]
  region = "north"

[hosts]
kinds = ["wasm-component", "blob"]
install_budget_bytes = 8589934592
headroom = 0.8
trusted_publishers = ["ed25519:3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f3f"]
placement_root = "/var/lib/mycelium/artifacts"

[[presence]]
ns = "route"
name = "optimize"
min_providers = 2
max_providers = 4
"#;

    /// **R21, two editions (ER10):** a unit that requires one capability under two different filters is named, in
    /// both declaration orders — the sentence a stem and `units/declare` refuse it with, since a node publishes one
    /// requirement record per name. The loader still loads it (`wire-check` reads it as shapes). The same filter twice
    /// is one requirement; distinct names are not a conflict. Seen failing first: no such check existed, and a stem
    /// declared both editions.
    #[test]
    fn two_editions_of_one_requirement_are_named_for_the_declaring_doors() {
        let req = |schema: &str| format!("[[requirement]]\nns = \"library\"\nname = \"hours\"\nschema_id = \"{schema}\"\n");
        for (a, b) in [("v1", "v2"), ("v2", "v1")] {
            let cfg = NodeCapabilityConfig::from_toml_str(&format!("{}{}", req(a), req(b))).expect("the loader loads it");
            let why = cfg.requirement_filters_conflict().unwrap_or_else(|| panic!("{a}/{b}: two editions of library/hours not named"));
            assert!(why.contains("library/hours") && why.contains("different filter"), "{a}/{b}: {why}");
        }
        let same = NodeCapabilityConfig::from_toml_str(&format!("{}{}", req("v1"), req("v1"))).unwrap();
        assert_eq!(same.requirement_filters_conflict(), None, "the same filter twice is one requirement");
        let distinct = NodeCapabilityConfig::from_toml_str(&format!("{}[[requirement]]\nns = \"library\"\nname = \"missing\"\n", req("v1"))).unwrap();
        assert_eq!(distinct.requirement_filters_conflict(), None, "distinct names");
    }

    /// Bucket C (beside R21): **two `[[serve]]` sections of one name whose settings differ are named** for the declaring
    /// door, in both orders; the same settings with two installs to wait for are not a conflict, and neither are two
    /// names. Seen failing first: no such check existed, and the newer section's `max_tokens` and `temperature` served
    /// both.
    #[test]
    fn two_serve_sections_of_one_name_with_different_settings_are_named() {
        let serve = |max_tokens: u32, while_live: &str| format!(
            "[[serve]]\nname = \"chat\"\nendpoint = \"http://127.0.0.1:1/v1\"\nmodel = \"m\"\nmax_tokens = {max_tokens}\nwhile_live = {{ ns = \"llm\", name = \"{while_live}\" }}\n");
        for (a, b) in [(256, 1024), (1024, 256)] {
            let cfg = NodeCapabilityConfig::from_toml_str(&format!("{}{}", serve(a, "weights-a"), serve(b, "weights-b"))).expect("the loader loads it");
            let why = cfg.serve_settings_conflict().unwrap_or_else(|| panic!("{a}/{b}: two settings of llm/chat not named"));
            assert!(why.contains("llm/chat") && why.contains("different settings"), "{a}/{b}: {why}");
        }
        let same = NodeCapabilityConfig::from_toml_str(&format!("{}{}", serve(256, "weights-a"), serve(256, "weights-b"))).unwrap();
        assert_eq!(same.serve_settings_conflict(), None, "the same settings with two installs to wait for");
        let other = serve(1024, "weights-b").replace("name = \"chat\"", "name = \"chat-long\"");
        let distinct = NodeCapabilityConfig::from_toml_str(&format!("{}{}", serve(256, "weights-a"), other)).unwrap();
        assert_eq!(distinct.serve_settings_conflict(), None, "distinct names");
    }

    /// The plan's §3 example loads, and its requirement — through `CapFilter::matches`, the
    /// mesh's own rule — accepts the capability it names and refuses the ones it does not.
    #[test]
    fn the_plan_example_loads_and_its_filters_match_with_the_mesh_rule() {
        let cfg = NodeCapabilityConfig::from_toml_str(PLAN_EXAMPLE).expect("loads");
        assert_eq!(cfg.principal.as_deref(), Some("planner"));

        // A Version attribute in a capability's attrs is a Version, not Text.
        let cap = cfg.capabilities[0].build_capability_public();
        assert_eq!(cap.attributes.get("engine"), Some(&CapValue::Version([2, 1, 0])));
        assert_eq!(cap.attributes.get("region"), Some(&CapValue::Text("north".into())));

        let req = cfg.requirements[0].to_filter().unwrap();
        let offered = Capability::new("llm", "inference")
            .with("model", CapValue::Text("llama3.2".into()))
            .with("context", CapValue::Integer(8192))
            .with_schema_id("llm.inference.v2");
        assert!(req.matches(&offered), "the plan's requirement binds the capability it names");
        assert!(!req.matches(&offered.clone().with("context", CapValue::Integer(4096))), "gte refuses a smaller context");
        assert!(!req.matches(&Capability::new("llm", "inference")
            .with("model", CapValue::Text("llama3.2".into()))
            .with("context", CapValue::Integer(8192))
            .with_schema_id("llm.inference.v1")), "the schema id is exact");
        assert_eq!(req.ranking.as_ref().map(|r| (r.attribute.as_ref(), r.order)), Some(("context", RankingOrder::Descending)));

        let def = cfg.groups[0].to_def().unwrap();
        assert_eq!(def.provides[0].name.as_ref(), "routing");
        assert_eq!(def.requires[0].namespace.as_ref(), "data");
        assert!(def.filter.matches(&Capability::new("plan", "route")));

        assert_eq!((cfg.lanes[0].name.as_str(), cfg.lanes[0].role), ("stage-b", LaneRole::Consumes));
        assert!(cfg.mandates[0].permits("plan.reroute") && !cfg.mandates[0].permits("plan.delete"));
        let hosts = cfg.hosts.as_ref().unwrap();
        assert!(hosts.can_host("blob", 1 << 30) && !hosts.can_host("blob", 1 << 34) && !hosts.can_host("native", 1));
        assert_eq!((cfg.presence[0].min_providers, cfg.presence[0].max_providers), (2, Some(4)));
        assert!(cfg.presence[0].filter.to_filter().unwrap().matches(&Capability::new("route", "optimize")));
        #[cfg(all(feature = "gateway", feature = "tls"))]
        {
            let rule = cfg.rules[0].to_rule().unwrap();
            assert_eq!(rule.requires_mandate.as_deref(), Some("routers"));
            assert_eq!(rule.requires_values[0], ("region".to_string(), serde_json::json!("north")));
        }
    }

    /// `requires_grant = true` is the grant family's shorthand (adopter-surface X3, fourth PR); with
    /// `requires_mandate` beside it the rule is refused; a key the rule does not have is refused by name, as a
    /// `[[mandate]]`'s is — a misspelt requirement would otherwise admit without one.
    /// Identity-and-lifecycle I4 (exit 15, D-1, D-2): `cancellable = true` is an allowance's key and reaches the
    /// evaluator's rule; `requires_mandate` naming a `call:` scope is refused by name where every reader loads the
    /// file and at `to_rule` — a `call:` mandate is never authority a rule can require; and an exposure rule carries
    /// no `cancellable`. A file without the key serialises without it. Seen failing first: with the two refusals
    /// taken out, `call:*` validates and loads.
    #[test]
    fn a_cancellable_rule_and_a_rule_that_would_require_a_call_mandate() {
        let rule = "[[rule]]\nactor = \"*\"\noperation = \"tools/call\"\nresource = \"tool:restock\"\n";
        let cfg: NodeCapabilityConfig = toml::from_str(&format!("{rule}cancellable = true\n")).unwrap();
        assert!(cfg.rules[0].cancellable);
        cfg.validate().unwrap();
        let plain: NodeCapabilityConfig = toml::from_str(rule).unwrap();
        assert!(!plain.rules[0].cancellable);
        assert!(!toml::to_string(&plain.rules[0]).unwrap().contains("cancellable"), "absent when false");
        #[cfg(all(feature = "gateway", feature = "tls"))]
        assert!(cfg.rules[0].to_rule().unwrap().cancellable && !plain.rules[0].to_rule().unwrap().cancellable);
        for scope in ["call:*", "call:c1"] {
            let bad: NodeCapabilityConfig = toml::from_str(&format!("{rule}requires_mandate = \"{scope}\"\n")).unwrap();
            let err = bad.validate().unwrap_err().to_string();
            assert!(err.contains("requires_mandate") && err.contains("call: scope") && err.contains("cancellable = true"), "{err}");
            #[cfg(all(feature = "gateway", feature = "tls"))]
            assert!(bad.rules[0].to_rule().unwrap_err().contains("call: scope"));
        }
        #[cfg(feature = "tls")]
        assert_eq!(crate::mandate::grant::CALL_SCOPE_PREFIX, "call:", "the prefix `call_scope_required` tests for");
        let exposure: NodeCapabilityConfig = toml::from_str(&format!("{rule}cancellable = true\n[rule.exposure]\nmax_unresolved = 1\n")).unwrap();
        let err = exposure.validate().unwrap_err().to_string();
        assert!(err.contains("`cancellable` belongs to an allowance"), "{err}");
    }

    /// Identity-and-lifecycle I7 (exit 15): `signed_with` is an allowance's key — the grades the rule accepts for a
    /// signed grant decision — and reaches the evaluator's rule; a grade that does not exist is refused by name where
    /// the file is validated and where the rule is built; an exposure rule carries none; a file without the key
    /// serialises without it. The grades it may name are `service` and the consent grades. Seen failing first with
    /// the unknown-grade refusal removed (`"ttty"` loaded as a rule that applies to no decision).
    #[test]
    fn a_rule_naming_the_grades_it_accepts() {
        let rule = "[[rule]]\nactor = \"consent:fleet/richard\"\noperation = \"grant.issue\"\nresource = \"tool:x\"\n";
        let cfg: NodeCapabilityConfig = toml::from_str(&format!("{rule}signed_with = [\"os_presence(macos, unbound)\", \"tty\"]\n")).unwrap();
        assert_eq!(cfg.rules[0].signed_with, ["os_presence(macos, unbound)", "tty"]);
        cfg.validate().expect("known grades");
        let plain: NodeCapabilityConfig = toml::from_str(rule).unwrap();
        assert!(plain.rules[0].signed_with.is_empty());
        assert!(!toml::to_string(&plain.rules[0]).unwrap().contains("signed_with"), "absent when empty");
        let misspelt: NodeCapabilityConfig = toml::from_str(&format!("{rule}signed_with = [\"ttty\"]\n")).unwrap();
        let err = misspelt.validate().unwrap_err().to_string();
        assert!(err.contains("signed_with") && err.contains("ttty"), "{err}");
        let exposure: NodeCapabilityConfig = toml::from_str(&format!("{rule}signed_with = [\"tty\"]\n[rule.exposure]\nmax_unresolved = 1\n")).unwrap();
        let err = exposure.rules[0].to_exposure_rule().unwrap().unwrap_err();
        assert!(err.contains("`signed_with` belongs to an allowance"), "{err}");
        #[cfg(feature = "tls")]
        assert_eq!(
            RuleDecl::SIGNED_WITH_GRADES.to_vec(),
            std::iter::once("service").chain(mycelium_core::tls::ConsentGrade::ALL.iter().map(|g| g.as_str())).collect::<Vec<_>>(),
            "the unit file's grades are `service` and the consent grades"
        );
        #[cfg(all(feature = "gateway", feature = "tls"))]
        {
            assert_eq!(cfg.rules[0].to_rule().unwrap().signed_with, ["os_presence(macos, unbound)", "tty"]);
            assert!(plain.rules[0].to_rule().unwrap().signed_with.is_empty());
            assert!(misspelt.rules[0].to_rule().unwrap_err().contains("ttty"));
            // `RuleDecl::new` is the three-key rule a file parses to (#810's review, finding 6).
            let built = RuleDecl::new("consent:fleet/richard", "grant.issue", "tool:x");
            assert_eq!(toml::to_string(&built).unwrap(), toml::to_string(&plain.rules[0]).unwrap());
        }
    }

    #[test]
    fn a_rule_requiring_a_grant_and_an_unknown_rule_key() {
        let cfg: NodeCapabilityConfig = toml::from_str("[[rule]]\nactor = \"purchaser\"\noperation = \"tools/call\"\nresource = \"tool:purchase.approve\"\nrequires_grant = true\n").unwrap();
        assert!(cfg.rules[0].requires_grant);
        #[cfg(all(feature = "gateway", feature = "tls"))]
        {
            let rule = cfg.rules[0].to_rule().unwrap();
            assert_eq!(rule.requires_mandate.as_deref(), Some("grant:*"));
            let both: NodeCapabilityConfig = toml::from_str("[[rule]]\nactor = \"p\"\noperation = \"tools/call\"\nresource = \"tool:x\"\nrequires_grant = true\nrequires_mandate = \"petty-cash\"\n").unwrap();
            let err = both.rules[0].to_rule().unwrap_err();
            assert!(err.contains("one or the other"), "{err}");
        }
        let typo = toml::from_str::<NodeCapabilityConfig>("[[rule]]\nactor = \"p\"\noperation = \"tools/call\"\nresource = \"tool:x\"\nrequires_grnat = true\n").unwrap_err().to_string();
        assert!(typo.contains("requires_grnat"), "{typo}");
        let typo = toml::from_str::<NodeCapabilityConfig>("[[mandate]]\nholder = \"p\"\nscope = \"s\"\noperations = []\nholders = [\"q\"]\n").unwrap_err().to_string();
        assert!(typo.contains("holders"), "{typo}");
        // The one reading of "may issue": `*` is any operation and any resource; a `@node` suffix is not matched.
        let rule = |op: &str, res: &str| RuleDecl::new("t", op, res);
        assert!(rule("grant.issue", "tool:x").admits_grant_issue_for("tool:x"));
        assert!(rule("*", "*").admits_grant_issue_for("tool:x"));
        assert!(rule("grant.issue", "tool:x").admits_grant_issue_for("tool:x@127.0.0.1:1"));
        assert!(rule("grant.issue", "tool:x@127.0.0.1:1").admits_grant_issue_for("tool:x"));
        assert!(!rule("grant.issue", "tool:y").admits_grant_issue_for("tool:x"));
        assert!(!rule("grant.revoke", "*").admits_grant_issue_for("tool:x"));
        // A contradictory rule is refused at load, by every reader.
        let both = NodeCapabilityConfig::from_toml_str("[[rule]]\nactor = \"p\"\noperation = \"tools/call\"\nresource = \"tool:x\"\nrequires_grant = true\nrequires_mandate = \"petty-cash\"\n").unwrap_err().to_string();
        assert!(both.contains("one or the other"), "{both}");
    }

    /// The unit-file example in this module's doc is the one most readers copy, so it must be a
    /// file the loader accepts: parse the first fenced block after "## The unit file" and
    /// validate it.
    #[test]
    fn the_module_doc_unit_file_example_loads() {
        let src = include_str!("capability_config.rs");
        let doc: Vec<&str> = src
            .lines()
            .take_while(|l| l.starts_with("//!"))
            .map(|l| l.strip_prefix("//! ").or_else(|| l.strip_prefix("//!")).unwrap_or(l))
            .collect();
        let start = doc.iter().position(|l| l.starts_with("## The unit file")).expect("unit-file section");
        let open = start + doc[start..].iter().position(|l| l.trim() == "```toml").expect("a toml fence");
        let close = open + 1 + doc[open + 1..].iter().position(|l| l.trim() == "```").expect("a closing fence");
        let block = doc[open + 1..close].join("\n");
        let cfg = NodeCapabilityConfig::from_toml_str(&block)
            .unwrap_or_else(|e| panic!("the module doc's unit-file example must load: {e}\n{block}"));
        cfg.validate().expect("and validate");
        assert!(cfg.principal.is_some() && !cfg.groups.is_empty() && !cfg.rules.is_empty());
        assert!(!cfg.activations.is_empty() && !cfg.serves.is_empty() && !cfg.presence.is_empty());
        assert_eq!(cfg.groups[0].provides.len(), 1);
        assert_eq!(cfg.groups[0].requires.len(), 1);
    }

    fn refused(toml: &str) -> String {
        match NodeCapabilityConfig::from_toml_str(toml) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("must be refused:\n{toml}"),
        }
    }

    /// **ER37 (R14-08): a key the stem would ignore is refused, by name** — an unknown key in a `[[serve]]`, in its
    /// `while_live`, in a `[[group.provides]]` and in an artifact description's `[provides]` (the three readers of
    /// `CapDecl`), and a `while_live` qualifier: the stem waits on `ns`/`name` alone (`mycelium-wasm-host`'s
    /// `serve::is_live_here`), so a `schema_id` or `attrs` there narrowed nothing. The well-formed shapes still load.
    #[test]
    fn keys_and_qualifiers_the_stem_ignores_are_refused() {
        let serve = "[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\n";
        let e = refused(&format!("{serve}max_token = 64\n"));
        assert!(e.contains("max_token"), "an unknown [[serve]] key: {e}");
        let e = refused(&format!("{serve}[serve.while_live]\nns = \"llm\"\nname = \"m-deploy\"\nnmae = \"x\"\n"));
        assert!(e.contains("nmae"), "an unknown while_live key: {e}");
        let e = refused(&format!("{serve}[serve.while_live]\nns = \"llm\"\nname = \"m-deploy\"\nschema_id = \"s\"\n"));
        assert!(e.contains("serve.while_live") && e.contains("schema_id"), "a while_live schema_id: {e}");
        let e = refused(&format!("{serve}[serve.while_live]\nns = \"llm\"\nname = \"m-deploy\"\n[serve.while_live.attrs]\nregion = \"eu\"\n"));
        assert!(e.contains("serve.while_live") && e.contains("attrs"), "while_live attrs: {e}");
        NodeCapabilityConfig::from_toml_str(&format!("{serve}[serve.while_live]\nns = \"llm\"\nname = \"m-deploy\"\n"))
            .expect("ns and name alone load");

        let group = "[[group]]\nname = \"g\"\n[group.filter]\nns = \"a\"\nname = \"b\"\n[[group.provides]]\nns = \"a\"\nname = \"pool\"\n";
        let e = refused(&format!("{group}atrs = {{ region = \"eu\" }}\n"));
        assert!(e.contains("atrs"), "an unknown group.provides key: {e}");
        NodeCapabilityConfig::from_toml_str(&format!("{group}attrs = {{ region = \"eu\" }}\n")).expect("attrs load");

        let artifact = "kind = \"blob\"\n[provides]\nns = \"a\"\nname = \"b\"\n";
        let e = crate::wire_check::ArtifactDescription::from_toml_str(&format!("{artifact}schema = \"s\"\n"))
            .expect_err("an unknown [provides] key")
            .to_string();
        assert!(e.contains("schema"), "{e}");
        crate::wire_check::ArtifactDescription::from_toml_str(&format!("{artifact}schema_id = \"s\"\n")).expect("schema_id loads");
    }

    /// ER37's follow-up (#975's *Not built*): every remaining unit-file section refuses an unknown key by name, as
    /// `[[serve]]` and the capability tables do — a misspelt key otherwise loads as absent, and in `[hosts]` and
    /// `[[presence]]` absent is fail-open (an unbounded budget, unmetered agent components, an uncapped band). Each
    /// misspelling is beside the well-formed key, which still loads.
    #[test]
    fn hosts_refuses_an_unknown_key() {
        let key = format!("ed25519:{}", "ab".repeat(32));
        let hosts = format!("[hosts]\nkinds = [\"blob\"]\ntrusted_publishers = [\"{key}\"]\n");
        // `[hosts]`: every field misspelt is refused; each spelt right loads.
        for (typo, right) in [
            ("install_budget_byte = 10", "install_budget_bytes = 10"),
            ("fuel_per_cal = 10", "fuel_per_call = 10"),
            ("headrom = 0.1", "headroom = 0.1"),
            ("trusted_publisher = []", "placement_root = \"/var/lib/m\""),
            ("placment_root = \"/var/lib/m\"", "placement_root = \"/var/lib/n\""),
            (&format!("operator_publisher = [\"{key}\"]"), &format!("operator_publishers = [\"{key}\"]")),
            ("operator_fuel_per_cal = 10", "operator_fuel_per_call = 10"),
            ("call_deadline = 10", "call_deadline_ms = 10"),
            ("install_deadline = 10", "install_deadline_secs = 10"),
            ("memory_limit = 10", "memory_limit_bytes = 10"),
            (&format!("trusted_reviewer = [\"{key}\"]"), &format!("trusted_reviewers = [\"{key}\"]")),
            ("kind = [\"blob\"]", "kinds = [\"blob\", \"wasm-component\"]"),
        ] {
            let typo_key = typo.split(' ').next().unwrap();
            let e = refused(&format!("{hosts}{typo}\n"));
            assert!(e.contains(&format!("unknown field `{typo_key}`")), "[hosts] {typo_key}: {e}");
            let kinds = if right.starts_with("kinds") { "" } else { "kinds = [\"blob\"]\n" };
            NodeCapabilityConfig::from_toml_str(&format!("[hosts]\n{kinds}trusted_publishers = [\"{key}\"]\n{right}\n"))
                .unwrap_or_else(|e| panic!("[hosts] {right}: {e}"));
        }
        let e = refused("[hosts]\nkinds = [\"blob\"]\naccept_unsiged = true\n");
        assert!(e.contains("unknown field `accept_unsiged`"), "{e}");
    }

    #[test]
    fn presence_refuses_an_unknown_key() {
        // `[[presence]]` flattens its filter, so serde's own refusal cannot see it: a manual check does.
        let presence = "[[presence]]\nns = \"data\"\nname = \"weights\"\nmin_providers = 1\n";
        let e = refused(&format!("{presence}max_provider = 3\n"));
        assert!(e.contains("unknown field `max_provider`"), "[[presence]] max_provider: {e}");
        let e = refused(&format!("{presence}schema = \"s\"\n"));
        assert!(e.contains("unknown field `schema`"), "[[presence]] schema: {e}");
        let e = refused(&format!("{presence}[presence.ranking]\nattribute = \"x\"\norder = \"ascending\"\nordre = \"x\"\n"));
        assert!(e.contains("unknown field `ordre`"), "[[presence]] ranking: {e}");
        let p = NodeCapabilityConfig::from_toml_str(&format!(
            "{presence}max_providers = 3\nschema_id = \"s\"\n[presence.attrs]\nregion = \"eu\"\n[presence.ranking]\nattribute = \"x\"\norder = \"ascending\"\n"
        ))
        .expect("every [[presence]] key loads");
        assert_eq!((p.presence[0].min_providers, p.presence[0].max_providers), (1, Some(3)));
        assert_eq!(p.presence[0].filter.schema_id.as_deref(), Some("s"));
        assert!(p.presence[0].filter.attrs.contains_key("region") && p.presence[0].filter.ranking.is_some());
    }

    #[test]
    fn capability_refuses_an_unknown_key() {
        let cap = "[[capability]]\nns = \"a\"\nname = \"b\"\n";
        let e = refused(&format!("{cap}ttl_sec = 10\n"));
        assert!(e.contains("unknown field `ttl_sec`"), "[[capability]]: {e}");
        NodeCapabilityConfig::from_toml_str(&format!(
            "{cap}ttl_secs = 10\nprobe_url = \"http://x/\"\nprobe_timeout_secs = 2\nschema_id = \"s\"\n[capability.attrs]\nr = \"eu\"\n"
        ))
        .expect("every [[capability]] key loads");
    }

    /// A filter as written: `[[requirement]]`, a group's `filter` and `requires`, `[schedule.holders]`.
    #[test]
    fn a_filter_refuses_an_unknown_key() {
        let e = refused("[[requirement]]\nns = \"a\"\nname = \"b\"\natrs = { r = \"eu\" }\n");
        assert!(e.contains("unknown field `atrs`"), "[[requirement]]: {e}");
        let group = "[[group]]\nname = \"g\"\n[group.filter]\nns = \"a\"\nname = \"b\"\n";
        let e = refused(&format!("{group}schema = \"s\"\n"));
        assert!(e.contains("unknown field `schema`"), "[group.filter]: {e}");
        let e = refused(&format!("{group}[[group.requires]]\nns = \"c\"\nname = \"d\"\natrs = {{ r = 1 }}\n"));
        assert!(e.contains("unknown field `atrs`"), "[[group.requires]]: {e}");
        NodeCapabilityConfig::from_toml_str(&format!(
            "{group}schema_id = \"s\"\nattrs = {{ r = \"eu\" }}\n[group.filter.ranking]\nattribute = \"x\"\norder = \"descending\"\n[[group.requires]]\nns = \"c\"\nname = \"d\"\n"
        ))
        .expect("every filter key loads");
        let schedule = "[[schedule]]\nid = \"close\"\nperiod_secs = 60\n[schedule.holders]\nns = \"ledger\"\nname = \"closer\"\n";
        let e = refused(&format!("{schedule}nmae = \"x\"\n"));
        assert!(e.contains("unknown field `nmae`"), "[schedule.holders]: {e}");
        NodeCapabilityConfig::from_toml_str(schedule).expect("a schedule loads");
    }

    /// A filter's `ranking` table, wherever a filter is written.
    #[test]
    fn a_ranking_refuses_an_unknown_key() {
        let e = refused("[[requirement]]\nns = \"a\"\nname = \"b\"\n[requirement.ranking]\nattribute = \"x\"\norder = \"ascending\"\nordr = 1\n");
        assert!(e.contains("unknown field `ordr`"), "ranking: {e}");
        NodeCapabilityConfig::from_toml_str("[[requirement]]\nns = \"a\"\nname = \"b\"\n[requirement.ranking]\nattribute = \"x\"\norder = \"ascending\"\n")
            .expect("a ranking loads");
    }

    #[test]
    fn group_refuses_an_unknown_key() {
        let e = refused("[[group]]\nname = \"g\"\ntopology = \"x\"\n[group.filter]\nns = \"a\"\nname = \"b\"\n");
        assert!(e.contains("unknown field `topology`"), "[[group]]: {e}");
        NodeCapabilityConfig::from_toml_str("[[group]]\nname = \"g\"\n[group.filter]\nns = \"a\"\nname = \"b\"\n[[group.provides]]\nns = \"a\"\nname = \"pool\"\n")
            .expect("a group loads");
    }

    /// [`UnitTopologyPolicy`] mirrors a `#[non_exhaustive]` struct of another crate, so the compiler no longer says when
    /// the policy gains a field the mirror lacks. This does: the policy is written with every key it has, none at its
    /// default, and the mirror (which refuses an unknown key) must read back the same value.
    #[test]
    fn the_unit_files_topology_policy_names_every_key_of_the_policy() {
        let mut policy = crate::GroupTopologyPolicy::default();
        policy.prefer_shared_depth = 2;
        policy.spread_depth = Some(1);
        policy.spread_min_distinct = 3;
        policy.enforcement = crate::config::TopologyEnforcement::Hard;
        let written = serde_json::to_value(&policy).unwrap();
        let unset = serde_json::to_value(crate::GroupTopologyPolicy::default()).unwrap();
        for (key, value) in written.as_object().unwrap() {
            assert_ne!(value, &unset[key], "{key} is at its default here, so a mirror that drops it would pass: set it above");
        }
        let read = strict_topology_policy(written).expect("the mirror names every key the policy writes");
        assert_eq!(read, Some(policy));
    }

    /// A group's `topology_policy` table: every field has a default, so a misspelt `spread_min_distinct` or `enforcement`
    /// loaded as the soft, undistributed default. Refused in the unit file only — the struct is also the node
    /// configuration's `topology_policies`, whose unknown-key policy is the whole configuration's (pinned below).
    #[test]
    fn group_topology_policy_refuses_an_unknown_key() {
        let group = "[[group]]\nname = \"g\"\n[group.filter]\nns = \"a\"\nname = \"b\"\n[group.topology_policy]\n";
        let e = refused(&format!("{group}spread_min_distict = 3\n"));
        assert!(e.contains("unknown field `spread_min_distict`"), "{e}");
        let e = refused(&format!("{group}enforcment = \"Hard\"\n"));
        assert!(e.contains("unknown field `enforcment`"), "{e}");
        let g = NodeCapabilityConfig::from_toml_str(&format!("{group}spread_depth = 1\nspread_min_distinct = 2\nenforcement = \"Hard\"\n"))
            .expect("every topology_policy key loads");
        let p = g.groups[0].topology_policy.clone().expect("a policy");
        assert_eq!((p.prefer_shared_depth, p.spread_depth, p.spread_min_distinct), (0, Some(1), 2));
        assert_eq!(p.enforcement, crate::config::TopologyEnforcement::Hard);
        let d = NodeCapabilityConfig::from_toml_str(group).expect("an empty table loads").groups[0].topology_policy.clone();
        assert_eq!(d, Some(crate::GroupTopologyPolicy::default()), "an empty table is the default policy");
        // The struct itself stays lenient for its other readers.
        let lenient: crate::GroupTopologyPolicy = serde_json::from_str("{\"spread_min_distinct\":2,\"added_later\":1}").unwrap();
        assert_eq!(lenient.spread_min_distinct, 2);
    }

    #[test]
    fn lane_refuses_an_unknown_key() {
        let e = refused("[[lane]]\nname = \"intake\"\nrole = \"produces\"\nrloe = \"consumes\"\n");
        assert!(e.contains("unknown field `rloe`"), "[[lane]]: {e}");
        NodeCapabilityConfig::from_toml_str("[[lane]]\nname = \"intake\"\nrole = \"produces\"\n").expect("a lane loads");
    }

    /// The refusal is the unit file's, not `CapabilityProbeEntry`'s: a mesh manifest (`manifest/current`, a KV record
    /// any node version may have written) reads the same struct, and a key a newer writer adds must not make an older
    /// reader drop the manifest. A contract pin.
    #[test]
    fn a_mesh_manifest_capability_keeps_reading_an_unknown_key() {
        let m = crate::MeshManifest::from_toml_bytes(
            b"[[group]]\nname = \"g\"\nmin_agents = 1\n[[group.capability]]\nns = \"a\"\nname = \"b\"\nadded_later = 1\n",
        )
        .expect("a manifest with a key this reader does not know still reads");
        assert_eq!(m.groups[0].capabilities[0].name, "b");
    }

    /// Post-360 plan row L: a `[[serve]]` names a credential binding — one key form at a time — and a
    /// `{:?}` of a unit never prints a literal `api_key` (it did, through the derived `Debug`; seen
    /// failing first with the derive restored).
    #[test]
    fn a_serve_names_one_key_form_and_its_debug_prints_no_literal_key() {
        let units = NodeCapabilityConfig::from_toml_str(
            "[[serve]]\nname = \"m\"\nendpoint = \"https://api.example/v1\"\nmodel = \"x\"\napi_key = \"sk-row-L-literal-7f\"\n",
        )
        .unwrap();
        let shown = format!("{units:?}");
        assert!(!shown.contains("sk-row-L-literal-7f") && shown.contains("<redacted>"), "{shown}");
        let units = NodeCapabilityConfig::from_toml_str(
            "[[serve]]\nname = \"m\"\nendpoint = \"https://api.example/v1\"\nmodel = \"x\"\ncredential = \"openai\"\n",
        )
        .unwrap();
        assert_eq!(units.serves[0].credential.as_deref(), Some("openai"));
        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\napi_key_env = \"K\"\ncredential = \"openai\"\n");
        assert!(e.contains("credential") && e.contains("not more"), "{e}");
        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\ncredential = \"a b\"\n");
        assert!(e.contains("binding name"), "{e}");
    }

    #[test]
    fn the_loader_refuses_by_name() {
        let e = refused("[[requirement]]\nns = \"a\"\nname = \"b\"\n[requirement.attrs]\nx = { between = 3 }\n");
        assert!(e.contains("unknown constraint operator") && e.contains("between"), "{e}");

        let e = refused("[[capability]]\nns = \"a\"\nname = \"b\"\n[capability.attrs]\nv = { version = \"2.1\" }\n");
        assert!(e.contains("major.minor.patch") || e.contains("version"), "{e}");

        let e = refused("[[requirement]]\nns = \"a\"\nname = \"b\"\n[requirement.ranking]\nattribute = \"x\"\norder = \"sideways\"\n");
        assert!(e.contains("sideways"), "{e}");

        let e = refused("[[mandate]]\nholder = \"h\"\nscope = \"s\"\n");
        assert!(e.contains("enumerates no operations"), "{e}");

        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"\"\nmodel = \"x\"\n");
        assert!(e.contains("an endpoint and a model"), "{e}");
        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\n[serve.while_live]\nns = \"llm\"\nname = \"m\"\n");
        assert!(e.contains("share a capability key"), "{e}");
        // Zero-gaps Z2: one key form, and a variable name that is a name.
        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\napi_key = \"sk\"\napi_key_env = \"KEY\"\n");
        assert!(e.contains("api_key") && e.contains("api_key_env"), "{e}");
        let e = refused("[[serve]]\nname = \"m\"\nendpoint = \"http://o/v1\"\nmodel = \"x\"\napi_key_env = \"\"\n");
        assert!(e.contains("api_key_env") && e.contains("empty"), "{e}");

        let e = refused("[hosts]\nkinds = [\"blob\"]\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = []\n");
        assert!(e.contains("activation.command"), "{e}");
        let e = refused("[hosts]\nkinds = [\"blob\"]\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\", \"{weights}\"]\n");
        assert!(e.contains("unknown placeholder {weights}"), "{e}");
        let e = refused("[hosts]\nkinds = [\"blob\"]\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\", \"{rendered}\"]\n");
        assert!(e.contains("resolve_artifact_refs"), "{e}");
        let e = refused("[hosts]\nkinds = [\"wasm-component\"]\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\"]\n");
        assert!(e.contains("does not name the blob kind"), "{e}");
        let e = refused("[hosts]\nkinds = [\"blob\"]\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\"]\ntimeout_secs = 0\n");
        assert!(e.contains("timeout of 0"), "{e}");

        let e = refused("[[presence]]\nns = \"a\"\nname = \"b\"\nmin_providers = 0\n");
        assert!(e.contains("floor of zero"), "{e}");

        let e = refused("[[presence]]\nns = \"a\"\nname = \"b\"\nmin_providers = 3\nmax_providers = 2\n");
        assert!(e.contains("below floor"), "{e}");

        let e = refused("[hosts]\nkinds = [\"native\"]\n");
        assert!(e.contains("unknown artifact kind") && e.contains("native"), "{e}");

        let e = refused("[hosts]\nheadroom = 1.5\n");
        assert!(e.contains("outside (0, 1]"), "{e}");

        let e = refused("[hosts]\nfuel_per_call = 0\n");
        assert!(e.contains("hosts.fuel_per_call") && e.contains("budget of 0"), "{e}");

        let e = refused("[hosts]\ncall_deadline_ms = 0\n");
        assert!(e.contains("hosts.call_deadline_ms") && e.contains("deadline of 0"), "{e}");

        // SR3: the operator's memory cap is refused at 0 (nothing could start) and above 4 GiB (the decided bound).
        let e = refused("[hosts]\nmemory_limit_bytes = 0\n");
        assert!(e.contains("hosts.memory_limit_bytes") && e.contains("limit of 0"), "{e}");
        let e = refused(&format!("[hosts]\nmemory_limit_bytes = {}\n", MAX_HOSTED_MEMORY_LIMIT_BYTES + 1));
        assert!(e.contains("hosts.memory_limit_bytes") && e.contains("above 4 GiB"), "{e}");
        let key = format!("ed25519:{}", "ab".repeat(32));
        for ok in [1, 64 << 20, MAX_HOSTED_MEMORY_LIMIT_BYTES] {
            NodeCapabilityConfig::from_toml_str(&format!("[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{key}\"]\nmemory_limit_bytes = {ok}\n"))
                .unwrap_or_else(|e| panic!("memory_limit_bytes = {ok}: {e}"));
        }

        let e = refused("[hosts]\ninstall_deadline_secs = 0\n");
        assert!(e.contains("hosts.install_deadline_secs") && e.contains("deadline of 0"), "{e}");

        let e = refused("[hosts]\noperator_publishers = [\"ed25519:aa\"]\n");
        assert!(e.contains("hosts.operator_publishers") && e.contains("trusted_publishers is empty"), "{e}");

        let (aa, bb) = (format!("ed25519:{}", "aa".repeat(32)), format!("ed25519:{}", "bb".repeat(32)));
        let e = refused(&format!("[hosts]\ntrusted_publishers = [\"{bb}\"]\noperator_publishers = [\"{aa}\"]\n"));
        assert!(e.contains("hosts.operator_publishers") && e.contains("not in hosts.trusted_publishers"), "{e}");

        let e = refused("[[requirement]]\nns = \"a\"\nname = \"b\"\n[requirement.attrs]\nx = { gte = 1, lte = 9 }\n");
        assert!(e.contains("exactly one operator"), "{e}");
    }

    /// SR5: `[hosts].publisher_namespaces` is validated at load — a key outside `trusted_publishers` (compared as keys),
    /// one bound twice under two spellings, one bound to nothing and a malformed pattern are each refused, naming the
    /// key; a table of namespaces and `ns/name` patterns over trusted keys validates. Seen failing first with
    /// `validate_publisher_namespaces` planted out (every case validated).
    #[test]
    fn publisher_namespaces_are_validated_against_the_trusted_keys_and_the_pattern_grammar() {
        let (a, b) = (format!("ed25519:{}", "ab".repeat(32)), format!("ed25519:{}", "cd".repeat(32)));
        let hosts = |table: &str| format!("[hosts]\nkinds = [\"blob\"]\ntrusted_publishers = [\"{a}\"]\n[hosts.publisher_namespaces]\n{table}\n");
        let ok = NodeCapabilityConfig::from_toml_str(&hosts(&format!(r#""{a}" = ["text", "tool/echo"]"#))).expect("valid");
        let h = ok.hosts.unwrap();
        assert_eq!(h.publisher_namespaces.get(&a), Some(&vec!["text".to_string(), "tool/echo".to_string()]));
        let upper = a.to_uppercase().replace("ED25519", "ed25519");
        for (table, needles) in [
            (format!(r#""{b}" = ["text"]"#), vec!["hosts.publisher_namespaces", "not in hosts.trusted_publishers"]),
            (format!("\"{a}\" = [\"text\"]\n\"{upper}\" = [\"route\"]"), vec!["bound twice"]),
            (format!(r#""{a}" = []"#), vec!["bound to no namespace"]),
            (format!(r#""{a}" = ["tool/*"]"#), vec!["tool/*", "no wildcard"]),
            (format!(r#""{a}" = ["a/b/c"]"#), vec!["one '/' at most"]),
            (format!(r#""{a}" = [""]"#), vec!["must not be empty"]),
            (format!(r#""{a}" = ["schedule"]"#), vec!["substrate"]),
            (format!(r#"" {a}" = ["text"]"#), vec!["white space"]),
            (format!(r#""{a} " = ["text"]"#), vec!["white space"]),
        ] {
            let e = refused(&hosts(&table));
            for n in needles {
                assert!(e.contains(n), "{table}: {e}");
            }
        }
    }

    /// #1086 (`docs/guide/deprecations.md` §252): a key in any of `[hosts]`' four key-bearing fields that is not
    /// `ed25519:<64 hex>` — a placeholder, white space around it, an upper-case prefix, a short key, a multi-byte
    /// character in 64 bytes, a sign — is refused at load naming the field and the key, as the stem refuses it at
    /// start. Seen failing first: every placeholder case validated (the `publisher_namespaces` one because two equal
    /// non-keys compared equal), the padded trusted key validated beside an unpadded binding, and the multi-byte and
    /// sign cases were refused only where the binding check happened to catch them.
    #[test]
    fn a_hosts_key_that_is_not_an_ed25519_key_is_refused_by_name() {
        let k = format!("ed25519:{}", "ab".repeat(32));
        let euro = format!("ed25519:\u{20ac}{}", "a".repeat(61));
        assert_eq!(euro.len() - "ed25519:".len(), 64, "64 bytes, one of them inside a character");
        let sign = format!("ed25519:+f{}", "ab".repeat(31));
        let head = "[hosts]\nkinds = [\"wasm-component\"]\n";
        let cases: Vec<(String, &str, String)> = vec![
            ("trusted_publishers = [\"ed25519:coop-ci\"]\n".into(), "hosts.trusted_publishers", "ed25519:coop-ci".into()),
            (
                "trusted_publishers = [\"ed25519:coop-ci\"]\npublisher_namespaces = { \"ed25519:coop-ci\" = [\"route/optimize\"] }\n".into(),
                "hosts.trusted_publishers",
                "ed25519:coop-ci".into(),
            ),
            (format!("trusted_publishers = [\"{k}\"]\noperator_publishers = [\"ed25519:op\"]\n"), "hosts.operator_publishers", "ed25519:op".into()),
            (format!("trusted_publishers = [\"{k}\"]\ntrusted_reviewers = [\"ed25519:coop-reviewer\"]\n"), "hosts.trusted_reviewers", "ed25519:coop-reviewer".into()),
            (
                format!("trusted_publishers = [\"{k}\"]\npublisher_namespaces = {{ \"ed25519:coop-ci\" = [\"route\"] }}\n"),
                "hosts.publisher_namespaces",
                "ed25519:coop-ci".into(),
            ),
            // The critique's padded and upper-case spellings: `PublisherKey::parse` trims, the stem does not.
            (format!("trusted_publishers = [\" {k}\"]\npublisher_namespaces = {{ \"{k}\" = [\"route\"] }}\n"), "hosts.trusted_publishers", format!(" {k}")),
            (format!("trusted_publishers = [\"{k}\"]\noperator_publishers = [\"{k} \"]\n"), "hosts.operator_publishers", format!("{k} ")),
            (format!("trusted_publishers = [\"{k}\"]\ntrusted_reviewers = [\" {k}\"]\n"), "hosts.trusted_reviewers", format!(" {k}")),
            (format!("trusted_publishers = [\"{}\"]\n", k.replace("ed25519", "ED25519")), "hosts.trusted_publishers", k.replace("ed25519", "ED25519")),
            (format!("trusted_publishers = [\"{euro}\"]\n"), "hosts.trusted_publishers", euro.clone()),
            (format!("trusted_publishers = [\"{sign}\"]\n"), "hosts.trusted_publishers", sign.clone()),
        ];
        for (body, field, key) in cases {
            let e = refused(&format!("{head}{body}"));
            assert!(e.contains(field) && e.contains(&format!("{key:?}")), "{body}: {e}");
        }
        // The stem's wording, so the two readers say one thing.
        assert!(refused(&format!("{head}trusted_publishers = [\"rsa:aa\"]\n")).contains("must be ed25519:<64 hex>"));
        assert!(refused(&format!("{head}trusted_publishers = [\"ed25519:zz\"]\n")).contains("must carry 64 hex characters"));
        assert!(refused(&format!("{head}trusted_publishers = [\"{sign}\"]\n")).contains("is not hex"));
        // A real key in every field validates.
        NodeCapabilityConfig::from_toml_str(&format!(
            "{head}trusted_publishers = [\"{k}\"]\noperator_publishers = [\"{k}\"]\ntrusted_reviewers = [\"{k}\"]\npublisher_namespaces = {{ \"{k}\" = [\"route\"] }}\n"
        ))
        .expect("real keys validate");
    }

    /// #1086 (§252): `operator_publishers` is compared with `trusted_publishers` as keys, as the stem and
    /// `HostsDecl::admits_non_operator` read them — `ed25519:AB…` and `ed25519:ab…` are one key — so two spellings of one
    /// operator key load. Seen failing first: refused `not in hosts.trusted_publishers` (the strings were compared).
    #[test]
    fn an_operator_key_spelled_in_the_other_case_is_the_trusted_key() {
        let lower = format!("ed25519:{}", "ab".repeat(32));
        let upper = format!("ed25519:{}", "AB".repeat(32));
        NodeCapabilityConfig::from_toml_str(&format!(
            "[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{upper}\"]\noperator_publishers = [\"{lower}\"]\n"
        ))
        .expect("one key, two spellings");
    }

    /// #1086: the load-time parser and `PublisherKey::parse` (which `validate_publisher_namespaces`, wire-check and
    /// `admits_non_operator` compare with) agree on one table of inputs: the parser accepts exactly when
    /// `PublisherKey::parse` reads the same bytes as `Ed25519`, apart from two inputs `PublisherKey::parse` is lenient
    /// with and the parser refuses: white space around the key (trimmed) and a `+` sign before a digit
    /// (`u8::from_str_radix` takes `+f`). So a key the loader admits compares as a key everywhere after it; making
    /// `PublisherKey::parse` delegate is the follow-up named in the PR.
    #[test]
    fn the_load_time_key_parser_agrees_with_publisher_key_parse() {
        use crate::agent::host_policy::PublisherKey;
        let k = "ab".repeat(32);
        let inputs = [
            format!("ed25519:{k}"),
            format!("ed25519:{}", "AB".repeat(32)),
            format!("ed25519:{}", &"0123456789abcdefABCDEF".repeat(3)[..64]),
            format!(" ed25519:{k}"),
            format!("ed25519:{k} "),
            format!("ED25519:{k}"),
            format!("ed25519:{}", &k[..62]),
            format!("ed25519:{k}ab"),
            format!("ed25519:+f{}", &k[..62]),
            format!("ed25519:\u{20ac}{}", "a".repeat(61)),
            format!("ed25519:{}", "zz".repeat(32)),
            "ed25519:coop-ci".to_string(),
            "ed25519:".to_string(),
            String::new(),
        ];
        for s in &inputs {
            let strict = parse_publisher_key("hosts.trusted_publishers", s).ok();
            let lenient = match PublisherKey::parse(s) {
                PublisherKey::Ed25519(b) => Some(b),
                PublisherKey::Unparsed(_) => None,
            };
            if s.trim() != s.as_str() || s.contains('+') {
                assert_eq!(strict, None, "{s:?}: the loader refuses white space and a sign");
                assert!(lenient.is_some(), "{s:?}: PublisherKey::parse is lenient here");
            } else {
                assert_eq!(strict, lenient, "{s:?}");
            }
        }
    }

    /// A `[hosts]` table with no `trusted_publishers` installs anything any peer publishes
    /// (`Provisioner::provenance_ok` is true for an empty list), so it is refused by name unless
    /// the unit says `accept_unsigned = true` on purpose. Seen failing first: the table validated.
    #[test]
    fn a_hosts_table_without_trusted_publishers_is_refused_unless_it_opts_out() {
        let e = refused("[hosts]\nkinds = [\"wasm-component\"]\n");
        assert!(e.contains("hosts.trusted_publishers") && e.contains("accept_unsigned"), "{e}");
        // The opt-out, said on purpose, validates.
        NodeCapabilityConfig::from_toml_str("[hosts]\nkinds = [\"wasm-component\"]\naccept_unsigned = true\n")
            .expect("the opt-out validates");
        // Keys listed: validates, as before.
        let aa = format!("ed25519:{}", "aa".repeat(32));
        NodeCapabilityConfig::from_toml_str(&format!("[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{aa}\"]\n"))
            .expect("a trusted list validates");
        // Both at once name two policies.
        let e = refused(&format!("[hosts]\nkinds = [\"wasm-component\"]\naccept_unsigned = true\ntrusted_publishers = [\"{aa}\"]\n"));
        assert!(e.contains("hosts.accept_unsigned"), "{e}");
    }

    /// Post-360 row M: an `[[activation]]` may name a confinement profile — paths beyond the placement
    /// directory, read-only and read-write, and the TCP destinations it may reach (none when absent) — and
    /// a profile that says something no backend can hold is refused at load, by name, rather than
    /// discovered at the first activation or, worse, applied loosely. Seen failing first: the table was
    /// an unknown key the loader ignored, so every case below validated and the profile vanished.
    #[test]
    fn an_activation_confinement_profile_parses_and_a_bad_one_is_refused_by_name() {
        let head = "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\", \"{path}\"]\n";
        let cfg = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[activation.confine]\nbackend = \"seatbelt\"\nread = [\"/opt/models\", \"{{path}}\"]\nwrite = [\"{{dir}}/scratch\"]\nconnect = [\"localhost:11434\", \"*:443\"]\n"
        ))
        .expect("a profile validates");
        let c = cfg.activations[0].confine.as_ref().expect("the profile is kept");
        assert_eq!(c.backend, ConfineBackend::Seatbelt);
        assert_eq!(c.read, ["/opt/models", "{path}"]);
        assert_eq!(c.write, ["{dir}/scratch"]);
        assert_eq!(c.connect, ["localhost:11434", "*:443"]);
        // An empty table is a profile too — the strictest: the placement directory read-only, no network.
        let cfg = NodeCapabilityConfig::from_toml_str(&format!("{head}[activation.confine]\n")).unwrap();
        let c = cfg.activations[0].confine.as_ref().expect("an empty table still confines");
        assert_eq!((c.backend, c.read.len(), c.write.len(), c.connect.len()), (ConfineBackend::Auto, 0, 0, 0));
        // Absent: unconfined, the stated default.
        assert!(NodeCapabilityConfig::from_toml_str(head).unwrap().activations[0].confine.is_none());

        let bad = |table: &str| refused(&format!("{head}[activation.confine]\n{table}"));
        let e = bad("netwrok = \"none\"\n");
        assert!(e.contains("netwrok"), "a misspelt key in a security table is refused, not ignored: {e}");
        let e = bad("backend = \"docker\"\n");
        assert!(e.contains("docker"), "{e}");
        let e = bad("read = [\"models\"]\n");
        assert!(e.contains("activation.confine") && e.contains("absolute"), "{e}");
        let e = bad("write = [\"{artifact}/x\"]\n");
        assert!(e.contains("activation.confine") && e.contains("{artifact}"), "{e}");
        let e = bad("read = [\"/opt/../etc\"]\n");
        assert!(e.contains("activation.confine") && e.contains(".."), "{e}");
        let e = bad("connect = [\"ollama.internal:11434\"]\n");
        assert!(e.contains("activation.confine") && e.contains("ollama.internal") && e.contains("hostname"), "{e}");
        let e = bad("connect = [\"localhost\"]\n");
        assert!(e.contains("activation.confine") && e.contains("host:port"), "{e}");
        let e = bad("connect = [\"*:0\"]\n");
        assert!(e.contains("activation.confine") && e.contains("port"), "{e}");
        let e = bad("connect = [\"*:70000\"]\n");
        assert!(e.contains("activation.confine") && e.contains("port"), "{e}");
    }

    /// #644's review, finding 7: the `[activation.confine.egress]` example in `docs/reference/unit-file.md`
    /// loads as written — read from the page, so the page cannot drift from the loader. Seen failing first: the
    /// old example had no `[hosts]` table and was refused.
    #[test]
    fn unit_file_md_egress_example_loads_as_written() {
        let page = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/reference/unit-file.md")).unwrap();
        let section = &page[page.find("### `[activation.confine.egress]`").expect("the section")..];
        let start = section.find("```toml\n").expect("its example") + "```toml\n".len();
        let body = &section[start..start + section[start..].find("```").unwrap()];
        let cfg = NodeCapabilityConfig::from_toml_str(body).unwrap_or_else(|e| panic!("the example loads: {e}\n{body}"));
        let e = cfg.activations[0].confine.as_ref().and_then(|c| c.egress.as_ref()).expect("its egress table");
        assert_eq!((e.hosts.as_slice(), e.credentials.as_slice()), (&["https://api.example.com".to_string()][..], &["example-api".to_string()][..]));
    }

    /// #644's review, finding 9: two `[[activation]]`s for one `ns/name` — the hook ran the first while the
    /// stem's egress accessors could act on another. Refused at load by name. And finding 1: the pass-through
    /// list belongs to `[activation.confine]` (every confined command starts with a cleared environment), not
    /// to the egress table. Seen failing first: the duplicate validated, and `confine.env` was an unknown key.
    #[test]
    fn a_duplicate_activation_is_refused_and_env_is_a_confinement_key() {
        let act = |name: &str, extra: &str| format!("[[activation]]\nns = \"a\"\nname = \"{name}\"\ncommand = [\"run\"]\n{extra}");
        let head = "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n";
        let e = refused(&format!("{head}{}{}", act("b", ""), act("b", "")));
        assert!(e.contains("a/b") && e.contains("twice"), "{e}");
        NodeCapabilityConfig::from_toml_str(&format!("{head}{}{}", act("b", ""), act("c", ""))).expect("distinct names validate");
        let cfg = NodeCapabilityConfig::from_toml_str(&format!("{head}{}", act("b", "[activation.confine]\nenv = [\"HF_HOME\"]\n"))).expect("env in confine");
        assert_eq!(cfg.activations[0].confine.as_ref().unwrap().env, ["HF_HOME"]);
        for (bad, needle) in [("NO_PROXY", "NO_PROXY"), ("HTTPS_PROXY", "proxy"), ("1BAD", "variable name")] {
            let e = refused(&format!("{head}{}", act("b", &format!("[activation.confine]\nenv = [\"{bad}\"]\n"))));
            assert!(e.contains(needle) && e.contains("activation.confine"), "{e}");
        }
        let e = refused(&format!("{head}{}", act("b", "[activation.confine]\n[activation.confine.egress]\nenv = [\"X\"]\n")));
        assert!(e.contains("env"), "env is no longer an egress key: {e}");
    }

    /// Post-360 rows L and M: `[activation.confine.egress]` names the hosts an activation reaches **by
    /// name**, through the stem's egress proxy, the credential bindings that proxy may attach, and the
    /// variables passed through a cleared environment. Each malformed shape is refused at load by name.
    /// Seen failing first: on 2.35.0 `egress` was an unknown key of `[activation.confine]`, refused as such.
    #[test]
    fn an_activation_egress_table_parses_and_a_bad_one_is_refused_by_name() {
        let head = "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\", \"{path}\"]\n[activation.confine]\n";
        let cfg = NodeCapabilityConfig::from_toml_str(&format!(
            "{head}[activation.confine.egress]\nhosts = [\"https://API.example.com\", \"http://localhost:11434\", \"https://[::1]:8443/\"]\ncredentials = [\"openai\"]\n"
        ))
        .expect("an egress table validates");
        let e = cfg.activations[0].confine.as_ref().unwrap().egress.as_ref().expect("the egress table is kept");
        assert_eq!(e.credentials, ["openai"]);
        let parsed: Vec<EgressHost> = e.hosts.iter().map(|h| parse_activation_egress_host(h).unwrap()).collect();
        assert_eq!(parsed, [
            EgressHost { https: true, host: "api.example.com".into(), port: 443 },
            EgressHost { https: false, host: "localhost".into(), port: 11434 },
            EgressHost { https: true, host: "::1".into(), port: 8443 },
        ]);
        assert_eq!(parsed[2].url_base(), "https://[::1]:8443");
        // An empty egress table: a proxy that carries nothing yet (the list may be set live).
        let cfg = NodeCapabilityConfig::from_toml_str(&format!("{head}[activation.confine.egress]\n")).unwrap();
        assert!(cfg.activations[0].confine.as_ref().unwrap().egress.as_ref().is_some_and(|e| e.hosts.is_empty()));

        let bad = |table: &str| refused(&format!("{head}[activation.confine.egress]\n{table}"));
        for (table, needle) in [
            ("hostz = []\n", "hostz"),
            ("hosts = [\"api.example.com:443\"]\n", "scheme"),
            ("hosts = [\"ftp://api.example.com\"]\n", "scheme"),
            ("hosts = [\"https://*.example.com\"]\n", "wildcard"),
            ("hosts = [\"https://api.example.com/v1\"]\n", "path"),
            ("hosts = [\"https://api.example.com?x=1\"]\n", "path"),
            ("hosts = [\"https://user:pw@api.example.com\"]\n", "binding"),
            ("hosts = [\"https://api.example.com\", \"https://api.example.com:443\"]\n", "twice"),
            ("credentials = [\"open ai\"]\n", "binding name"),
        ] {
            let e = bad(table);
            assert!(e.contains(needle), "{table:?} must be refused naming {needle:?}: {e}");
            if table.contains("hosts") && !table.contains("hostz") {
                assert!(e.contains("activation.confine") && e.contains("egress host"), "{e}");
            }
        }
        // The `connect` refusal of a hostname now points at `egress`.
        let e = refused(&format!("{head}connect = [\"ollama.internal:11434\"]\n"));
        assert!(e.contains("egress"), "{e}");
    }

    #[test]
    fn a_misspelt_top_level_section_is_refused_not_dropped() {
        // Review follow-up 3 (#636): `[activations.confine]` after an `[[activation]]` is a new top-level
        // table, `activations`, which the unit file dropped — the activation then ran unconfined. Seen
        // failing first: it loaded.
        let head = "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\"]\n";
        let e = refused(&format!("{head}[activations.confine]\n"));
        assert!(e.contains("activations"), "{e}");
        let e = refused("[[capabilty]]\nns = \"a\"\nname = \"b\"\n");
        assert!(e.contains("capabilty"), "{e}");
    }

    /// Review finding 3 (#636): a misspelt table — `[activation.confined]`, `[activation.sandbox]` — was an
    /// unknown key the loader dropped, so the activation ran **unconfined** with no word said. An
    /// `[[activation]]` now refuses an unknown key by name. Seen failing first: both loaded, `confine` None.
    #[test]
    fn a_misspelt_confinement_table_is_refused_not_dropped() {
        let head = "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n[[activation]]\nns = \"a\"\nname = \"b\"\ncommand = [\"run\"]\n";
        for table in ["[activation.confined]\n", "[activation.sandbox]\nread = [\"/x\"]\n", "confnie = 1\n"] {
            let e = refused(&format!("{head}{table}"));
            let key = table.trim_start_matches("[activation.").split([']', ' ', '\n']).next().unwrap();
            assert!(e.contains(key), "names {key:?}: {e}");
        }
    }
}
