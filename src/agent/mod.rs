use crate::config::GossipConfig;
use crate::framing::ForwardHint;
use crate::node_id::NodeId;
use crate::seen::ShardedSeen;
use crate::signal::{Boundary, Signal, SignalHandlers, signal_kind};
use crate::store::KvState;
use crate::writer::WriterEntry;
use mycelium_core::CoreCtx;
use bytes::Bytes;
use parking_lot::RwLock;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::Instant,
};
use tokio::{sync::{mpsc, watch}, task::JoinSet};

pub(crate) mod lifecycle;
mod introspect;
mod topology;
pub(crate) mod replica_sync;
mod kv_quorum_ext;
// kv_handle + mesh_handle moved to mycelium-core (v2 M3); the GossipAgent-driven
// tests stay here.
#[cfg(test)]
mod kv_handle_tests;
#[cfg(all(test, feature = "consensus", feature = "test-frame-filter"))]
mod lock_lifecycle_tests;
#[cfg(all(test, feature = "consensus"))]
mod lock_lifecycle_api_tests;
#[cfg(all(test, feature = "consensus", feature = "test-frame-filter"))]
mod lock_lifecycle_review_tests;
#[cfg(test)]
mod mesh_handle_tests;
#[cfg(feature = "consensus")]
mod consensus_handle;
#[cfg(feature = "consensus")]
mod lock_service;
#[cfg(feature = "consensus")]
mod overlay_consistent;
mod overlay_reliable;
pub(crate) mod rpc;
pub(crate) mod gateway_caller;
/// The probes `mycelium test --faults` drives against a built fleet (adopter-surface X6). Its `revoke` class
/// rotates a node on compromise, which `compliance` provides, so the probes exist under the same gate.
#[cfg(all(feature = "tls", feature = "compliance"))]
pub(crate) mod fault_probes;
pub(crate) mod guarantee;
pub(crate) mod host_policy;
/// The AE evaluator seam lives exactly where it is enforced: a gateway that can attest (`tls`
/// carries both the caller attestation and `sha2` for the argument digest). In any other build it
/// would be dead code — the feature-gated dead-code trap (CLAUDE.md).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod action_evaluator;
pub mod exposure;
/// Post-360 row R: what a routing enforcement point establishes about a destination and a request's
/// data class. Every gateway build — a companion's door names them without `tls`, where the preflight is inert.
#[cfg(feature = "gateway")]
pub mod route_facts;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod gateway_authority;
/// Closure plan C3: the action preflight, mandates included, at the provider's receive boundary.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod provider_enforcement;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod grant_use;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod grant_journals;
/// A grant's revocation, written where a member cannot undo it and kept there (#1167).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod grant_revocations;
/// A grant request's refusal, signed by the node that answered (#1222).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod grant_refusals;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod call_journal;
/// Identity-and-lifecycle I7-S, PR 2: the addressed node's own record of the answers it gave to grant requests — the
/// spent-decision memory, and the start fence where it cannot remember.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod grant_spent;
/// Identity-and-lifecycle I4, PR 2: the gateway's mint of a `call:` mandate, its records, the revoke, the
/// re-assertion and the collector of the `call/` and `grant/` families.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod call_issuer;
/// Identity-and-lifecycle I4, PR 3: the cancel-forward, the cancel receipt, and the doors' handle on a call.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod call_cancel;
/// §9 O14: the cancel receiver answers an exact repeat of a frame it verified from its own answer, before verifying.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod exact_repeats;
/// Identity-and-lifecycle I0: `[authority]` — this node's evaluator, execution authority, provider enforcement and
/// evidence journal, built from its declaration at `start()`.
#[cfg(feature = "compliance")]
pub(crate) mod declared_authority;
#[cfg(all(test, feature = "compliance"))]
mod declared_authority_tests;
/// `[authority]` in a build that cannot attach what it describes refuses the start by name (I0).
#[cfg(all(test, not(feature = "compliance")))]
mod authority_not_in_build_tests {
    #[tokio::test]
    async fn an_authority_table_without_compliance_refuses_the_start_by_name() {
        let port = crate::test_util::alloc_port();
        let mut cfg = crate::GossipConfig::default();
        cfg.bind_port = port;
        cfg.authority = Some(crate::config::AuthorityConfig::new("units", "purchaser", "evidence.log"));
        let a = crate::GossipAgent::new(crate::NodeId::new("127.0.0.1", port).unwrap(), cfg);
        let e = a.start().await.expect_err("refused").to_string();
        assert!(e.contains("authority") && e.contains("compliance"), "{e}");
    }
}
/// AE4's contract fixtures: what the seam requires of *any* evaluator behind it, stated once so a
/// replacement evaluator is held to the same bar as the reference one. Same gate as the seam.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub mod ae_contract;
/// The two causal fields a request carries into every record its work produces (adopter-surface X4).
pub mod causal;
/// Exposure at the take, claim and emit doors (adopter-surface Y11): decided only when an exposure rule selects them.
pub mod door;
/// The node-local fsynced journal — the *mechanism* (item 4 PR 3a): the AE evidence journal and
/// the rights ledger (`control::ledger`) are both thin profiles over it, because a second journal
/// beside the first is how guarantees drift. Ungated since the ledger landed (item 4 PR 3): it now
/// has a user in every build.
pub(crate) mod journal;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod evidence_journal;
/// How many refusals of one presenter are recorded, and who the others were of (#1079).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod refusal_rate;
/// The by-hash index of decision records the gateway's record route reads (adopter-surface Y4).
#[cfg(feature = "compliance")]
pub(crate) mod record_index;
/// Row K2: the fleet-wide history scopes — the consensus counter and the gossiped tally.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod fleet_history;
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod federation_http;
#[cfg(feature = "gateway")]
mod http;
/// SR1: routes handed to the gateway with their policy.
#[cfg(feature = "gateway")]
pub use http::{Admission, DeclaredRoute, DeclaredRoutes, RoutePolicy};
/// The supervisor's grant decisions without the route (adopter-surface X3, fourth PR: the `grant` fault class).
#[cfg(all(feature = "gateway", feature = "tls", feature = "compliance"))]
pub(crate) use http::{decide_grant, GrantDecision, GrantRefusal};
#[cfg(all(test, feature = "compliance"))]
pub(crate) use federation_http::{call_refusal, federated_execution, refused_before_any_send};
mod mcp;
#[cfg(feature = "gateway")]
mod mcp_declared;
pub(crate) mod opacity;
pub(crate) mod capability_ops;
mod demand;
mod emergent_groups;
mod wiring;
pub(crate) mod helpers;
mod parked;
pub(crate) mod tasks;
mod state_machine;
mod scatter;
mod bulk;
mod mailbox;
pub(crate) mod intent;
mod cluster_tuner;
pub(crate) mod tuning_governor;
pub(crate) mod timing_governor;
pub(crate) mod membership_governor;
pub(crate) mod electorate;
/// #874 PR 3a: electorate routes, the third kind of direct route (`docs/design/consensus-votes-individual.md` §8).
pub(crate) mod electorate_routes;
/// The acceptor's memory guard (detection, never prevention): persistence required for an electorate member, an empty
/// store warned, a forgotten promise withholding the slot. Consensus-only, like the memory it guards.
#[cfg(feature = "consensus")]
pub(crate) mod acceptor_guard;
#[cfg(feature = "consensus")]
pub(crate) mod migration;
/// #1133 step 1: the split-decision detector — two live decided values for one `consensus/life/` slot, counted, with
/// both records and their arrivals kept. Detection only.
#[cfg(feature = "consensus")]
pub(crate) mod split_decision;
#[cfg(all(test, feature = "consensus"))]
mod split_decision_tests;
/// v3 item 4 PR 4a — `set_control_profile` and its tripwire, on `GossipAgent`.
mod control_profile;
// The diagnostics module's *snapshot/view* surface (fleet snapshot, ViewConfidence, the `explain`
// reader) is consumed only by the `gateway` HTTP handlers and the `metrics` emitter; its detectors
// are used unconditionally by the loop. In a build with neither feature (e.g. `--no-default-features`
// or the wasm-host's minimal embed) that surface is legitimately dead — allow it there only, so
// genuine dead code is still caught under normal features.
#[cfg_attr(not(any(feature = "gateway", feature = "metrics")), allow(dead_code))]
pub(crate) mod emergent;
mod sharding;
mod shard_ops;
mod service_handle;
mod capability_handle;
pub(crate) mod confinement;
// schema_handle moved to mycelium-core (v2 M3); the GossipAgent-driven tests stay here.
#[cfg(test)]
mod schema_handle_tests;
#[cfg(test)]
mod registration_tests;
#[cfg(test)]
mod watch_expiry_tests;
#[cfg(all(test, feature = "compliance"))]
mod capauthz_door_tests;
#[cfg(feature = "a2a")]
pub(crate) mod a2a;
#[cfg(feature = "llm")]
pub(crate) mod prompt;
#[cfg(feature = "llm")]
pub(crate) mod llm;
#[cfg(feature = "llm")]
mod llm_handle;
mod mcp_handle;
#[cfg(feature = "compliance")]
mod rbac;
#[cfg(feature = "compliance")]
pub(crate) mod audit;
#[cfg(feature = "compliance")]
pub(crate) mod audit_history;
#[cfg(feature = "compliance")]
pub(crate) mod audit_start;
/// Key revocation: validated under `tls` (every verifier of a node's key consults it — post-360 plan
/// row Q); issued under `compliance`.
#[cfg(feature = "tls")]
pub(crate) mod revocation;
#[cfg(feature = "tls")]
pub(crate) mod revocation_record;
#[cfg(feature = "tls")]
pub(crate) mod ca_ended;
#[cfg(feature = "tls")]
pub(crate) mod renewal;
#[cfg(feature = "tls")]
pub(crate) mod signed_stamps;
#[cfg(all(test, feature = "tls"))]
mod revocation_tests;
#[cfg(all(test, feature = "tls", not(feature = "sim")))]
mod renewal_tests;
/// What this node found in the records it has checked, kept for as long as it holds them.
#[cfg(feature = "tls")]
pub(crate) mod record_memory;
/// One run at a time, with tickets: the identity and client-certificate folds' discipline (#822).
#[cfg(feature = "tls")]
pub(crate) mod single_flight;
/// Identity-and-lifecycle I2 (PR 2b): the CA's commitment to its successor on a node — pinned from the operator's
/// file only, persisted; KV copies compared with the pin for detection.
#[cfg(feature = "tls")]
pub(crate) mod ca_commit;
/// Identity-and-lifecycle I1: client certificates for services — which of a client principal's keys is current.
#[cfg(feature = "tls")]
pub(crate) mod client_cert;
/// Identity-and-lifecycle I1 (D1′): a client's own signature on a gateway call — `cs` and `cn`.
pub(crate) mod client_sig;
/// Identity-and-lifecycle I3 (D3, D5): a supervisor's signed answer to a grant request, carried under `grant:relay`.
pub(crate) mod grant_decision;
#[cfg(all(test, feature = "tls", feature = "gateway"))]
mod client_sig_tests;
#[cfg(all(test, feature = "compliance"))]
#[path = "grant_signer_tests.rs"]
mod grant_test_signer;
#[cfg(all(test, feature = "compliance"))]
mod client_grant_tests;
#[cfg(test)]
mod seen_set_tests;
#[cfg(all(test, feature = "tls"))]
mod client_cert_tests;
#[cfg(all(test, feature = "tls"))]
mod fleet_profile_tests;
#[cfg(all(test, feature = "tls"))]
mod endorsement_tests;
#[cfg(all(test, feature = "tls"))]
mod succession_tests;
#[cfg(all(test, feature = "tls"))]
mod ca_commit_tests;
#[cfg(test)]
mod start_refusal_tests;
#[cfg(feature = "compliance")]
mod knowledge_keys;
#[cfg(feature = "compliance")]
mod own_heads;
/// Closure plan C5: applying member removals at the agent.
#[cfg(feature = "tls")]
mod membership_ops;
#[cfg(feature = "compliance")]
pub(crate) mod transparency;
#[cfg(feature = "compliance")]
pub(crate) mod capauthz;
#[cfg(feature = "compliance")]
pub(crate) mod oidc;
/// Identity-and-lifecycle I5 (D6): an OIDC user's exchanged token, verified at the provider.
#[cfg(feature = "compliance")]
pub(crate) mod exchanged_token;
#[cfg(all(test, feature = "compliance"))]
mod exchanged_token_tests;
/// Identity-and-lifecycle I4: a `call:` mandate at a live provider — the KV read under the hold, the feeder.
#[cfg(all(test, feature = "compliance"))]
mod call_mandate_tests;
/// Identity-and-lifecycle I4, PR 1b: the provider's admission under the envelope's second mandate slot.
#[cfg(all(test, feature = "compliance"))]
mod call_admission_tests;
/// Identity-and-lifecycle I4, PR 2: the gateway's mint, end to end over two nodes; the records, the revoke, the
/// re-assertion, the collector; the doors that cannot stop a call.
#[cfg(all(test, feature = "compliance"))]
mod call_mint_tests;
/// Identity-and-lifecycle I4, PR 3: the cancel doors — the cancel-forward, the receipt, MCP and A2A.
#[cfg(all(test, feature = "compliance"))]
mod call_cancel_tests;
/// The gateway's journal of the calls it issued, over restarts and through the doors.
#[cfg(all(test, feature = "compliance"))]
mod call_journal_tests;
/// A cancel against a member that hides it, before and after the gateway's restart (#1225).
#[cfg(all(test, feature = "compliance"))]
mod call_cancel_kept_tests;
/// B1, PR 2: the cancel-forward and its reply on the control lane.
#[cfg(all(test, feature = "compliance"))]
mod call_cancel_lane_tests;
/// #864: a client's call behind the gateway's full writer waits for room, or is answered `not_sent`.
#[cfg(all(test, feature = "compliance"))]
mod call_not_sent_tests;
/// Identity-and-lifecycle I4, PR 4: the soak (exit 14) and the measurements (exit 18).
#[cfg(all(test, feature = "compliance", feature = "a2a"))]
mod call_soak_tests;
/// #781's review, F1: the built-in `llm.invoke` provider runs the provider check.
#[cfg(all(test, feature = "gateway", feature = "tls", feature = "llm"))]
mod llm_door_tests;
/// The decision of 2026-11-14: a hosted capability's kind is protected work at an enforcing provider.
#[cfg(all(test, feature = "gateway", feature = "tls"))]
mod hosted_capability_door_tests;
/// Identity-and-lifecycle I5 (D6): the gateway's token exchange at the IdP, DPoP-bound to the node key.
#[cfg(feature = "compliance")]
pub(crate) mod oidc_exchange;
#[cfg(all(test, feature = "compliance"))]
mod oidc_exchange_tests;
#[cfg(all(test, feature = "compliance"))]
mod oidc_exchange_live_tests;
/// The one place an outbound HTTP client is built — redirects re-checked against the egress
/// policy on every hop, or not followed at all (realignment repairs R3).
#[cfg(feature = "gateway")]
pub mod egress_client;
/// Credentials attached at egress (post-360 plan row L): bindings resolved from opaque placeholders,
/// only at the host each binding names.
#[cfg(feature = "gateway")]
pub mod egress_credentials;

#[allow(unused_imports)]
pub(crate) use bulk::BulkTransport;
#[allow(unused_imports)]
pub(crate) use capability_ops::FilterOpacityRegistry;
#[cfg(feature = "consensus")]
pub(crate) use helpers::emit_signal;
#[cfg(feature = "consensus")]
pub(crate) use helpers::emit_signal_async;
#[cfg(feature = "consensus")]
pub(crate) use helpers::make_gossip_update;

#[cfg(feature = "gateway")]
pub use mcp::McpClientHandle;
pub use mcp::{McpCall, McpError, McpToolHandle};
pub use rpc::{RpcError, RpcRequest, RpcRequestRx};

/// RPC kinds that are **protected work**: each has a door of its own where authority is checked.
/// `mcp.invoke` is `/mcp` `tools/call` (AE preflight, mandates); `skill.invoke` is `/a2a` (the same);
/// `llm.invoke` is `/gateway/llm/call` (scope `llm:invoke`). Operators add more with
/// `GossipConfig::protected_rpc_kinds`. Ungated: the gateway's raw routes refuse these kinds
/// (closure plan C1), provider enforcement checks them (C3), and a hosted WASM component's
/// `mesh.emit` refuses them — the last of which exists in a build without the gateway.
/// Provider enforcement checks one family more, a hosted capability's `cap.invoke/…`
/// ([`HOSTED_CAPABILITY_KIND_PREFIX`]), which is not on this list.
pub const BUILTIN_PROTECTED_RPC_KINDS: &[&str] = &[
    signal_kind::MCP_INVOKE,
    "skill.invoke",
    signal_kind::LLM_INVOKE,
];

/// Is `kind` protected work on this node — one of [`BUILTIN_PROTECTED_RPC_KINDS`] or a kind the
/// operator listed in `GossipConfig::protected_rpc_kinds`? The one predicate every door asks.
pub fn is_protected_kind(cfg: &GossipConfig, kind: &str) -> bool {
    BUILTIN_PROTECTED_RPC_KINDS.contains(&kind) || cfg.protected_rpc_kinds.iter().any(|k| k == kind)
}

/// Signal kinds that are **the substrate's own traffic**: the consensus protocol's four kinds
/// ([`consensus_kind`](crate::consensus_kind)) and the node-to-node RPC kinds under `sys.` (`sys.explain`, the
/// event-ring fan-out; `sys.replica-sync.v1`, the persisted-by-peer query). No client is their sender, their
/// provider or their reader, so the gateway's doors refuse them for every token (2026-11-13):
///
/// - **observed** (`/signals/{kind}`, `/gateway/signal/sse/{kind}`), a tap read every PROPOSE, promise and COMMIT in
///   scope — slot names and values, whichever component owned the slot — under `mesh:read`;
/// - **served** (`/gateway/rpc/serve/{kind}`), a client stream received the same frames on a node whose listener
///   was not registered, or between two proposals;
/// - **sent** on a raw route (`signal/emit`, `shard/emit`, `rpc/call`, `scatter`, `overlay/emit_reliable`,
///   `mailbox/deliver`), a `mesh:write` holder's bytes reached the acceptor and the learner with this node as
///   their sender — acted on as they stood where the mesh runs without `[tls]`, replayable where it does.
///
/// **`invoke.bulk`** is on the list for the same reason (the review of #780): it is the bulk transport's ticket,
/// sent node to node — `nonce ‖ port ‖ kind` (`bulk.rs`). The nonce is the credential for the caller's staged
/// payload, which `GET /bulk/{nonce}` serves with no bearer, so a `mesh:read` tap on the responder's gateway
/// fetched each bulk request's payload while the call was in flight; and an emitted ticket made a `bulk_serve`
/// node fetch from the gateway's node and run its handler on what it got. It sits outside the two prefixes, so
/// it is refused by name; a member's `bulk_call` and `bulk_serve` are not a gateway door and are unchanged.
///
/// A hosted WASM component's `mesh.emit` refuses them too, listed by its host or not. The list is the kinds the
/// library names; [`is_substrate_kind`] also refuses the two prefixes, so a kind added under either is refused
/// before anyone lists it, and a test reads the constants from the source and fails until a new one is listed here.
/// Literals and not the constants, because this is ungated and `consensus_kind` exists only with `consensus`.
pub const SUBSTRATE_KINDS: &[&str] = &[
    "consensus.propose",
    "consensus.vote",
    "consensus.commit",
    "consensus.nack",
    "sys.explain",
    "sys.replica-sync.v1",
    "sys.call-cancel.v1",
    "sys.audit-head.v1",
    "sys.process-ask.v1",
    "sys.process-is.v1",
    "sys.call-busy.v1",
    "invoke.bulk",
];

/// The prefixes [`is_substrate_kind`] refuses whole: every kind under `consensus.` and under `sys.` is the
/// substrate's, named in [`SUBSTRATE_KINDS`] or not. Compared as bytes, as the handler table compares kinds.
pub const SUBSTRATE_KIND_PREFIXES: &[&str] = &["consensus.", "sys."];

/// Is `kind` the substrate's own — one of [`SUBSTRATE_KINDS`], or any kind under [`SUBSTRATE_KIND_PREFIXES`]?
/// Ungated, as [`is_protected_kind`] is: the WASM host asks it in a build without the gateway.
pub fn is_substrate_kind(kind: &str) -> bool {
    SUBSTRATE_KINDS.contains(&kind) || SUBSTRATE_KIND_PREFIXES.iter().any(|p| kind.starts_with(p))
}

/// The kind family a hosted capability is invoked on: `cap.invoke/{namespace}/{name}`
/// (`mycelium_wasm_host::runtime::cap_invoke_kind`, which this crate cannot name — the host depends on it; the
/// host's tests hold the two together). The gateway refuses it on the two signal streams, the mailbox stream and
/// the six raw routes (2026-11-13): a tap read every invocation's arguments and caller envelope under
/// `mesh:read`, and `rpc/call` invoked a component under `mesh:write` alone — around `/mcp`, the door a bridged
/// component is called through, with its `mcp:invoke` scope and its preflight. A member's own call
/// (`ServiceHandle::rpc_call`) is not a gateway door.
///
/// **At an enforcing provider the family is protected work** (the maintainer's decision of 2026-11-14;
/// `provider_enforcement::check`): a member's direct call is decided on what the kind names — `tool:{name}@{node}`
/// under `tools/call` for the `tool` namespace, `cap:{ns}/{name}@{node}` under `cap.invoke` for any other — before
/// the component runs. [`is_protected_kind`] does **not** answer for it: that predicate is the exact-kind list the
/// gateway's routes and a component's `mesh.emit` ask, and each of those doors treats this family in its own way.
pub const HOSTED_CAPABILITY_KIND_PREFIX: &str = "cap.invoke/";

/// The operation a hosted capability outside the `tool` namespace is decided under at an enforcing provider.
pub const HOSTED_CAPABILITY_OPERATION: &str = "cap.invoke";

/// **What a hosted capability's call is decided as**, less the node: the operation and the resource key an enforcing
/// provider decides a call of the component `{namespace}/{name}` on — `tools/call` on `tool:{name}` in the `tool`
/// namespace (the tool it also is at the MCP door), `cap.invoke` on `cap:{namespace}/{name}` in any other. The
/// provider's door appends `@{node}` (`provider_enforcement::derive_call`); `wire-check` reads an edge to a hosted
/// component on the same pair (`wire_check::check`), so the two cannot drift.
pub fn hosted_capability_call(namespace: &str, name: &str) -> (&'static str, String) {
    if namespace == "tool" {
        ("tools/call", format!("tool:{name}"))
    } else {
        (HOSTED_CAPABILITY_OPERATION, format!("cap:{namespace}/{name}"))
    }
}

/// The `(namespace, name)` a hosted capability's kind names, `cap.invoke/{namespace}/{name}`: the namespace up to
/// the first `/`, the name everything after it. `None` for a kind outside the family, and for one inside it that
/// names no capability (an empty namespace or name) or carries `@` — the separator a resource puts before its node.
pub fn hosted_capability_of(kind: &str) -> Option<(&str, &str)> {
    let (ns, name) = kind.strip_prefix(HOSTED_CAPABILITY_KIND_PREFIX)?.split_once('/')?;
    (!ns.is_empty() && !name.is_empty() && !ns.contains('@') && !name.contains('@')).then_some((ns, name))
}

/// The gateway scope a **companion-namespaced** RPC kind needs on a raw route (external review 2026-10-31, F1;
/// plan row R1, decision D1). The companions serve their operations as RPC kinds of the shape
/// `{family}.{namespace}.{op}` — `blackboard.{ns}.post`, `tuple.{ns}.take`, `wiki.{group}.ingest` — and their own
/// routes gate each operation behind a family scope (`board:write`, `tuple:write`, `wiki:write`; the read verbs
/// behind `:read`). The raw routes (`rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`, `shard/emit`,
/// `overlay/emit_reliable`) carried the same kinds under `mesh:write` alone, so a `mesh:write` holder posted to a
/// board it had no `board:write` for. The gateway's auth layer asks this for the kind in a raw route's body and
/// refuses the request `403 insufficient scope` naming the family scope the caller lacks.
///
/// The mapping is by family prefix and the kind's last segment: the read operations — `read`, `depth` and
/// `snapshot` for a board, `depth` and `wal_replay` for a tuple space, `access` for a wiki — need the `:read` scope;
/// **every other kind under the prefix needs the `:write` scope**, an unknown or malformed one included, so a new
/// write verb is covered before anyone lists it. `snapshot` and `wal_replay` are the companions' replica-sync reads
/// (#714's review, round 2): a snapshot answers every fact on the board, payloads included, and a WAL page the
/// space's items, so under `:write` a write-only token read the whole board; `replicate` applies what it carries at
/// the receiver and stays a write. Each companion's own tests diff the operations it serves against this table. `None` for a
/// kind outside the three families. Ungated, as [`is_protected_kind`] is, so a companion's test can call it in any
/// build.
pub fn companion_kind_scope(kind: &str) -> Option<&'static str> {
    let family = companion_kind_family(kind)?;
    let op = kind.rsplit_once('.').map(|(_, op)| op).unwrap_or("");
    let read = match family {
        "board" => matches!(op, "read" | "depth" | "snapshot"),
        "tuple" => matches!(op, "depth" | "wal_replay"),
        _       => op == "access",
    };
    Some(companion_family_scope(family, read))
}

/// The scope family a companion-namespaced kind belongs to — `board` for `blackboard.*`, `tuple` for `tuple.*`,
/// `wiki` for `wiki.*` — or `None` for a kind outside the three. The doors that carry a kind in the **path** ask
/// this rather than [`companion_kind_scope`], because what they do with the kind fixes the verb: observing a
/// companion's request frames on a signal stream, or subscribing to its kind's mailbox, is a read of its contents
/// whatever the frames' verb, and serving a companion's kind on `rpc/serve` is answering its operations, a write
/// whatever the verb.
pub fn companion_kind_family(kind: &str) -> Option<&'static str> {
    match kind.split_once('.')?.0 {
        "blackboard" => Some("board"),
        "tuple"      => Some("tuple"),
        "wiki"       => Some("wiki"),
        _            => None,
    }
}

/// `{family}:read` or `{family}:write` for a family [`companion_kind_family`] returns, as the static strings the
/// scope table uses.
pub fn companion_family_scope(family: &str, read: bool) -> &'static str {
    match (family, read) {
        ("board", true)  => "board:read",  ("board", false) => "board:write",
        ("tuple", true)  => "tuple:read",  ("tuple", false) => "tuple:write",
        ("wiki",  true)  => "wiki:read",   ("wiki",  false) => "wiki:write",
        _ => "admin",
    }
}
#[cfg(all(feature = "gateway", feature = "tls"))]
pub use action_evaluator::{
    preflight, preflight_with_history, ActionEnvelope, ActionEvaluator, ActionMapping, AeEvidence, AeReference,
    Decision, DecisionKind, EvidenceState, Execution, check_fleet_bounds, FleetBoundsError, FleetCount, FleetCounter, FleetState, MAX_FLEET_SEATS, MAX_FLEET_WINDOW_MS, History, HistoryEntry,
    HistoryInput, HistoryLimit, HistoryRequest, HistoryScope, HistoryView, SeatClaim, FLEET_TALLY_CAVEAT, MandateBinding, MandateState, MappingKind, MappingStatus,
    PreflightRefusal, RecordKind, ReferenceEvaluator, Rule, Verdict, AE_EVIDENCE_SCHEMA, AE_REFERENCE_SCHEMA,
};
#[cfg(feature = "gateway")]
pub use gateway_caller::{GatewayDispatchError, ResolvedPrincipal};
#[cfg(feature = "gateway")]
pub use http::{GatewayPreflight, GatewayRefusal};
#[cfg(feature = "gateway")]
pub use route_facts::{ClassSource, DataClass, Destination, Locality, RefusedDestination, RouteFacts};
pub use gateway_caller::{
    CallerAttestation, CallerError, GatewayCaller, RequestPrincipal,
    CALLER_CONTEXT_VERSION, PRINCIPAL_ANONYMOUS,
    federation_principal, legacy_token_principal, named_token_principal, node_principal, oidc_principal, positional_token_principal,
};
pub use state_machine::{AgentPolicy, ExecutionState, AgentStateMachine, PolicyViolation};
pub use scatter::{ScatterError, ScatterResult};
pub use bulk::{BulkError, BulkServeHandle};
pub use mailbox::{MailboxHandle, MeshEvent};
pub use cluster_tuner::{accept_all, clamped, reject_all, ConfigPolicy, CONFIG_PREFIX};
pub use tuning_governor::{
    GovernIntent, GovernorSnapshot, HotParam, ParamDirective, ParamSnapshot, Ratchet,
    GOVERN_FLEET_KEY, GOVERN_INTENT_TTL_MS,
};
#[cfg(test)]
pub(crate) use tuning_governor::TuningGovernor;
pub use membership_governor::{MembershipAction, MembershipIntent, MEMBERSHIP_INTENT_TTL_MS, MEMBERSHIP_PREFIX};
#[cfg(feature = "consensus")]
pub use acceptor_guard::{acceptor_memory_empty_for_electorate, acceptor_promises_forgotten, electorate_persistence_refused};
pub use electorate::{
    electorate_records_refused, electorate_retirements_undecided, Completion, ElectorateDecl, ElectorateError, PredecessorDrop,
    Retirement, Superseded, ELECTORATE_CERT_PREFIX, ELECTORATE_SLOT_PREFIX, SAFETY_SLOT_FAMILIES,
};
#[cfg(feature = "consensus")]
pub use electorate::{MigrationPhase, MigrationState};
#[cfg(feature = "consensus")]
pub use migration::{migration_completions, migration_manifest_pages, migration_slots_carried};
// Legible Emergence — fleet diagnostics as data (localize · explain · diagnose). `GroupStatus` is
// reached via `FleetSnapshot.governed_groups` (the bare name is already the mesh-dashboard type).
pub use emergent::{
    FleetDiagnosis, FleetSnapshot, Finding, Severity, StoreConvergence, ThrottleEdge, ViewConfidence,
};
#[cfg(feature = "consensus")]
pub use lock_service::LockService;
#[cfg(feature = "consensus")]
pub use overlay_consistent::{ConsistencyError, Leadership, LeadershipBasis, LeaderTerm, LockGuard, DEFAULT_LEADER_LEASE};
#[cfg(feature = "consensus")]
pub use consensus_handle::ConsensusHandle;
pub use service_handle::ServiceHandle;
pub use capability_handle::CapabilitiesHandle;
#[cfg(feature = "compliance")]
pub use rbac::{role_key, RoleClaim, SignedRoleClaim, ROLE_PREFIX};
#[cfg(feature = "compliance")]
pub use audit::{
    audit_key, audit_stream_prefix, verify_chain, verify_chain_keys, verify_linked, verify_stream_from_genesis,
    AuditAction, AuditOutcome, AuditRecord, AuditSegments, AuditSigners, AuditSink, AuditTally, AuditVerifyError, SignedAuditRecord,
    AUDIT_PREFIX, KEY_LINK_TARGET, JOURNAL_CUT_TARGET,
};
#[cfg(feature = "compliance")]
pub use audit_start::{AuditSealed, ExplainedBranch, BRANCH_TARGET};
#[cfg(feature = "compliance")]
pub use audit_history::{AuditBasis, AuditDoubt, AuditKeyState, AuditStanding, JudgedRecord};
#[cfg(feature = "tls")]
pub use revocation::REVOCATION_PREFIX;
#[cfg(feature = "tls")]
pub use revocation_record::{Revocation, RevocationKind, RevocationRefused, SignedRevocation, MAX_REVOCATION_REASON};
#[cfg(feature = "compliance")]
pub use audit::{checkpoint_key, AuditCheckpoint, SignedAuditCheckpoint, AUDIT_CHECKPOINT_PREFIX};
// WS-D / D2: the client-side revocation inclusion-proof verifier + Merkle primitives, so an SDK or
// external auditor can check a `/gateway/transparency` proof without trusting the server.
#[cfg(feature = "compliance")]
pub use transparency::{leaf_hash, merkle_root, verify_inclusion, ProofStep};
#[cfg(feature = "compliance")]
pub use oidc::OidcConfig;
pub use mycelium_core::{KvHandle, LogEntry, MeshHandle};
pub use overlay_reliable::AckResult;
pub use sharding::ShardError;
pub use mycelium_core::{SchemaError, SchemaHandle, SchemaPublishResult};
#[cfg(feature = "llm")]
pub use prompt::{PromptTemplate, PromptSkillError, PromptSkillHandle};
#[cfg(feature = "llm")]
pub use llm::{LlmBackend, LlmResult, LlmError, OpenAiBackend, EchoBackend};
#[cfg(feature = "llm")]
pub use llm_handle::LlmHandle;
pub use mcp_handle::{McpHandle, McpToolRefused};

/// Cached roster entry for a single group, held in the short-lived `group_roster_cache`.
/// Only read by the consensus path's `cached_group_members_ctx`; the field/struct
/// remain populated unconditionally (cheap) but are dead without the `consensus` feature.
#[cfg_attr(not(feature = "consensus"), allow(dead_code))]
pub(super) struct RosterEntry {
    pub(super) members:    Vec<NodeId>,
    pub(super) fetched_at: Instant,
    /// Value of `KvState::grp_generation` at the time this entry was fetched.
    /// If the generation counter has advanced, the roster is stale and must be re-fetched.
    pub(super) grp_gen:    u64,
}

type RosterCache = Arc<papaya::HashMap<Arc<str>, Arc<RosterEntry>>>;

/// Gossip shard channel receivers, taken once by `start_gossip_loop`.
type GossipRxs = std::sync::Mutex<Option<Vec<mpsc::Receiver<(Bytes, u64, ForwardHint)>>>>;

/// Agent lifecycle state stored in an `AtomicU8`.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AgentState {
    Idle    = 0,
    Running = 1,
    Stopped = 2,
}

impl AgentState {
    pub(super) fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Idle,
            1 => Self::Running,
            _ => Self::Stopped,
        }
    }
}

/// The consensus signal kinds (`consensus_kind`), spelled out here because a node built without the `consensus`
/// feature still relays them and counts what it loses of them. Pinned equal to `consensus_kind` by
/// `the_watched_consensus_kinds_are_the_engines`.
pub(crate) const CONSENSUS_SIGNAL_KINDS: [&str; 4] = mycelium_core::signal::signal_kind::CONSENSUS_KINDS;

/// `{ kind: { door: count } }`, as `/stats` names them.
fn drops_by_kind_and_door<S: serde::Serializer>(drops: &[mycelium_core::signal::WatchedSignalDrops], to: S) -> Result<S::Ok, S::Error> {
    use mycelium_core::signal::SignalDropDoor;
    to.collect_map(drops.iter().map(|w| {
        (&w.kind, SignalDropDoor::ALL.iter().map(|d| (d.name(), w.at(*d))).collect::<std::collections::BTreeMap<_, _>>())
    }))
}

/// Snapshot of live protocol state.
///
/// `GET /stats` serves every field, under the field's name, because it serializes this.
#[derive(Debug, serde::Serialize)]
pub struct SystemStats {
    pub peers: usize,
    /// Live entries this node holds (tombstones are not entries).
    pub store_entries: usize,
    /// Tombstones this node holds, beside [`store_entries`](Self::store_entries), until the GC sweep collects them
    /// (`deprecations.md` §188).
    pub store_tombstones: usize,
    /// Live data writers — a writer task per peer, whether it holds a connected socket, is still dialling, or is in
    /// its reconnect backoff (mirrored by `gossip_peers_connected`). The peers whose writer holds a socket now are
    /// [`connected_peers`](crate::GossipAgent::connected_peers) (ER36, R11-09).
    pub cached_connections: usize,
    /// Pending message count per gossip shard (index matches shard number).
    pub gossip_shard_queue_depths: Vec<usize>,
    /// Number of gossip shards that have crashed while the agent is running.
    pub dead_shards: usize,
    /// `true` when the agent is not running (pre-`start` or post-`shutdown`),
    /// or when the GC task is alive. `false` only when the agent is running and
    /// the GC task has exited unexpectedly; tombstone expiry and subscription
    /// cleanup will have stopped.
    pub gc_alive: bool,
    /// `true` when the agent is not running (pre-`start` or post-`shutdown`),
    /// or when the health monitor task is alive. `false` only when the agent is
    /// running and the health monitor has exited unexpectedly; peer pings and
    /// peer eviction will have stopped.
    pub health_monitor_alive: bool,
    /// Number of entries in the process-wide key intern pool.
    /// Grows with distinct keys ever observed; never trimmed.
    /// Zero when `intern_keys = false` and no key has been interned.
    pub intern_pool_size: usize,
    /// Cumulative gossip frames dropped since agent creation on their way to a peer.
    ///
    /// Incremented by `set`, `delete`, `emit` and the forwarding of a received write when the gossip shard refuses the
    /// frame — full, or **dead** (a shard task that exited while the node runs; #953) — and by the shard worker when a
    /// peer writer's queue is full, when no writer can take its copy (a lost spawn claim), or when a respawned writer
    /// is closed at once (#953). A non-zero value means the agent lost frames: with `dead_shards` at 0 it is
    /// backpressure — raise `writer_channel_depth` or `gossip_channel_capacity`; with `dead_shards` above 0 (logged
    /// "Gossip shard N … dead", and `forward_closed` for relayed signals) a shard task has stopped and every frame for
    /// its keys is lost. A shard closed because the node is stopping is not counted: a clean shutdown raises none of #953's
    /// doors (`deprecations.md` §210), though a peer writer still counts the frames it holds when it stops (#867). A received signal's relay refused by its shard is counted by door instead
    /// (`signal_forwards_dropped`, `forward_closed`).
    ///
    /// A peer data writer counts here, too, every frame it accepted that **never left** (#867): taken during its
    /// reconnect backoff, held through a failed connect, oversize, or queued (or in hand before any write) when it
    /// stopped — the last also in [`frames_dropped_on_evict`](Self::frames_dropped_on_evict). A batch whose write
    /// failed is not here: [`frames_fate_unknown`](Self::frames_fate_unknown).
    pub dropped_frames: u64,
    /// This node's own writes that waited longer than a second for their log or for room in a gossip shard, and were
    /// answered (#1152): a slow disk, or a process without CPU. By wait: `gossip_local_write_slow_waits_total{wait}`.
    pub local_write_slow_waits: u64,
    /// This node's own writes that **stopped waiting** for their log (`wal_ack_timeout_ms`) or for room in a gossip shard
    /// (`gossip_room_timeout_ms`): each answered `unknown`, or not queued, and never held its caller longer (#1152). Any
    /// value above 0 names a disk or a shard to look at. By wait: `gossip_local_write_wait_timeouts_total{wait}`.
    pub local_write_wait_timeouts: u64,
    /// Cumulative frames of a peer data writer's batch whose write failed (an I/O error, the write stall) or was
    /// interrupted by an eviction or shutdown (#867). Some of a batch may have reached the peer, so these are
    /// **neither delivered nor dropped** — not in [`dropped_frames`](Self::dropped_frames). Rising beside
    /// `outbound_stalls` = a peer that stops reading; per writer, `WriterEntry::fate_unknown`.
    pub frames_fate_unknown: u64,
    /// Cumulative frames that never left a peer data writer because it stopped — evicted (SWIM, de-pin, shuffle,
    /// removal), shut down, or idled out in the instant a frame was accepted (#867). A subset of
    /// [`dropped_frames`](Self::dropped_frames): its eviction door.
    pub frames_dropped_on_evict: u64,
    /// Times an Individual-scoped frame (RPC request/response, consensus vote)
    /// had no direct route and fell back to flooding — or, with zero peers,
    /// was dropped outright. Correct behaviour, but non-zero under steady
    /// state means RPC-heavy pairs lack direct peering and pay relay latency.
    pub individual_flood_fallbacks: u64,
    /// Electorate routes this node holds (#874 PR 3a, `deprecations.md` §227): direct routes to proposers of its groups
    /// of at most `k` members, opened by the consensus listener. At most `k`,
    /// as resolved when each entry opened; the set does not shrink when `k` falls (it drains as entries release).
    pub electorate_routes: u64,
    /// `Individual` frames to a peer with an electorate route that flooded because the route's writer was not
    /// connected (dialling, backing off or gone; for a forwarding target or pin also routed, backing off) (§227). A sustained rise beside `individual_flood_fallbacks` says the routes are not holding.
    pub electorate_route_floods: u64,
    /// Number of background tasks currently tracked in the agent's `JoinSet`.
    ///
    /// Steady-state expected count (after `start()` completes):
    /// - **Core** (always): GC, health-monitor, anti-entropy, WAL-flush, signal-
    ///   reorder-buffer, capability-heartbeat, group-member-sync = **7**
    /// - **+N per gossip shard** (default 4 shards): writer + listener pair = **+8**
    /// - **+1 gateway** (when `gateway` feature enabled): Axum HTTP server = **+1**
    /// - **+1 per connected peer**: per-peer writer task
    /// - **+1 per live RPC/bulk call** while in flight
    ///
    /// Typical baseline on a 3-node cluster: ~17–20. A value growing unboundedly
    /// indicates task leaks; consult `task_handles` diagnostics.
    ///
    /// Note: per-request `bulk_serve` handler tasks are NOT included here because
    /// they are spawned outside the `JoinSet`; their count is in `active_bulk_handlers`.
    pub task_count: usize,
    /// Number of `bulk_serve` per-request handler tasks currently executing.
    ///
    /// These tasks are spawned outside the tracked `JoinSet` and are bounded by
    /// `GossipConfig::max_concurrent_bulk_handlers` (default 64). A value
    /// at the configured ceiling means the semaphore is dropping requests — raise
    /// `max_concurrent_bulk_handlers` or reduce the bulk call rate.
    pub active_bulk_handlers: u64,
    /// Bulk tickets this node did not hand to its `bulk_serve` handler, every reason (external
    /// review R7): an `https` ticket with no roots to verify the caller by, a payload over
    /// `max_bulk_payload_bytes`, a status other than 2xx, or a transport failure — the TLS
    /// verification of a caller's certificate included. Only the caller's timeout reports any of
    /// these to the caller; by reason, `mycelium_bulk_fetches_refused_total{reason}`.
    pub bulk_fetches_refused: u64,
    /// Cumulative commit-conflict detections by this node's consensus listener.
    ///
    /// Incremented when a `COMMIT` arrives carrying a **different** value for a
    /// slot whose existing commitment is still live (slots are commit-once;
    /// epoch-leased slots reopen only after lease expiry). Each detection means
    /// a raced double-commit, a buggy proposer, or a forged commit message —
    /// the listener refuses to endorse the conflicting value and logs a `warn!`.
    ///
    /// **Any non-zero value warrants investigation.** Namespace ownership of
    /// `consensus/` is promise-strength (convention, not mechanism): this
    /// counter is the tripwire that makes violations legible. Requires
    /// `start_consensus_listener` — nodes without a listener do not detect.
    pub commit_conflicts: u64,

    /// Slots whose **decided floor** (`consensus/decided/{slot}`, the ballot at or below which every
    /// acceptor refuses) or **ballot key** (`consensus/ballot/{slot}`, read by every draw) this node
    /// found more than `2^32` above every ballot it has itself observed for the slot — its own promise
    /// (never below its acceptance) and the ballots of verified COMMITs it processed; never the shared
    /// ballot key, which any member writes. Ballots are drawn one attempt at a time
    /// (`max(seen, floor) + 1`), so no history of a slot gets there; a member that writes `u64::MAX`
    /// into either key does, and with it makes the slot refuse every later ballot. Bounded: past 4096
    /// remembered slots, further anomalies are added per read rather than per slot.
    ///
    /// **Detection, not prevention** (the tripwire idiom, in Layer III): the floor is still obeyed and
    /// the refusal is unchanged — `consensus/decided/` is written by whichever node commits, so it is
    /// not self-owned and the `sys/` tripwire cannot see it. Counted once per slot, with one `warn!`.
    /// Any non-zero value warrants investigation. `0` without the `consensus` feature.
    pub consensus_decided_floor_anomalies: u64,

    /// Proposals this node ended because the slot's next ballot would exceed `u64::MAX` — a decided
    /// floor or ballot key at the ceiling, which no slot's history reaches (one ballot per attempt);
    /// each ended as a `Timeout` named `ballot_exhausted` rather than overflowing. `0` without the
    /// `consensus` feature.
    pub consensus_ballot_space_exhausted: u64,

    /// **Split decisions this node confirmed** (#1133 step 1): it held two live decided values for one
    /// `consensus/life/` slot. Four kinds, on `GET /stats` `consensus_split_decisions_by_kind` and the `kind` label of
    /// the gauge `mycelium_consensus_split_decisions`: `above_live` (a record of another value above a lower one that no
    /// release marker ends and that was live when the higher one arrived here — permanent, or a lease with more than
    /// `max_clock_drift_ms` left — confirmed only after a grace, so a marker in flight resolves it), `same_ballot` and
    /// `against_own_acceptance` (one ballot, two decisions, on an electorate's slot — confirmed at once), and
    /// `outside_safety_profile` (either of those on a slot this node does not know to be an electorate's, where a
    /// partition can produce it honestly). A lower lease within the drift bound of the arrival is counted on `/stats`
    /// `consensus_split_undeterminable` instead, never here.
    ///
    /// **Detection, not prevention**: nothing is refused, rewritten or reordered, and readers still take the top
    /// record. **Evidence of two decisions, not of who lied**: two merged defaults, a 2.32.0 member, CR30's carry gap
    /// with its switch off and a clock lagging past `max_clock_drift_ms` count here too, wherever this node holds both
    /// records. Both records and their arrivals are kept, bounded, in memory (`docs/operations/diagnostics.md`). A
    /// pending row confirms on the record collector's tick, which runs beside `start_consensus_listener`: a node without
    /// a listener keeps its `above_live` rows pending. `0` without the `consensus` feature.
    #[cfg_attr(not(feature = "consensus"), serde(skip))] // absent from `/stats` in a build that cannot raise it
    pub consensus_split_decisions: u64,
    /// `above_live` rows waiting out their grace now — a gauge: a release marker in flight resolves one, the grace's end
    /// confirms it. `0` without the `consensus` feature.
    #[cfg_attr(not(feature = "consensus"), serde(skip))] // absent from `/stats` in a build that cannot raise it
    pub consensus_split_decisions_pending: u64,
    /// The same value under another proposer or lineage above a live record of this slot (#1133): **not a split** —
    /// harmless for exclusivity, kept off the split count, gauge and alert — but the lower holder's release cannot end
    /// it. Confirmed after the same grace as `above_live`; reachable honestly only in a mixed fleet (a carry wrapping a
    /// pre-row-A acceptance of a value a live record holds). `0` without the `consensus` feature.
    #[cfg_attr(not(feature = "consensus"), serde(skip))] // absent from `/stats` in a build that cannot raise it
    pub consensus_same_value_other_identity: u64,

    /// Cumulative count of inbound (remote) writes to a `sys/` key this node
    /// owns — `sys/identity/{self}`, `sys/identity-signed/{self}`, `sys/identity-proof/{self}`,
    /// `sys/load/{self}`, `sys/role/{self}`, `sys/tuple/{self}/…`, `sys/caller-context/{self}` and
    /// `sys/consensus-accepted/{self}/…`. Only the named node should ever originate these.
    /// Counted only when the inbound write **changed what this node held** and this node did not
    /// write it: a gossip frame from another originator, or an anti-entropy entry that replaced a
    /// value this node held with a different one — never anti-entropy handing this node its own
    /// record back (a restart without persistence; since 2026-10-10, the adversarial review of #591);
    /// a remote write to one is a namespace-ownership violation.
    ///
    /// **Detection, not prevention** (mirrors [`commit_conflicts`](Self::commit_conflicts)):
    /// the offending write is still applied per LWW — Layer I stays ignorant of
    /// the namespace convention — and a `warn!` is logged. `sys/` ownership is
    /// promise-strength; this counter is the tripwire that makes a clobber
    /// legible. Signed keys (`identity`, `role`) additionally fail verification
    /// at read; unsigned keys (`load`, `tuple`) rely on this signal alone.
    pub sys_namespace_violations: u64,

    /// Cumulative inbound KV entries whose stamp was **beyond this node's drift bound** — physical
    /// time past this node's wall clock plus `max_clock_drift_ms` — at the three doors a remote stamp
    /// comes through: an anti-entropy entry, a `Data` frame, a `SignedData` frame (external-critique
    /// plan CR13, step 1; the per-door figures are on `GET /stats` `kv_future_stamps_by_door` and the
    /// `door` label of `mycelium_kv_future_stamps_total`). Always `0` when the bound is `0`.
    ///
    /// **Detection, not prevention**: the entry is applied, forwarded and persisted as before, and
    /// under last-writer-wins it holds its key until the wall clock passes its stamp. The node's own
    /// clock is clamped (`hlc.rs`, "Remote drift bound"); this counts the entries the clamp caught.
    ///
    /// **Evidence that a far-future stamp is in circulation, not of who sent it.** Three causes: a
    /// **peer's** clock is ahead; **this node's** clock is behind (by the bound minus the furthest
    /// any member's stamps run ahead, not only by the whole bound); and **honest senders with good
    /// clocks** — a node that has heard a stamp at or past the bound keeps its clock at its limit. If
    /// that stamp's logical counter was full (`u64::MAX`, or a member's choice) its next local write
    /// is stamped a millisecond past the limit, which every peer not ahead of it counts; otherwise
    /// its next writes are on the limit, which a peer even a millisecond behind counts. A stamp
    /// exactly on the bound with a full counter does the first and is itself never counted.
    ///
    /// Entries, not keys, senders or incidents: an entry the fleet already holds is counted again by
    /// anti-entropy on every round its bucket differs, and a member can raise the figure at will. A
    /// frame refused before the clamp is not counted. Entries read back from this node's own WAL or
    /// snapshot at start are not counted.
    pub kv_future_stamps: u64,

    /// Cumulative frames this node's gossip read loop refused because their origin is a **removed member**
    /// (closure plan C5): a `Ping`, `StateRequest`, `Signal`, `Data` or `SignedData` (for `SignedData`, the signer
    /// too) whose sender is on the removal ledger. The per-frame figures are on `GET /stats`
    /// `removed_member_frames_refused_by_frame` and the `frame` label of `gossip_removed_member_frames_refused_total`.
    ///
    /// **Detection, not prevention**: the refusal is C5's, unchanged. A rising figure is a removed member that does
    /// not know it was removed and keeps sending — on a session it opened before its removal, until the removal closes
    /// it (a short window: that session's next frame, [`sessions_closed_by_removal`](Self::sessions_closed_by_removal));
    /// otherwise on a session without TLS; or through a member that has not yet applied the removal and forwards its
    /// frames. Frames, not members, and not authenticated: on an unsigned frame any member
    /// can name a removed member as the origin. Not counted here: a frame dropped before the check (rate limit,
    /// the `Data` fast-path dedup, a decode error) and a removed member's SWIM datagrams (`SwimState::removed_refused`).
    /// On a TLS mesh a removed member is refused first at the handshake: [`mesh_handshakes_refused`](Self::mesh_handshakes_refused).
    pub removed_member_frames_refused: u64,

    /// Cumulative mesh TLS handshakes refused by the fleet's own certificate checks — the ones both verifiers run after
    /// the CA chain verified: a removed member's key (closure plan C5), no Ed25519 identity key, names that cannot be
    /// read, a client or consent certificate, a key its node revoked (a revocation this node counted). Both sides: a peer
    /// dialling in and a peer this node dials. The per-reason figures are on `GET /stats`
    /// `mesh_handshakes_refused_by_reason` and the `reason` label of `gossip_mesh_handshakes_refused_total`.
    ///
    /// **Detection, not prevention**: the refusals are unchanged. On a TLS mesh this is where a removed member that
    /// keeps redialling shows (`removed`); its frames — on a pre-removal session until it closes, on a session without TLS,
    /// or forwarded by members that have not applied the removal — show in
    /// [`removed_member_frames_refused`](Self::removed_member_frames_refused). Handshakes, not peers. A chain the
    /// fleet CA did not issue is rustls's refusal and is not counted. `0` without the `tls` feature.
    pub mesh_handshakes_refused: u64,

    /// Cumulative inbound mesh TLS sessions this node closed because the peer its certificate names was removed while
    /// the session was open (closure plan C5; #939's review): judged by the key the handshake authenticated, on the
    /// session's next frame after the removal, never by a frame's origin. One per session (a member usually holds two:
    /// its data writer and its control lane); a member that redials after its removal shows in
    /// [`mesh_handshakes_refused`](Self::mesh_handshakes_refused).
    /// A silent session is closed by `inbound_idle_timeout_secs` (300 s by default) instead (0 = never: such a session
    /// stays until the peer closes it). `0` without the `tls` feature.
    pub sessions_closed_by_removal: u64,

    /// Cumulative peers of another wire version refused: a connection closed at its first frame, or a failure-detector
    /// datagram dropped, before anything of it was decoded. A 2.x node keeps dialling and probing, so the figure climbs
    /// while one is configured to reach this node; the log names one a minute. On a TLS mesh its handshake is refused first.
    /// By door on `GET /stats` `wire_version_refused_by_door`.
    pub wire_version_refused: u64,

    /// Cumulative identity-anchor conflicts (identity-auth Phase 1b): a `sys/identity/{V}` KV
    /// entry introduced a key differing from `V`'s CA-anchored (mTLS-cert) key. A poisoning
    /// signal; may briefly rise on a legitimate rotation until the new key is re-anchored.
    /// `0` unless the `tls` feature is active and peers have been directly connected.
    pub identity_anchor_conflicts: u64,

    /// Cumulative count of capability advertisements this node **declined to
    /// resolve** because the advertiser did not hold a role required by the
    /// `sys/capauthz/{ns}/{name}` policy (WS-D / M6 · D5).
    ///
    /// **Detection, not prevention** (mirrors the tripwires above): the
    /// advertisement still propagates per LWW; this node simply routes around the
    /// unauthorized provider at resolve time and logs a `warn!`. A non-zero value
    /// means a provider is advertising a governed capability without the required
    /// signed role — investigate that node. Only counts under the `compliance`
    /// feature with a published policy.
    pub cap_authz_violations: u64,

    /// Cumulative count of **unsigned or unverified** `sys/capauthz/{ns}/{name}` policies met by a caller-facing
    /// read (ER35 PR B): a legacy unsigned record, or a signed one whose signer key, signature or path does not
    /// verify. Such a policy applies at `resolve` / `resolve_for_caller` only, as before; the widened doors ignore it.
    /// Re-issue it with `set_capability_authz` (signed). Counted once per policy per read. Planned: refused one MINOR
    /// later (`deprecations.md` §216).
    pub cap_authz_unsigned_policies: u64,

    /// Cumulative count of this node's **own locality withdrawn** (ER38 R11-05's follow-up): with no `locality_path`
    /// configured, a live `cap/{self}/locality/self` — this node's previous run's, restored from its store or arriving
    /// back from a peer — tombstoned. Counts the tombstones the store applied; a check that found nothing live,
    /// or a tombstone a higher-stamped copy beat under last-writer-wins, counts nothing. Expected: at most a handful after a restart that dropped the locality; a value that keeps rising means
    /// a peer keeps writing this node's locality key. Logged at most once per 10 s. (`deprecations.md` §220.)
    pub locality_withdrawals: u64,

    /// Cumulative count of **schema-version mismatches** detected at resolve
    /// (WS-F / Schema-Evo · E2): a provider matched the requested `(ns, name)`
    /// (and attributes) but advertised a different `schema_id` than the
    /// `CapFilter::with_schema(expected)` asked for.
    ///
    /// **Detection, not prevention** (the tripwire idiom): the mismatched
    /// provider is routed around (it never satisfies the schema-strict filter),
    /// but the drift is made legible instead of silently invisible. A non-zero
    /// value means producers and consumers in the cluster disagree on a schema
    /// version — register a migration (tier 3) or reconcile the versions.
    pub schema_mismatch: u64,

    /// Number of senders this node is currently **distributed-rate-limiting** (WS-C / M7): a sender
    /// whose *aggregate* observed inbound rate (summed across all observers via `sys/rate/`) crossed
    /// `rate_aggregate_threshold_fps`, so this node tightened its own inbound budget for it. `0`
    /// unless `rate_observation_enabled`. A node-local decision on shared evidence — never a cluster
    /// eviction. A sustained non-zero value names an abusive sender to investigate.
    pub rate_limited_senders: u64,

    /// Cumulative `rpc.result` / `bulk.result` signals that carried a pending call's nonce but came
    /// from a node the call was **not sent to** — ignored, never claimed (the real reply still
    /// arrives). Before this counter the reply interceptor claimed on nonce alone, so a peer that
    /// learned a nonce could pre-empt the legitimate reply and the caller timed out. A non-zero
    /// value names a misbehaving or misrouted peer (or a nonce reuse) to investigate — detection, not
    /// prevention. **What it does not see:** a signal's `sender` is written by the emitter and
    /// relayed, not authenticated per signal, so a peer that writes the expected target's id as its
    /// sender passes the claim and is not counted. The check closes the accidental case — a stray or
    /// late reply from another node — not a forger who knows both the nonce and the target.
    pub rpc_reply_sender_mismatches: u64,

    /// Cumulative inbound gossip connections this node closed because a bound elapsed (row B,
    /// post-360 hardening): the TLS handshake, or the first byte of the first frame, did not arrive within
    /// `handshake_timeout_ms`, or an established connection was silent for
    /// `inbound_idle_timeout_secs`. Each returned its `max_connections` permit. A steady rate with
    /// healthy peers suggests `inbound_idle_timeout_secs` is not above the fleet's
    /// `writer_idle_timeout_secs`; a burst names sockets that connect and never speak.
    pub inbound_connections_timed_out: u64,

    /// Cumulative gateway connections (`http_port`) closed because the TLS handshake, or the request's preface,
    /// did not arrive within `handshake_timeout_ms` (external review 2026-10-31, R5). Each returned its
    /// `gateway_max_connections` permit. A burst names sockets that connect to the gateway and never speak.
    pub gateway_connections_timed_out: u64,

    /// Cumulative times the gateway's accept loop found every `gateway_max_connections` permit held and stopped
    /// accepting until one returned (R5). Rising means the cap is reached: long-lived streams, a flood, or a cap
    /// below the load — and while it is reached `/health` and `/ready` wait with every other request.
    pub gateway_connection_cap_waits: u64,

    /// Gateway connections open at this moment, each holding a `gateway_max_connections` permit (R5).
    pub gateway_connections_open: u64,

    /// Cumulative inbound gossip connections closed because a frame **in progress** stalled — no byte
    /// for `peer_read_stall_timeout_ms`, or below `peer_min_rate_bytes_per_sec` (1 KiB/s by default) over the frame
    /// (#602's review, finding 1). Counted apart from
    /// [`inbound_connections_timed_out`](Self::inbound_connections_timed_out), which is silence
    /// between frames. Rising with a healthy peer means the link is slower than the floor.
    pub inbound_frames_stalled: u64,

    /// Times an inbound connection was left unread for a while, because this node held all the nonces it may: the one that brings most first. Above 0 a
    /// member floods, or the fleet brings more than some 40,000 new frames a second.
    pub seen_set_waits: u64,

    /// Cumulative inbound connections refused because their source address was already at
    /// `max_connections_per_source` (opt-in; always 0 when it is 0). Keys exact IPs.
    pub inbound_per_source_refused: u64,


    /// Cumulative outbound writer connections failed because the peer accepted no byte for
    /// `peer_write_stall_timeout_ms` (#602's re-review). Queued frames to that peer were dropped
    /// during the reconnect backoff. Rising for one peer means it is not reading.
    pub outbound_stalls: u64,

    /// Cumulative outbound dials (a peer data writer's or a control lane's) refused because the socket connected to
    /// itself: on a dial to a closed port on this host, the kernel's ephemeral source port can equal the destination
    /// port, and TCP's simultaneous open joins the socket to itself (#895). The socket is dropped before a byte is
    /// written, which releases the port the down peer must bind to come back; the dial fails as a connect failure.
    /// Any value = a peer on this host was down while this node dialled it.
    pub outbound_self_connects_refused: u64,

    /// Control lanes (B1, `docs/design/control-lane.md`) whose writer is live now — a second connection
    /// per peer for the closed set of control kinds. **Not** in
    /// [`cached_connections`](Self::cached_connections) or `gossip_peers_connected`, which count data
    /// writers; the lanes' gauge is `gossip_control_lanes_connected`.
    pub control_lanes_open: usize,
    /// Cumulative control-frame copies that entered a lane (B1). Each frame also went by the shared path.
    pub control_lane_sent: u64,
    /// Cumulative copies refused because the lane's channel (64 per peer) was full; the shared copy went.
    pub control_lane_full: u64,
    /// Cumulative lane connects that failed — under TLS, a peer's `max_connections_per_source` refusing
    /// the second connection shows here, a handshake refused after the TCP connect, and starts a 300 s
    /// backoff for that peer's lane; a TCP connect that fails (the peer down), or a handshake that times
    /// out, waits only the reconnect backoff. **Plaintext:**
    /// an accept-and-close refusal is not seen as a failed connect; the loss shows in
    /// [`control_lane_dropped`](Self::control_lane_dropped).
    pub control_lane_connect_failed: u64,
    /// Cumulative lanes closed because the peer's data writer is not connected. Under a per-source cap of
    /// 1 a lane can cost each new data writer one refused connect and one reconnect backoff (at
    /// `reconnect_backoff_secs = 0`, retries within the 50 ms yield tick).
    pub control_lane_yielded: u64,
    /// Cumulative copies a lane took and did not write (a failed connect or write, a yield). Not in
    /// [`dropped_frames`](Self::dropped_frames); the shared copy of each was sent.
    pub control_lane_dropped: u64,
    /// Cumulative copies refused before a lane: a kind outside the closed set, or over 64 KiB.
    pub control_lane_refused: u64,
    /// Cumulative requests of a control kind refused as replays by the envelope's replay window — the
    /// late twin of a lane's dual send, arriving after the seen-set forgot its nonce. Counted here
    /// **instead of** `GET /stats` `caller_envelopes_replayed`, so that counter
    /// stays a replay signal; a genuine replay of a control request lands here too (harmless: a repeat
    /// is answered from what the provider holds).
    pub control_late_duplicates: u64,
    /// How long the most recent successful lane connect (TCP + TLS handshake) took, in milliseconds; `0`
    /// before the first. The distribution is the `gossip_control_lane_connect_ms` histogram.
    pub control_lane_last_connect_ms: u64,

    /// The SWIM failure detector's local health multiplier, 1 (healthy) to 4 (identity-and-lifecycle
    /// §9 O15, #868): what this node's probe and suspicion timeouts are multiplied by, because its own
    /// timers have been firing late (a starved scheduler) or acks reached it after their probes timed
    /// out. Steps once a protocol period. Always 1 without `swim_failure_detector`.
    pub swim_local_health_multiplier: u32,
    /// Cumulative SWIM suspicions that reached their deadline and were **not** promoted to `Dead`
    /// because frames from the suspect had been read within the window (§9 O15) — liveness from
    /// traffic outweighing a probe that went unanswered. Once per suspicion.
    pub swim_suspicions_held_by_traffic: u64,
    /// Cumulative `Dead` facts gossiped by another member that this node took as a suspicion of its
    /// own, because it had accepted a frame from the member within its own window (§9 O15): another
    /// member's assessment does not close this node's links to a member it still hears.
    pub swim_gossiped_dead_held: u64,

    /// Cumulative `StateRequest`s this node did not answer because its anti-entropy reply to the
    /// same peer was still in flight — queued for, or being written to, that peer (row B). At most
    /// one reply per peer is in flight. **When the requester asks again depends on its failure
    /// detector** (#602's review, finding 7): with SWIM on (the default) it re-syncs each forwarding
    /// peer once per resync cooldown, so a skipped request is retried; with SWIM off a node sends a
    /// `StateRequest` only on first contact and when a bootstrap peer re-enters its active set, so a
    /// skipped one is **not** retried until such an event. What it misses is bounded by the reply
    /// still in flight, which carries the same divergent buckets as of its own request. Rising for
    /// one peer means that peer is not reading.
    pub anti_entropy_replies_skipped: u64,

    /// Cumulative signals dropped because a local subscriber's channel was full — the subscriber's
    /// own loss (row B). Since 2.32 a full subscriber no longer vetoes admission of its kind for every
    /// other subscriber; it drops its own copies, counted here.
    pub signal_handler_drops: u64,

    /// Cumulative Cluster-, Group- and Groups-scope signals received from a peer and **shed** by the load-adaptive
    /// boundary before any subscriber here saw them (admitted with probability `1 − max(kind fill, shard fill)`).
    /// The nonce is already in the seen-set, so a relayed copy of a shed signal is dropped too; nothing re-sends it.
    pub signals_shed_inbound: u64,

    /// Cumulative signals this node emitted and shed by the same rule before its own subscribers saw them.
    pub signals_shed_local: u64,

    /// **Whether anyone forwards to this node, by its own reading** (#917): consecutive health ticks on which no
    /// signal frame arrived from a peer while this node knew one. A node in no peer's forwarding set — a seed every
    /// node bootstraps to, when its rendezvous keepers have all lost it from their views — reads a rising streak
    /// whatever the fleet sends. So does a node of a fleet that sends no signal: read it beside the fleet's traffic.
    /// Resets to `0` on the tick after a frame arrives.
    pub inbound_signal_silent_rounds: u64,

    /// Cumulative received signals whose relay onward was refused by a full gossip shard.
    pub signal_forwards_dropped: u64,

    /// Cumulative signals this node emitted that were not queued to a gossip shard (the shard full, or the node
    /// shutting down). A full shard is also in `dropped_frames`.
    pub signal_emits_unqueued: u64,

    /// What this node lost of each consensus signal kind, by door (`SignalDropDoor`): shed on receipt, shed on
    /// emit, relay refused by a full shard, a full subscriber channel, emit not queued, relay refused by a dead shard
    /// (`forward_closed`, #953). Sorted by kind. The two shed doors are
    /// structurally 0: consensus kinds are never shed (`mycelium_core::signal::never_shed`).
    #[serde(serialize_with = "drops_by_kind_and_door")]
    pub consensus_signal_drops: Vec<mycelium_core::signal::WatchedSignalDrops>,

    /// Cumulative client serve streams (`GET /gateway/rpc/serve/{kind}`) closed because a receiver this node
    /// serves the kind with itself registered for their kind (post-360 row R; `rbac.md`). Rising means an
    /// SDK worker and an in-process handler are contending for one kind on this node — serve it one way.
    pub signal_client_evictions: u64,

    /// Cumulative signal kinds the sender log evicted, least recently seen first, to make room at
    /// [`SIGNAL_LOG_MAX_KINDS`](mycelium_core::signal::SIGNAL_LOG_MAX_KINDS) (row B; #602's review).
    /// Kinds with a local handler or that were queried are never evicted. Non-zero means some sender
    /// is inventing kinds, or the fleet uses more kinds than the bound.
    pub signal_log_kinds_evicted: u64,

    /// Cumulative new signal kinds the sender log refused because every tracked kind was exempt
    /// from eviction (subscribed or queried). Non-zero means this node subscribes to or queries more
    /// kinds than [`SIGNAL_LOG_MAX_KINDS`](mycelium_core::signal::SIGNAL_LOG_MAX_KINDS).
    pub signal_log_kinds_refused: u64,

    /// Directory syncs passed over on a pre-existing ancestor of a journal, a companion WAL or the
    /// `[persistence]` directory, since the process started — the ancestor's filesystem does not do
    /// directory fsync (`EINVAL`, `ENOTSUP`) or the process may not read it (external review
    /// 2026-10-31 R6; [`dir_syncs_passed_over`](crate::dir_syncs_passed_over),
    /// `gossip_dir_syncs_passed_over_total`). Process-wide, not per node. Non-zero means an entry
    /// above the data directory may not survive a power loss; the first case is logged by name.
    pub dir_syncs_passed_over: u64,
}

/// The in-flight RPC/bulk correlation map: nonce → (the node the call was sent to, the waiting
/// receiver, the registration id of the [`rpc::PendingReply`] or [`rpc::Replies`] that owns the entry). Only a reply
/// from that node claims the entry; only its owner removes it.
pub(crate) type RpcPending = Arc<std::sync::Mutex<std::collections::HashMap<u64, Pending>>>;

/// Who is to answer a call, where the answer goes, the registration's id, when it was made, in monotonic nanoseconds, and the name of the target's process as known when
/// the call was sent; 0 for none.
pub(crate) type Pending = (crate::node_id::NodeId, ReplyTo, u64, u64, u64);

/// Where the reply to a registered call goes.
pub(crate) enum ReplyTo {
    /// The first reply, which ends the registration ([`rpc::PendingReply`]).
    Once(tokio::sync::oneshot::Sender<crate::signal::Signal>),
    /// Every reply, until its owner ends the registration ([`rpc::Replies`]). Full, a reply is dropped.
    Every(tokio::sync::mpsc::Sender<crate::signal::Signal>),
}

// The old 22-field `TaskCtx` God Object has been split (ROADMAP §v2.0 M1): `CoreCtx`
// (the Layers I+II infrastructure bundle) and `ReplyInterceptor` now live in the
// `mycelium-core` crate, imported at the top of this module. `TaskCtx` below wraps
// `Arc<CoreCtx>` and adds the Layer III+ fields; `GossipAgent` holds `Arc<TaskCtx>`
// (and so do the tasks), breaking the agent↔task reference cycle.

/// The loops a node cannot do without, each with a flag that its task's end clears, and its data writers: what
/// [`SystemStats`] reads beside the layers' own state.
#[derive(Default)]
pub(crate) struct NodeLoops {
    pub(super) shards: Vec<Arc<AtomicBool>>,
    pub(super) gc: Arc<AtomicBool>,
    pub(super) health_monitor: Arc<AtomicBool>,
    pub(super) writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
}

impl NodeLoops {
    /// How many of `gossip_shard`, `gc` and `health_monitor` have ended, if the node is `running`: one that ended because the
    /// node stopped is no dead loop.
    pub(crate) fn dead(&self, running: bool) -> [(&'static str, usize); 3] {
        let ended = |a: &AtomicBool| usize::from(running && !a.load(Ordering::Relaxed));
        [("gossip_shard", self.shards.iter().map(|a| ended(a)).sum()), ("gc", ended(&self.gc)), ("health_monitor", ended(&self.health_monitor))]
    }
}

/// The full infrastructure bundle: [`CoreCtx`] (Layers I+II) plus the Layer III+ fields
/// (capability / service / consensus / compliance). Held in a single `Arc`, cloned into
/// every background task and typed handle. `Deref`s to `CoreCtx`, so the ~380 existing
/// `ctx.<core-field>` access sites are unchanged.
pub(crate) struct TaskCtx {
    /// What [`SystemStats`] reads of the node itself.
    pub(crate) loops: NodeLoops,

    /// Layers I + II substrate context. Will live in `mycelium-core` (M1).
    pub(crate) core: Arc<CoreCtx>,

    /// The schedules this node runs — `GossipAgent::run_schedule` (adopter-surface Y2) and the gateway's run stream
    /// for a client (Y12) — by id: a second loop for one id would share its candidacy and tombstone it on drop, so it
    /// is refused.
    pub(crate) schedules_running: Arc<papaya::HashMap<Arc<str>, ()>>,

    // ── Capability subsystem ─────────────────────────────────────────────────────
    // The soft-state readiness flag (formerly `caps_advertised`) moved to
    // `CoreCtx::soft_state_advertised` in v2 M3 — the persist loop that flips it is
    // pure Layer I. Read it via `self.soft_state_advertised` (Deref) as before.
    /// Shared registry for the consolidated `declare_requirement` opacity watcher.
    /// A single background task reads from this instead of one task per requirement.
    pub(crate) filter_opacity_registry: Arc<capability_ops::FilterOpacityRegistry>,

    /// **This node's acceptor memory: `slot → (ballot, accepted value)`.**
    ///
    /// Shared deliberately between the two roles a node plays. The voter task and the proposer
    /// used to keep *separate* memories — the listener's were task-local `seen_ballot` /
    /// `voted_value`, and the proposer's ballot loop self-voted unconditionally without consulting
    /// them. A node could therefore accept `v_X` at ballot 1 as an acceptor and propose-and-
    /// self-vote `v_Y` at ballot 1 as a proposer: **equivocating with itself**, through the one
    /// voter that never has to send a message to vote. Two proposers could then each reach quorum
    /// and commit different values at one ballot — the violation
    /// `ConsensusMsg::VoteForValue`'s binding exists to prevent, reached by the route binding does
    /// not cover.
    ///
    /// The property both roles now obey: *a node casts at most one vote per ballot, for exactly
    /// one value, whichever role it is playing when it casts it.* Proposing a value **is**
    /// accepting it.
    ///
    /// `papaya`, not a lock — so no lock-order row. Every mutation is a compare-and-set and is
    /// therefore retry-safe, per the `compute` rule in
    /// [lock-free-and-atomics](../../docs/wiki/dev/concurrency/lock-free-and-atomics.md).
    #[cfg(feature = "consensus")]
    pub(crate) consensus_accepted: Arc<crate::consensus::AcceptorMemory>,
    /// **The own claims a lock door is waiting to hear of** (#1116): `(slot, digest of the door's value)` → the token
    /// of the envelope this node's proposer claimed in its own acceptor memory, `None` until it claims. A door
    /// registers before proposing and removes on return ([`OwnClaimWatch`](crate::consensus::OwnClaimWatch)), so the
    /// map holds only acquires in flight. `papaya`, not a lock: no lock-order row; the update is a pure function.
    #[cfg(feature = "consensus")]
    pub(crate) own_claim_watch: crate::consensus::OwnClaims,
    /// **The split-decision detector** (#1133 step 1; [`split_decision`]): evidence rows, first arrivals, lease markers
    /// seen and the last signed COMMIT per slot, each bounded. `papaya` only, not a lock — no lock-order row.
    #[cfg(feature = "consensus")]
    pub(crate) split_decisions: Arc<split_decision::SplitDetector>,
    /// Consensus messages this node's engine received and did not act on, by why — a payload that did not decode
    /// or verify, and proposals its acceptor abstained from while opaque (`/stats` `consensus_messages_refused`).
    #[cfg(feature = "consensus")]
    pub(crate) consensus_refused: crate::consensus::ConsensusRefused,
    /// Serialises writing this node's durable acceptor records (`persist_acceptor`) with collecting
    /// them (`ConsensusEngine::forget_acceptor`, row A C2), so a collection's tombstone can never land
    /// after — and erase — the record of a promise made while it ran. Lock-order row 56: held across
    /// one synchronous store apply (which takes row 7, a leaf), never across an `await`.
    #[cfg(feature = "consensus")]
    pub(crate) acceptor_records: std::sync::Mutex<()>,
    /// Short-lived cache of group membership lists keyed by group name.
    /// Invalidated generation-based: `KvState::grp_generation` is bumped (Release)
    /// whenever a `grp/` key changes; the cache reader loads it with Acquire so it
    /// never sees a stale roster after observing the new generation value.
    #[cfg_attr(not(feature = "consensus"), allow(dead_code))]
    pub(crate) group_roster_cache: RosterCache,
    /// WS-C M9 tuning governor — the auto-tuner gate fed by local API (sovereign) +
    /// gossiped `sys/govern/` fleet intents (reconciled, local-wins, evaporating).
    pub(crate) tuning_governor: Arc<tuning_governor::TuningGovernor>,

    // ── LLM skill registry ───────────────────────────────────────────────────────
    /// Maps `"{ns}/{name}"` → LLM backend. Template is read from KV on every
    /// invocation; only the backend reference is cached here.
    #[cfg(feature = "llm")]
    pub(crate) llm_skills: llm::LlmSkillRegistry,
    /// The live registrations of each prompt skill's backend on this node, newest last (ER10): `llm_skills` holds
    /// the newest one's backend, and dropping a handle restores the older one's — so a handle withdraws only the
    /// registration it made, whether or not the two share one backend object.
    #[cfg(feature = "llm")]
    pub(crate) llm_skill_holders: Arc<mycelium_core::kv_persist::Registrations<Arc<dyn llm::LlmBackend>>>,
    /// First-registration gate for the `llm.invoke` dispatch loop. `swap(true)`
    /// so exactly one loop spawns even when two `register_prompt_skill` calls
    /// race (a `was_empty` check-then-act could spawn two loops, each receiving
    /// every invoke signal → duplicate RPC responses).
    #[cfg(feature = "llm")]
    pub(crate) llm_dispatch_spawned: std::sync::atomic::AtomicBool,
    /// The in-flight sets of the acked mailbox streams, one per `mailbox/{node}/{kind}/` prefix, held
    /// weakly (`mailbox::open_mailbox_acked`; #613's review). Lock-free.
    pub(crate) mailbox_in_flight: mailbox::MailboxInFlight,
    /// #874 PR 3a: the electorate routes (`electorate_routes`), shared with the gossip shards (which read them) and
    /// the health monitor (which releases them). Lock-free.
    pub(crate) electorate_routes: Arc<electorate_routes::ElectorateRoutes>,

    // ── Service layer ────────────────────────────────────────────────────────────
    /// Bulk-transport adapter: staging map, HTTP port, pooled HTTP client.
    pub(crate) bulk_transport: Arc<bulk::BulkTransport>,
    /// In-flight RPC/bulk correlation map for O(1) reply dispatch.
    /// Key: correlation nonce (first 8 bytes of result payload, LE). Value: the node the call was
    /// sent to — the only sender whose reply may claim it — and the waiting oneshot.
    /// The connection handler's fast-path removes the entry and fires the
    /// oneshot instead of fanning out through signal_handlers.
    pub(crate) rpc_pending: RpcPending,
    /// Replies that matched a pending call's nonce but came from a node the call was not sent to
    /// (`SystemStats::rpc_reply_sender_mismatches`). Each is ignored, not claimed: before this
    /// counter existed the interceptor claimed on nonce alone and the oneshot was consumed either
    /// way, so a peer that learned a nonce could make the real reply undeliverable. `sender` is
    /// emitter-written (see `SystemStats::rpc_reply_sender_mismatches`), so this closes the
    /// accidental case, not a forger that writes the target's id.
    pub(crate) rpc_reply_sender_mismatches: Arc<AtomicU64>,

    // ── Layer III — Consensus ────────────────────────────────────────────────────
    /// Cumulative commit-conflict detections (see `SystemStats::commit_conflicts`).
    /// Incremented by the consensus listener's tripwire; Relaxed ordering —
    /// purely diagnostic, surfaced via `system_stats()` and `/stats`.
    pub(crate) commit_conflicts: Arc<AtomicU64>,
    /// Per-slot commit-conflict counts (Legible-Emergence Phase 2 "hot slots"): the consensus
    /// listener's tripwire records each conflicting slot here (lock-free papaya, incremented via
    /// `compute`). Read by the fleet snapshot; empty when there are no conflicts / no consensus.
    // Read only by the `gateway` fleet snapshot; written only by the `consensus` tripwire — so no
    // single feature makes it both, and it is legitimately unread in a gateway-free build.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    pub(crate) commit_conflict_slots: Arc<papaya::HashMap<Arc<str>, u64>>,
    /// Slots whose `consensus/decided/{slot}` floor this node found **implausibly far** above every
    /// ballot it has observed for the slot — the Layer III tripwire in `ConsensusEngine::decided_floor`
    /// (see `SystemStats::consensus_decided_floor_anomalies`, which is this set's size). One entry per
    /// slot, so each is counted and logged once. `papaya`, not a lock — no lock-order row; `insert` is
    /// a single atomic operation with no closure.
    pub(crate) decided_floor_anomaly_slots: Arc<papaya::HashSet<Arc<str>>>,
    /// Ballot-tripwire anomalies on slots past the set's cap (`consensus::ANOMALY_SLOTS_CAP`) — counted
    /// per read, since they cannot be deduplicated; added to `consensus_decided_floor_anomalies`.
    pub(crate) decided_floor_anomalies_unrecorded: Arc<AtomicU64>,
    /// Per slot, the highest ballot of a verified COMMIT this node processed — the ballot tripwire's
    /// evidence of what a slot's history really reached (never the shared ballot key, which any
    /// member writes). Bounded at `consensus::VERIFIED_BALLOTS_CAP`; `compute` with a pure max.
    #[cfg(feature = "consensus")]
    pub(crate) consensus_verified_ballots: Arc<papaya::HashMap<Arc<str>, u64>>,
    /// P2: the verified electorate per group (`electorate::view` refreshes it from the committed chain,
    /// adopting an epoch only when its certificate verifies). Lock-free; a pure insert of a newer epoch.
    #[cfg(feature = "consensus")]
    pub(crate) electorates: Arc<papaya::HashMap<Arc<str>, Arc<electorate::ElectorateDecl>>>,
    /// Electorate records refused (not adopted), so each is counted once — bounded at 4096.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_refused: Arc<papaya::HashSet<Arc<str>>>,
    /// P2's gate, per electorate group (`consensus::FenceState`): whether this node closed the group for its
    /// retirement, the ordinary, closing and genesis claims in flight, and the genesis attempts it touched and
    /// adopted. Every claim and adoption on the group passes one `compute` on its key, so they are ordered there
    /// (rounds 2 and 4 of #601's review). The durable record of the same facts is the acceptor memory for the group's
    /// retirement and genesis slots, and the verified retirement.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_fences: Arc<papaya::HashMap<Arc<str>, crate::consensus::FenceState>>,
    /// Slots this node's acceptor **withholds every answer for** until the next start: an inbound copy of its own
    /// durable record held a promise or acceptance its memory did not (`acceptor_guard`, forgotten-promise detection).
    /// Lock-free; a pure insert, read on every prepare and proposal.
    #[cfg(feature = "consensus")]
    pub(crate) acceptor_withheld: Arc<papaya::HashSet<Arc<str>>>,
    /// The acceptor guard's once-only notices (a warning per group or record), one bounded set per kind — `acceptor_guard`.
    #[cfg(feature = "consensus")]
    pub(crate) acceptor_notices: Arc<acceptor_guard::NoticeSets>,
    /// P2: each group's verified retirement, cached once its certificate verified.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_retired: Arc<papaya::HashMap<Arc<str>, Arc<electorate::Retirement>>>,
    /// P2: each verified completion, keyed `{group}\0{predecessor}` (`electorate::migration_key`).
    #[cfg(feature = "consensus")]
    pub(crate) electorate_completed: Arc<papaya::HashMap<Arc<str>, Arc<electorate::Completion>>>,
    /// P2: each verified drop, keyed `{group}\0{predecessor}`.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_drops: Arc<papaya::HashMap<Arc<str>, Arc<electorate::PredecessorDrop>>>,
    /// P2: the progress of this node's own completion runs, keyed `{group}\0{predecessor}` — the carry set's size
    /// and how many slots are carried — for `migration_state` and the gateway. In memory; a restart re-enumerates.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_migrations: Arc<papaya::HashMap<Arc<str>, migration::Progress>>,
    /// P2: the groups a completion run is in progress for on this node — one per group at a time.
    #[cfg(feature = "consensus")]
    pub(crate) migrations_running: Arc<papaya::HashSet<Arc<str>>>,
    /// P2: the highest genesis epoch with a committed record per group, the groups with a committed retirement
    /// record and the completions with one (`{group}\0{predecessor}`) — all from the watched rescan of
    /// `consensus/committed/electorate/`.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_epochs_known: Arc<papaya::HashMap<Arc<str>, u64>>,
    #[cfg(feature = "consensus")]
    pub(crate) electorate_retire_known: Arc<papaya::HashSet<Arc<str>>>,
    #[cfg(feature = "consensus")]
    pub(crate) electorate_carried_known: Arc<papaya::HashSet<Arc<str>>>,
    #[cfg(feature = "consensus")]
    pub(crate) electorate_dropped_known: Arc<papaya::HashSet<Arc<str>>>,
    /// Watches `consensus/committed/electorate/` so the fleet's electorate list is rescanned only when it
    /// changed (round 2, finding 5); with the generation last scanned.
    #[cfg(feature = "consensus")]
    pub(crate) electorate_records_watch: Arc<std::sync::OnceLock<tokio::sync::watch::Receiver<u64>>>,
    #[cfg(feature = "consensus")]
    pub(crate) electorate_records_scanned: Arc<AtomicU64>,
    #[cfg(feature = "consensus")]
    pub(crate) electorate_groups_known: Arc<papaya::HashSet<Arc<str>>>,
    /// Proposals this node ended because the slot's next ballot would exceed `u64::MAX`
    /// (see `SystemStats::consensus_ballot_space_exhausted`).
    pub(crate) ballot_space_exhausted: Arc<AtomicU64>,

    /// Legible-Emergence Phase 3: the bounded, HLC-stamped **event ring** — the per-node source the
    /// `explain` fan-out assembles in causal order. Always allocated (tiny); recorded to only when
    /// `emergent_detectors_enabled` (RT4 always-on-when-enabled). Lock #: leaf, short critical
    /// section, never across `await`.
    pub(crate) event_ring: Arc<emergent::EventRing>,

    /// Legible-Emergence Phase-1 gauge: count of governed groups currently in a **confirmed**
    /// membership conflict (observed `grp/` count outside the governor's `[min,max]`, sustained
    /// past hysteresis). Set each tick by [`emergent::run_emergent_detectors`]; `0` unless
    /// `emergent_detectors_enabled`. Relaxed — diagnostic; surfaced on `/stats`.
    pub(crate) governed_group_conflicts: Arc<AtomicU64>,

    /// Legible-Emergence Phase-1 gauge (P6): count of required capabilities currently with **zero
    /// fresh providers visible from this node**, confirmed past hysteresis. Set by the detector
    /// loop; `0` unless `emergent_detectors_enabled`. Relaxed — diagnostic; on `/stats`.
    pub(crate) capability_coverage_gaps: Arc<AtomicU64>,
    /// **P10** — the largest share (integer percent) of the fleet's live single-writer roles held by
    /// one node, as last read by the detector loop. `0` when the loop does not run, or when there is
    /// too little to read; the trip is a *sustained* share, not this instantaneous value.
    pub(crate) role_concentration_pct: Arc<AtomicU64>,

    /// Legible-Emergence Phase-1 gauge (P2): count of (group, node) pairs whose membership is
    /// currently **flapping** (≥ threshold join/leave transitions within the flap window). Set by
    /// the detector loop; `0` unless `emergent_detectors_enabled`. Relaxed — diagnostic; on `/stats`.
    pub(crate) membership_flaps: Arc<AtomicU64>,
    /// [`membership_flaps`](Self::membership_flaps) per group, for the fleet diagnosis (ER31, R9-06): group → its
    /// flapping pairs, groups with none absent. Written by the detector loop only; papaya, no lock.
    pub(crate) membership_flaps_by_group: Arc<papaya::HashMap<Arc<str>, u64>>,
    /// Membership intents with an inverted band (`min > max`) the governor found and read as absent, counted per pass
    /// (ER31, R9-10). Relaxed — diagnostic; on `/stats`.
    pub(crate) membership_intents_inverted: Arc<AtomicU64>,

    /// v3 item 4 — the node's control profile (`control::Profile::as_u8`; `0` is `Legacy`, the
    /// default, under which no governor consults the confidence predicate). Set by
    /// `set_control_profile`, read by each governor once per pass. Relaxed: a change takes effect on
    /// the next pass, which is the granularity an operator can observe anyway.
    pub(crate) control_profile: AtomicU8,
    /// v3 item 4 tripwire: how many actions an enforcing profile *would* have held, counted under
    /// `Observe`. Detection, not prevention — the number an operator watches before enforcing.
    pub(crate) control_would_hold: Arc<AtomicU64>,
    /// v3 item 4 PR 4b tripwire: boundary releases (`BOUNDARY_TRANSPARENT`) held by the opacity
    /// gate's release spacing. A rising count is a boundary that would otherwise flap.
    pub(crate) opacity_releases_spaced: Arc<AtomicU64>,

    /// Legible-Emergence Phase-1 gauge (P3): count of (node, kind) pairs whose opacity is currently
    /// **oscillating** (≥ threshold opaque/transparent toggles within the window — pheromone
    /// hunting). Set by the detector loop; `0` unless `emergent_detectors_enabled`. On `/stats`.
    pub(crate) opacity_oscillations: Arc<AtomicU64>,

    /// Cumulative capability-authorization rejections at resolve (WS-D / M6 · D5;
    /// see `SystemStats::cap_authz_violations`). Relaxed — diagnostic.
    pub(crate) cap_authz_violations: Arc<AtomicU64>,

    /// Unsigned or unverified capauthz policies met by caller-facing reads (ER35 PR B; see
    /// `SystemStats::cap_authz_unsigned_policies`). Relaxed — diagnostic.
    pub(crate) cap_authz_unsigned_policies: Arc<AtomicU64>,

    /// This node's own locality withdrawn (see `SystemStats::locality_withdrawals`). Relaxed — diagnostic.
    pub(crate) locality_withdrawals: Arc<AtomicU64>,

    /// Cumulative schema-version mismatches at resolve (WS-F / Schema-Evo · E2;
    /// see `SystemStats::schema_mismatch`). Relaxed — diagnostic.
    pub(crate) schema_mismatch: Arc<AtomicU64>,

    /// Governance changes accepted through `/gateway/govern/*`, and those that left no audit record — a
    /// build without `compliance`, or a seal that failed (no `[tls]` identity). On `/stats` as
    /// `governance_changes` / `governance_unaudited`. Relaxed — diagnostic.
    #[cfg(feature = "gateway")]
    pub(crate) governance_changes: Arc<AtomicU64>,
    #[cfg(feature = "gateway")]
    pub(crate) governance_unaudited: Arc<AtomicU64>,

    /// Head of this node's tamper-evident audit chain (WS2). `audit()` seals a
    /// record under this lock so the per-node chain stays linear, then releases
    /// it before writing to KV. Lock #8 in the lock-order table (leaf).
    #[cfg(feature = "compliance")]
    pub(crate) audit_chain: Arc<std::sync::Mutex<audit::AuditChainState>>,
    /// What this node keeps to judge audit history by.
    #[cfg(feature = "compliance")]
    pub(crate) audit_history: Arc<audit_history::AuditHistory>,
    /// Optional runtime action evaluator (AE slice), set via `with_action_evaluator`. Absent =
    /// the gateway preflight is inert and dispatch behaves exactly as before.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) action_evaluator: std::sync::OnceLock<Arc<dyn action_evaluator::ActionEvaluator>>,
    /// The policy revision an operator has reported as deployed, set via
    /// [`GossipAgent::set_deployed_policy_revision`]. The gateway puts it on every envelope as
    /// `expected_policy_revision`, which is what lets the seam's stale-policy check fire at all:
    /// without a second opinion there is nothing to compare a decision's revision against.
    ///
    /// `ArcSwapOption` rather than a lock, deliberately: a policy reload replaces it, the read is
    /// on the dispatch path, and adding a `Mutex` here would mean adding a row to the lock-order
    /// table for a value that is only ever wholly replaced.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) deployed_policy_revision: arc_swap::ArcSwapOption<String>,
    /// The node-local evidence journal (AE0 §5), set via
    /// [`GossipAgent::with_evidence_journal`]. Absent = decisions are enforced but not recorded,
    /// which `with_action_evaluator` warns about.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) evidence_journal: std::sync::OnceLock<Arc<evidence_journal::EvidenceJournal>>,
    /// The actor histories this point keeps from that journal (post-360 row K) — what an evaluator that
    /// asks for history decides on. Set with the journal; absent without one, and a history an evaluator
    /// asks for is then `Unavailable`.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) history_index: std::sync::OnceLock<Arc<evidence_journal::HistoryIndex>>,
    /// The causal exposure policy (adopter-surface Y5), set via [`GossipAgent::with_exposure_policy`]: the
    /// `[[rule]]`s with an `exposure` table. Absent = the gateway's doors hold nothing on exposure.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) exposure_policy: std::sync::OnceLock<Arc<exposure::ExposurePolicy>>,
    /// Where an actor's unresolved closure is read (Y5), set via [`GossipAgent::with_exposure_source`] — the
    /// external-effect reconciler. Absent with a policy attached = every selected request is not established.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) exposure_source: std::sync::OnceLock<Arc<dyn exposure::ExposureSource>>,
    /// What the exposure policy judged, held and would have held (Y5).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) exposure_counters: exposure::ExposureCounters,
    /// The RPC kinds a companion's take or claim door serves (adopter-surface Y11), set via
    /// [`GossipAgent::register_door_kind`]: a raw `rpc/call`, `scatter` or reliable emit of one runs that door's
    /// decision here — a gateway that hosts no such companion registers none, and passes the call undecided.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) door_kinds: papaya::HashMap<Arc<str>, (&'static str, door::DoorKindResource)>,
    /// Whether this node's fleet-tally heartbeat is running (row K2) — started by its first permit under a
    /// [`HistoryScope::FleetTally`] rule, stopped at shutdown.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) ae_tally_heartbeat: std::sync::atomic::AtomicBool,
    /// Orders this node's tally writes (row K2, #642's review N7): a permit's read-modify-write and an aged entry's
    /// read-then-delete. A leaf: nothing is taken under it but the KV store's own apply (lock-order row 67).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) ae_tally_lock: std::sync::Mutex<()>,
    /// The gateway's execution authority (Boundary H A1), set via `with_execution_authority`.
    /// Absent = the gateway binds no mandate, exactly as before.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) execution_authority: std::sync::OnceLock<Arc<gateway_authority::ExecutionAuthority>>,
    /// Critique plan row CR2: this node's own record of the grant uses its doors made — the journal under
    /// `[persistence]` and its fold (`grant_use::GrantUseLedger`, lock-order row 79).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_uses: Arc<grant_use::GrantUseLedger>,
    /// Identity-and-lifecycle I7-S, PR 2: the answers this node gave to grant requests — the journal under
    /// `[persistence]`, its fold, and the start fence (`grant_spent::SpentDecisions`, lock-order row 85).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_decisions_spent: Arc<grant_spent::SpentDecisions>,
    /// Identity-and-lifecycle I4, PR 2: the calls this gateway minted a `call:` mandate for, and its counters.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) call_issuer: call_issuer::CallIssuer,
    /// Identity-and-lifecycle I4: answers a declared `rpc_rx` receiver sent past the grace after its call's authority
    /// lapsed, by kind (`provider_enforcement::assess_answer`). One entry per kind a declared receiver serves.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) rpc_rx_late_answers: papaya::HashMap<String, u64>,
    /// Identity-and-lifecycle I4, PR 3b: answers and stop confirmations an SDK subscriber that declared it stops on a
    /// `cancel` event sent past the grace after its call's authority lapsed, by kind (`http::served_call`).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) rpc_serve_late_answers: papaya::HashMap<String, u64>,
    /// Identity-and-lifecycle I4, PR 3b: the node's own stops at the doors where another agent does the work — it
    /// stopped waiting, answered the requester `cancelled` and told the other agent — by door (`bridged_mcp`,
    /// `sdk_serve`).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) door_stops: papaya::HashMap<&'static str, u64>,
    /// Closure plan C3: whether this node, as a **provider**, runs the action preflight on protected
    /// work it receives, set via `with_provider_enforcement`. Off = today's behaviour.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) provider_enforcement: std::sync::atomic::AtomicBool,
    /// `[authority]`'s plan (identity-and-lifecycle I0): built and checked by `preflight()`, attached by `start()` —
    /// the journal opened there — and by `mycelium doctor` without the journal. Absent: no `[authority]`.
    #[cfg(feature = "compliance")]
    pub(crate) declared_authority: std::sync::OnceLock<Arc<declared_authority::DeclaredAuthority>>,
    /// Whether the evaluator, execution authority and journal now attached are `[authority]`'s (I0): `preflight()`
    /// refuses any of them attached otherwise — one source of authority per node.
    #[cfg(feature = "compliance")]
    pub(crate) declared_attached: std::sync::atomic::AtomicBool,
    /// Closure plan C5: the membership authorities this node takes removals from.
    #[cfg(feature = "tls")]
    pub(crate) membership: std::sync::OnceLock<Arc<crate::membership::MembershipAuthorities>>,
    /// The capability-authorization authorities (ER35 PR B; `with_capauthz_authorities`). Unset: every capauthz policy
    /// applies at `resolve` only.
    #[cfg(feature = "compliance")]
    pub(crate) capauthz_authorities: std::sync::OnceLock<Arc<crate::capability::CapAuthzAuthorities>>,
    /// Post-360 plan row Q: what the key-standing fold keeps between runs — anchored keys judged,
    /// the journal of counted revocations, this node's own records to republish
    /// (`revocation::IdentityLedger`, lock-free).
    #[cfg(feature = "tls")]
    pub(crate) identity_ledger: Arc<revocation::IdentityLedger>,
    /// Identity-and-lifecycle I2 (PR 2b): the CA commitment this node pinned from its operator's file, and the
    /// conflicting or unverified copies it has refused (`ca_commit::CommitmentState`, lock-free).
    #[cfg(feature = "tls")]
    pub(crate) ca_commitment: Arc<ca_commit::CommitmentState>,
    /// Identity-and-lifecycle I1: each client principal's newest verified certificate (its high-water mark), and
    /// the journal of supersessions under `[persistence]` (`client_cert::ClientCertLedger`, lock-free).
    #[cfg(feature = "tls")]
    pub(crate) client_certs: Arc<client_cert::ClientCertLedger>,
    /// Identity-and-lifecycle I1: the external-issuer sets the client-certificate fold feeds each client principal's
    /// current key into — every attached execution authority's, by the handle's identity. Lock-free.
    #[cfg(feature = "tls")]
    pub(crate) client_key_sinks: papaya::HashMap<usize, crate::knowledge::issuer::SharedExternalIssuers>,
    /// Post-360 row E: each gateway's recent caller-envelope ids, checked once per received request
    /// (`gateway_caller::verify_received`), so a captured envelope is not served twice.
    pub(crate) caller_replay: gateway_caller::ReplayWindows,
    /// #864: this node's own RPC requests, by how each left (`GET /stats` `rpc_requests`).
    pub(crate) request_sends: rpc::RequestSends,
    /// #802's review, M1: providers a choosing door passed over for want of their caller-context marker, by door.
    #[cfg(feature = "gateway")]
    pub(crate) passed_over: gateway_caller::PassedOver,
    /// Identity-and-lifecycle I1: every client key's recent `cn`s, as this provider has received them.
    #[cfg(feature = "tls")]
    pub(crate) client_replay: client_sig::ClientReplayWindows,
    /// Identity-and-lifecycle I1: calls by a principal with a client certificate on record that carried no `cs`.
    #[cfg(feature = "tls")]
    pub(crate) unsigned_actions: client_sig::UnsignedActions,
    /// #974's fourth and fifth reviews: the `mcp.invoke` calls this node's gateway is dispatching to itself and still
    /// waiting on, by envelope id — when each dispatch began on the node's monotonic clock (through the sim seam), and
    /// how long its dispatcher waits, its guard's token, and which tool loop (its registration id) claimed a delivery of
    /// it, if one did. An entry lives
    /// exactly as long as its dispatch waits (a drop guard in `gateway_caller::gateway_rpc_call_with_mandate`); the
    /// tool loop claims it rather than removing it, so the map holds only calls in flight. A gateway-hosted tool's
    /// handler times its answer window from it. A papaya map, no lock (no lock-order row).
    #[cfg(feature = "gateway")]
    pub(crate) self_dispatches: papaya::HashMap<u64, (std::time::Instant, std::time::Duration, u64, Option<u64>)>,
    /// Gateway-hosted calls dropped unanswered because no dispatcher waits for them — a second delivery, or a
    /// dispatcher that gave up (#974's eighth and ninth reviews). `GET /stats` `gateway_hosted_calls_dropped`.
    #[cfg(feature = "gateway")]
    pub(crate) gateway_hosted_dropped: std::sync::atomic::AtomicU64,
    /// Identity-and-lifecycle I3 (#754's review, finding 1): the grant requests a decision route is answering on this
    /// node now, one claim per request key, so concurrent copies of one decision are answered once. A papaya set, no
    /// lock (no lock-order row).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_decisions_in_flight: papaya::HashSet<String>,
    /// `…/issued` records a reader treated as absent: another request's grant, or (revoke) one that does not verify.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_issued_refused: gateway_authority::IssuedRefused,
    /// Reads of `…/refused` that found something else than a refusal its node signed for the request (#1222).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_refusals_unverified: std::sync::atomic::AtomicU64,
    /// Which refusals were verified, by request, and on what ([`grant_refusals::at`]). Lock-free, no lock row.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_refusal_verdicts: papaya::HashMap<String, grant_refusals::Verdict>,
    /// Grant decisions refused on authority grounds before the evaluator ran, by code (#911): each also recorded.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_decision_refusals: grant_decision::DecisionRefusals,
    /// How many refusals of each presenter are recorded, and the count of those left out (#1079).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) refusal_rate: refusal_rate::RefusalRate,
    /// The agent's grant requests refused before they were written, by code (#1089).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) grant_request_refusals: state_machine::GrantRequestRefusals,
    /// Identity-and-lifecycle I5: the node's one OIDC verifier, set at `start()` from `[oidc]` — its issuer, JWKS cache
    /// and fetcher, shared by the gateway (bearers) and, when `[oidc]` names an `exchange_audience`, the provider
    /// (exchanged tokens; #759's review, M2). Without an `exchange_audience`, an envelope's `ot` is not read.
    #[cfg(feature = "compliance")]
    pub(crate) oidc_verifier: std::sync::OnceLock<Arc<oidc::OidcVerifier>>,
    /// I5: the exchanged tokens this provider has admitted, once each by `(iss, jti)` across gateways, while unexpired.
    #[cfg(feature = "compliance")]
    pub(crate) exchanged_token_replay: exchanged_token::OtReplayWindows,
    /// I5: this gateway's token exchanger, set at `start()` on a gateway whose `[oidc]` names an `exchange_audience`.
    #[cfg(feature = "compliance")]
    pub(crate) oidc_exchanger: std::sync::OnceLock<Arc<oidc_exchange::OidcExchanger>>,
    /// A `correlation` or `parent` carried where it is never read — a header at an HTTP door, or a field in the caller
    /// envelope (adopter-surface X4): counted **by door**, the record's field left empty. `GET /stats`
    /// `causal_fields_misplaced` is the map; lock-free (papaya), no lock-order row.
    pub(crate) causal_misplaced: papaya::HashMap<&'static str, std::sync::atomic::AtomicU64>,
    /// Whether `/a2a` is mounted (`with_a2a`), so `start()` can say what that exposes.
    #[cfg(feature = "a2a")]
    pub(crate) a2a_mounted: AtomicBool,
    /// The skill (`ns/name`) an A2A message reaches when it names none in `metadata.skillId`
    /// (`with_a2a_default_skill`, plan row N). Unset, such a message is refused.
    #[cfg(feature = "a2a")]
    pub(crate) a2a_default_skill: std::sync::OnceLock<String>,
    /// The guarantee registry (plan I1/I2): the core set at construction, a companion's before `start()`.
    pub(crate) guarantees: parking_lot::Mutex<Vec<guarantee::GuaranteeDescriptor>>,
    /// Past the lifecycle boundary (plan G13): the startup report has been computed and logged.
    pub(crate) started: AtomicBool,
    /// Attachments made after the boundary, each warned about — the logged report is stale by that many.
    pub(crate) late_attachments: std::sync::atomic::AtomicU32,
    /// Mirror of `GossipAgent::data_at_rest_cipher` being set, for the guarantee resolver (which reads
    /// the task context, not the agent).
    pub(crate) at_rest_cipher_attached: AtomicBool,
    /// The capability host's policy (SR3), attached before `start()` by the agent that owns the host; the `host.*`
    /// guarantees resolve from it. `Some(policy)` once attached; **sealed** `None` by `start()` before it computes the
    /// report, so an attachment racing the boundary fails atomically rather than landing unseen. A `OnceLock`, set
    /// once and read lock-free: no lock-order row.
    pub(crate) host_policy: std::sync::OnceLock<Option<host_policy::HostPolicy>>,
    /// The stem's activation assessor (SR3), attached before `start()` and sealed by it as `host_policy` is.
    pub(crate) activation_assessor: std::sync::OnceLock<Option<host_policy::ActivationAssessor>>,
    /// Closure plan C4: H6's cohort budget at this provider, set via `with_cohort_budget`.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) cohort_budget: std::sync::OnceLock<Arc<provider_enforcement::ProviderBudget>>,
    /// The federation edge (item 2 PR 8), set via `with_federation_edge`. Absent = this gateway
    /// serves no federated calls: a presented credential is refused, never anonymised.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) federation_edge: std::sync::OnceLock<Arc<crate::federation::edge::FederationEdge>>,
    /// The consumer side (item 2 row 11), set via `with_federation_clients`: one client per
    /// partner this node may call *out* to, which is what `/gateway/federation/*` dispatches
    /// through. Absent or empty = this gateway exposes no outbound federation to local clients.
    ///
    /// A `Vec` behind a `OnceLock` rather than a map behind a lock: the set is whatever the
    /// operator configured before `start`, it is never mutated afterwards (a client's *own* state
    /// is behind its own mutex), and a node has partners in the single digits — so a linear scan
    /// by `partner()` costs nothing and the lock-order table gains no row.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) federation_clients: std::sync::OnceLock<Vec<Arc<crate::federation::client::FederationClient>>>,
    /// The egress gate's credential bindings (post-360 plan row L), read once at `start()` from
    /// `GossipConfig::egress_credentials`. Unset before `start()`, and when no binding is configured.
    #[cfg(feature = "gateway")]
    pub(crate) egress_credentials: std::sync::OnceLock<Arc<egress_credentials::EgressCredentials>>,
    /// The declared MCP bridges' statuses (`[[mcp_bridge]]`), in configuration order — set once, at `start()`, by
    /// `mcp_declared::start`; each status is atomics only, so the lock-order table gains no row.
    #[cfg(feature = "gateway")]
    pub(crate) mcp_bridges: std::sync::OnceLock<Vec<Arc<mcp_declared::BridgeStatus>>>,
    /// Optional external audit sink (SOC 2 WS-C), set via `with_audit_sink`.
    #[cfg(feature = "compliance")]
    pub(crate) audit_sink: std::sync::OnceLock<Arc<dyn audit::AuditSink>>,
    /// Sender into the audit-export drain channel; set at `start()` when a sink is present.
    /// `seal_and_write` mirrors each sealed record here (bounded, drop-on-full).
    #[cfg(feature = "compliance")]
    pub(crate) audit_sink_tx: std::sync::OnceLock<tokio::sync::mpsc::Sender<audit::SignedAuditRecord>>,
    /// Sealed records the sink never received (#989): the drain channel full or closed when `seal_and_write`
    /// mirrored one, or still queued when the drain stopped at shutdown. On `/stats` as `audit_sink_unmirrored`;
    /// each stays in the chain, re-exportable from `sys/audit/`. Relaxed — diagnostic.
    #[cfg(feature = "compliance")]
    pub(crate) audit_sink_unmirrored: AtomicU64,
    /// The decision trace this node's embedder writes as it drains its sink (adopter-surface Y4), declared with
    /// [`GossipAgent::with_decision_trace_file`] so the by-hash read route can serve a record that has left the sink.
    #[cfg(feature = "compliance")]
    pub(crate) decision_trace_file: std::sync::OnceLock<std::path::PathBuf>,
    /// The decision sinks registered with the by-hash read route, read through their record-index taps (Y4).
    #[cfg(feature = "compliance")]
    pub(crate) record_index: Arc<record_index::RecordIndex>,
}

impl TaskCtx {
    /// Whether this node serves `/a2a`: mounted in code (`with_a2a`), or to be mounted by `start()` because the
    /// configuration sets `gateway_a2a`. Read by the start-time warning and the guarantee report before
    /// `start()` mounts, so `mycelium doctor` — which never starts — says what `start()` would.
    #[cfg(feature = "a2a")]
    pub(crate) fn a2a_served(&self) -> bool {
        self.a2a_mounted.load(Ordering::Acquire) || self.config.gateway_a2a
    }

    /// X4: a causal field carried where it is never read — counted against the door that saw it, once per request.
    pub(crate) fn note_misplaced_causal(&self, door: &'static str) {
        self.causal_misplaced.pin().get_or_insert_with(door, Default::default).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_causal_fields_misplaced_total", "door" => door).increment(1);
    }

    /// The per-door counts, for `/stats` and tests (a gateway-free build has no reader of it).
    #[cfg(any(feature = "gateway", test))]
    pub(crate) fn misplaced_causal_counts(&self) -> std::collections::BTreeMap<&'static str, u64> {
        self.causal_misplaced.pin().iter().map(|(k, v)| (*k, v.load(std::sync::atomic::Ordering::Relaxed))).collect()
    }
}

impl std::ops::Deref for TaskCtx {
    type Target = CoreCtx;
    #[inline]
    fn deref(&self) -> &CoreCtx {
        &self.core
    }
}

// `TaskCtx::spawn_task` was removed in v2 M3 — `spawn_task` now lives on `CoreCtx`
// (the `task_handles` JoinSet it drives is a core field). `Arc<TaskCtx>` call sites
// Deref-coerce to it unchanged.

/// Why [`GossipAgent::sign_app`] signed nothing.
#[cfg(feature = "tls")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SignAppError {
    /// The name is not 1 to 64 of `a-z`, `0-9`, `.` and `-`.
    Name,
    /// This node has no `[tls]` identity.
    NoIdentity,
    /// The signature could not be made.
    Sign(crate::sig::SignError),
}

#[cfg(feature = "tls")]
impl std::fmt::Display for SignAppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Name => f.write_str("an application's record name is 1 to 64 of a-z, 0-9, '.' and '-'"),
            Self::NoIdentity => f.write_str("this node has no TLS identity to sign with"),
            Self::Sign(e) => e.fmt(f),
        }
    }
}

#[cfg(feature = "tls")]
impl std::error::Error for SignAppError {}

/// Core gossip agent.
///
/// All fields are private. Use the public methods to interact with the agent.
///
/// ## Interface patterns
///
/// ### Direct methods
/// Most methods (`set`, `get`, `emit`, `subscribe`, …) are synchronous or
/// `async fn`. They complete in the caller's task and return their result immediately.
///
/// ### Task helpers
/// A smaller subset of methods (`advertise`, `signal_once`, `watch`,
/// `manage_opacity`, `manage_opacity_gated`) spawn a background tokio task and return
/// a typed *handle* ([`AdvertiseHandle`](crate::signal::AdvertiseHandle),
/// [`WatchHandle`](crate::signal::WatchHandle),
/// [`OpacityHandle`](crate::signal::OpacityHandle), …). Dropping the handle cancels
/// the task; keeping it alive keeps the task running. These are for standing,
/// event-driven behaviours — periodic beacons, adaptive opacity controllers, reacting
/// to incoming signals — that must outlive a single `await` call without blocking the
/// caller.
///
/// All task-helper tasks exit automatically when [`shutdown`](Self::shutdown) is
/// called, even if the handle is still live.
///
/// ## Typed sub-handles
///
/// All domain operations are accessed through typed handles returned by the
/// accessor methods below. Each handle is `Clone + Send + Sync` and can be
/// stored, moved across tasks, or captured in closures.
///
/// | Accessor | Handle | Domain |
/// |---|---|---|
/// | `agent.kv()` | [`KvHandle`] | KV store — Layer I |
/// | `agent.mesh()` | [`MeshHandle`] | Signal mesh — Layer II |
/// | `agent.consensus()` | [`ConsensusHandle`] | Consensus — Layer III |
/// | `agent.service()` | [`ServiceHandle`] | RPC / bulk / scatter / mailbox / sharding |
/// | `agent.capabilities()` | [`CapabilitiesHandle`] | Capability / requirement / wiring / demand |
/// | `agent.schemas()` | [`SchemaHandle`] | Schema registry |
/// | `agent.mcp()` | [`McpHandle`] | MCP tool bridge (server + client roles) |
/// | `agent.llm()` | [`LlmHandle`] | LLM prompt skills (`llm` feature) |
///
/// ## Lifecycle methods (directly on `GossipAgent`)
///
/// `new`, `with_http_routes`, `start`, `shutdown`, `shutdown_with_timeout`,
/// `node_id`, `peers`, `groups`, `signal_window`, `system_stats`, `is_ready`,
/// `peer_drop_counts`, `agent_state_machine`.
///
/// Items not in this index are private implementation details (`pub(super)` or
/// `pub(crate)` only).
pub struct GossipAgent {
    pub(super) node_id: NodeId,
    pub(super) config: GossipConfig,
    pub(super) peers: Arc<papaya::HashMap<NodeId, std::time::Instant>>,
    pub(super) peer_list_tx: watch::Sender<Arc<[NodeId]>>,
    pub(super) bootstrap_peers: Arc<[NodeId]>,
    pub(super) gossip_rxs: GossipRxs,
    pub(super) peer_writers: Arc<papaya::HashMap<NodeId, WriterEntry>>,
    /// Peers pinned as **direct forwarding routes** via [`GossipAgent::connect_peer`]. The
    /// forwarding target set otherwise de-pins non-active peers (the seed-scalability design),
    /// which degrades RPC-heavy Individual-scoped traffic to flood-relay; a pinned peer keeps a
    /// direct route so those RPCs (e.g. tuple-space secondary → primary) don't time out (#150).
    pub(super) pinned_peers: Arc<papaya::HashMap<NodeId, ()>>,
    /// The names of the item stores that this node drives (`item_ledger::driver`): one driver for each.
    pub(crate) driven_stores: Arc<papaya::HashMap<String, ()>>,
    /// Cached count of live (non-tombstone) store entries. Updated by the GC task;
    /// up to one GC interval stale but O(1) to read via system_stats().
    pub(super) live_entries: Arc<AtomicUsize>,
    pub(super) state: AtomicU8,
    pub(super) shutdown_tx: Arc<watch::Sender<bool>>,
    pub(super) shard_alive: Vec<Arc<AtomicBool>>,
    /// Counts live listener tasks; error is logged when this reaches zero unexpectedly.
    pub(super) listener_alive: Arc<AtomicUsize>,
    pub(super) health_monitor_alive: Arc<AtomicBool>,
    /// Health ticks on which this node's bootstrap de-pin ran (SWIM, `known > k + k/3`; #917). Node-local; a
    /// test waits on it to know the de-pin has had its effect before it sends to a seed.
    pub(super) depin_rounds: Arc<std::sync::atomic::AtomicU64>,
    pub(super) gc_alive: Arc<AtomicBool>,
    /// Bundled KV-path state (store + subscriptions + prefix_index + hash_acc +
    /// dropped_frames + max_store_entries). Access fields via `self.kv_state.x`.
    pub(super) kv_state: Arc<KvState>,
    /// Infrastructure bundle shared with `ConsensusEngine` and long-lived task helpers.
    /// Access fields via `self.task_ctx.x`.
    pub(super) task_ctx: Arc<TaskCtx>,
    /// The newest head this node signed on each of its knowledge streams.
    #[cfg(feature = "compliance")]
    own_heads: own_heads::OwnHeads,
    /// Application-supplied axum routes merged into the embedded gateway at [`start`](Self::start) time:
    /// the declared routers and the `with_http_routes` ones (SR1). Taken once by the HTTP server task;
    /// subsequent calls to `with_http_routes` / `with_declared_routes` are no-ops after start.
    #[cfg(feature = "gateway")]
    pub(super) extra_routes: std::sync::Mutex<Option<http::ExtraRoutes>>,
    /// Optional operator-supplied data-at-rest cipher (WS3). Set once via
    /// [`with_data_at_rest_cipher`](Self::with_data_at_rest_cipher) before `start`;
    /// read at `start` and threaded into the WAL/snapshot persistence paths.
    pub(super) data_at_rest_cipher:
        std::sync::OnceLock<Arc<dyn crate::persistence::DataAtRestCipher>>,
}

impl GossipAgent {
    // ── Sub-handle accessors ──────────────────────────────────────────────────

    /// Returns a typed handle for KV store operations (Layer I).
    ///
    /// Zero-cost: clones one `Arc` per call. The handle is `Clone + Send + Sync`
    /// and can be stored, moved across tasks, or captured in closures.
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId};
    /// # use bytes::Bytes;
    /// # let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7000).unwrap(), GossipConfig::default());
    /// let kv = agent.kv();
    /// let _ = kv.set("load/self", Bytes::from_static(b"queue=0"));
    /// let val = kv.get("load/self");
    /// ```
    pub fn kv(&self) -> KvHandle {
        KvHandle::from_core(Arc::clone(&self.task_ctx.core))
    }

    /// Returns a typed handle for signal mesh operations (Layer II).
    ///
    /// Zero-cost: clones one `Arc` per call. The handle is `Clone + Send + Sync`
    /// and can be stored, moved across tasks, or captured in closures.
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId, SignalScope, signal_kind};
    /// # use bytes::Bytes;
    /// # let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7000).unwrap(), GossipConfig::default());
    /// let mesh = agent.mesh();
    /// mesh.join_group("nlp");
    /// let _ = mesh.emit(signal_kind::INVOKE, SignalScope::Group("nlp".into()), Bytes::new());
    /// let mut rx = mesh.signal_rx(signal_kind::INVOKE);
    /// ```
    pub fn mesh(&self) -> MeshHandle {
        MeshHandle::from_core(Arc::clone(&self.task_ctx.core))
    }

    /// Returns a typed handle for schema registry operations.
    ///
    /// Zero-cost: clones one `Arc` per call. The handle can be stored and moved
    /// across tasks independently of the agent.
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId};
    /// # async fn example(agent: &GossipAgent) -> Result<(), Box<dyn std::error::Error>> {
    /// let schemas = agent.schemas();
    /// schemas.publish_schema("acme/v1", br#"{"type":"object"}"#).await?;
    /// let bytes = schemas.get_schema("acme/v1");
    /// # Ok(()) }
    /// ```
    pub fn schemas(&self) -> SchemaHandle {
        SchemaHandle::from_core(Arc::clone(&self.task_ctx.core))
    }

    /// Publish a **schema migration** into the registry (WS-F / Schema-Evo · E3) — a declarative
    /// `from → to` transform gossiped alongside the schemas. Any node may publish; every node then
    /// resolves migration paths over the union (see [`migrate_payload`](Self::migrate_payload)).
    /// Registered + explicit — never silent coercion. Returns whether the write was queued.
    pub fn publish_migration(&self, migration: &crate::schema_evolution::SchemaMigration) -> bool {
        crate::schema_evolution::publish_migration(&self.kv(), migration)
    }

    /// The registered `from → to` migration from the local gossip view, if any.
    pub fn get_migration(&self, from: &str, to: &str) -> Option<crate::schema_evolution::SchemaMigration> {
        crate::schema_evolution::get_migration(&self.kv(), from, to)
    }

    /// Every registered migration in the local gossip view.
    pub fn list_migrations(&self) -> Vec<crate::schema_evolution::SchemaMigration> {
        crate::schema_evolution::list_migrations(&self.kv())
    }

    /// **Migrate** a received JSON `payload` from schema `from` to `to` by composing the registered
    /// migration chain (WS-F / Schema-Evo · E3b). This is the **explicit** application a consumer
    /// makes before parsing a cross-version payload — never an automatic silent coercion on the hot
    /// path. `Err(NoMigrationPath)` when no registered chain connects the versions, and
    /// `Err(RuleConflict)` when a rule on it cannot be applied without losing or overwriting data (a
    /// rename onto a field that is set, or under a scalar); either way the `schema_mismatch` tripwire
    /// fires so the drift is legible — **detect, don't guess**.
    pub fn migrate_payload(
        &self,
        from: &str,
        to: &str,
        payload: &[u8],
    ) -> Result<serde_json::Value, crate::schema_evolution::MigrationError> {
        use crate::schema_evolution::MigrationError;
        let value: serde_json::Value = serde_json::from_slice(payload)
            .map_err(|e| MigrationError::InvalidJson(e.to_string()))?;
        let migrations = self.list_migrations();
        match crate::schema_evolution::migrate_value(&migrations, from, to, value) {
            Ok(v) => Ok(v),
            Err(e @ (MigrationError::NoMigrationPath { .. } | MigrationError::RuleConflict { .. })) => {
                self.task_ctx.schema_mismatch.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    /// Returns a typed handle for consensus operations (Layer III).
    ///
    /// Zero-cost: clones one `Arc` per call. The handle is `Clone + Send + Sync`
    /// and can be stored, moved across tasks, or captured in closures.
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId, ConsensusConfig};
    /// # use bytes::Bytes;
    /// # async fn example(agent: &GossipAgent) -> Result<(), Box<dyn std::error::Error>> {
    /// let c = agent.consensus();
    /// c.consistent_set("cfg/x", Bytes::from_static(b"v")).await?;
    /// let _listener = c.start_consensus_listener(ConsensusConfig::default());
    /// # Ok(()) }
    /// ```
    ///
    /// Requires the `consensus` feature (default-on; v2 M2 gate).
    #[cfg(feature = "consensus")]
    pub fn consensus(&self) -> ConsensusHandle {
        ConsensusHandle { ctx: Arc::clone(&self.task_ctx) }
    }

    /// Returns a typed handle for service / communication operations.
    ///
    /// Covers RPC, bulk transfer, scatter-gather, reliable delivery,
    /// persistent mailboxes, and consistent-hash sharding.
    ///
    /// Zero-cost: clones one `Arc` per call.
    pub fn service(&self) -> ServiceHandle {
        ServiceHandle { ctx: Arc::clone(&self.task_ctx) }
    }

    /// Returns a typed handle for capability, opacity, wiring, and demand operations.
    ///
    /// Covers capability advertisement, requirement declaration, wiring resolution,
    /// demand tracking, emergent group definitions, and the load pheromone trail API.
    ///
    /// Zero-cost: clones one `Arc` per call.
    pub fn capabilities(&self) -> CapabilitiesHandle {
        CapabilitiesHandle { ctx: Arc::clone(&self.task_ctx) }
    }

    /// Returns a typed handle for MCP tool registration and client bridging.
    ///
    /// Covers server-role tool registration (`register_mcp_tool`) and client-role
    /// bridging of external MCP servers into the Mycelium mesh (`connect_mcp_server`).
    ///
    /// Zero-cost: clones one `Arc` per call.
    pub fn mcp(&self) -> McpHandle {
        McpHandle { ctx: Arc::clone(&self.task_ctx) }
    }

    /// Returns a typed handle for LLM prompt-skill operations.
    ///
    /// Covers prompt skill registration, invocation, template management,
    /// and the node-local LLM backend registry.
    ///
    /// Zero-cost: clones one `Arc` per call.
    #[cfg(feature = "llm")]
    pub fn llm(&self) -> LlmHandle {
        LlmHandle { ctx: Arc::clone(&self.task_ctx) }
    }

    // ── Signal window helper ──────────────────────────────────────────────────

    /// Returns the configured pheromone evaporation window as a `Duration`.
    ///
    /// Use this in calls to [`suggest_leader`](crate::CapabilitiesHandle::suggest_leader) and
    /// [`peer_load`](Self::peer_load) instead of
    /// the compile-time [`SENDER_LOG_WINDOW`](crate::signal::SENDER_LOG_WINDOW) constant,
    /// so the evaporation window respects the operator's [`GossipConfig::signal_window_secs`].
    pub fn signal_window(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.config.signal_window_secs)
    }

    /// Acquires the task-handles lock, recovering from poison.
    pub(super) fn task_handles_lock(&self) -> std::sync::MutexGuard<'_, JoinSet<()>> {
        self.task_ctx.task_handles.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Spawns `fut` onto the Tokio runtime and tracks it in the task-handles `JoinSet`.
    /// Replaces the `tokio::spawn` + `task_handles_lock().push(handle)` pattern so
    /// completed tasks are automatically reaped by the `JoinSet` rather than accumulating.
    pub(super) fn spawn_task<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.task_ctx.spawn_task(fut);
    }

    /// Creates a new agent. Call [`start`](Self::start) to begin listening.
    pub fn new(node_id: NodeId, mut config: GossipConfig) -> Self {
        // WS-C M8: fill any "auto" (0-sentinel) tuning fields from a cluster-size estimate
        // before anything reads the config. `bootstrap_peers` (excluding self) + this node is
        // a lower bound on N; explicit/env values are non-zero and pass through untouched.
        // Runs before `start()`'s `validate()`, so a derived field never trips the zero guard.
        let n_estimate = config.bootstrap_peers.iter().filter(|p| *p != &node_id).count() + 1;
        config.derive_unset(n_estimate);
        config.audit_invariants();
        let cap = config.gossip_channel_capacity;
        let n_shards = config.gossip_shards.next_power_of_two();
        config.gossip_shards = n_shards;
        let mut gossip_txs_vec: Vec<mpsc::Sender<(Bytes, u64, ForwardHint)>> = Vec::with_capacity(n_shards);
        let mut gossip_rxs_inner: Vec<mpsc::Receiver<(Bytes, u64, ForwardHint)>> = Vec::with_capacity(n_shards);
        for _ in 0..n_shards {
            let (tx, rx) = mpsc::channel::<(Bytes, u64, ForwardHint)>(cap);
            gossip_txs_vec.push(tx);
            gossip_rxs_inner.push(rx);
        }
        let (shutdown_tx_inner, _) = watch::channel(false);
        let shutdown_tx_arc = Arc::new(shutdown_tx_inner);
        let task_handles_arc: Arc<std::sync::Mutex<JoinSet<()>>> =
            Arc::new(std::sync::Mutex::new(JoinSet::new()));
        let group_roster_cache: RosterCache = Arc::new(papaya::HashMap::new());
        let mut bootstrap_peers = config.bootstrap_peers.clone();
        bootstrap_peers.retain(|p| p != &node_id);
        let bootstrap_peers: Arc<[NodeId]> = bootstrap_peers.into();
        let (peer_list_tx, _) = watch::channel(Arc::clone(&bootstrap_peers));
        // Alive until their task ends: a loop the runtime has not polled yet is not a dead one.
        let alive = || Arc::new(AtomicBool::new(true));
        let shard_alive: Vec<Arc<AtomicBool>> = (0..n_shards).map(|_| alive()).collect();
        let (gc_alive, health_monitor_alive) = (alive(), alive());
        let seen_shards = n_shards.max(16);

        let signal_window = std::time::Duration::from_secs(config.signal_window_secs);
        // The decision-record namespace is indexed per slot (row A, `consensus_life`) — registered here,
        // before any key is applied or replayed; core names no Layer III prefix itself.
        // So is the fleet tally, per node (post-360 row K2): a tally decision lists the nodes it knows of from the
        // index rather than scanning every node's entries.
        let scoped: &[&str] = &[
            #[cfg(feature = "consensus")]
            crate::consensus_life::LIFE_PREFIX,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            fleet_history::TALLY_PREFIX,
        ];
        let kv_state      = KvState::with_scoped_prefixes(config.max_store_entries, scoped);
        let default_ttl   = config.default_ttl;
        let gossip_txs = mycelium_core::outbound::GossipTxs::new(gossip_txs_vec, mycelium_core::outbound::Unsent::default())
            .with_room_timeout_ms(config.gossip_room_timeout_ms);
        // Last time each peer was heard from, in monotonic nanoseconds from the clock seam.
        let peers_arc: Arc<papaya::HashMap<NodeId, std::time::Instant>> = Arc::new(papaya::HashMap::new());
        // The data writers, shared with the control lanes (B1), which read them for their rules.
        let peer_writers_arc: Arc<papaya::HashMap<NodeId, WriterEntry>> = Arc::new(papaya::HashMap::new());
        let config_arc = Arc::new(config.clone());
        // RPC/bulk reply correlation map. Created here so the core-level reply
        // interceptor can capture it; the same Arc is shared into `TaskCtx`
        // (Layer III) where `rpc_call` registers and awaits oneshots.
        let rpc_pending: RpcPending = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let rpc_reply_sender_mismatches = Arc::new(AtomicU64::new(0));
        let names: Arc<mycelium_core::process::Names> = Arc::default();
        let core_ctx = Arc::new(CoreCtx {
            names: Arc::clone(&names),
            busy: Arc::default(),
            #[cfg(feature = "tls")]
            sig_keys: Default::default(),
            node_id:         node_id.clone(),
            // WS-C M9: snapshot the hot-tunable subset from the (M8-derived) config.
            hot:             Arc::new(mycelium_core::context::HotConfig::from_config(&config)),
            config:          Arc::clone(&config_arc),
            seen:            Arc::new(ShardedSeen::new(seen_shards)),
            hlc:             Arc::new(crate::hlc::Hlc::with_max_drift(config.max_clock_drift_ms)),
            signal_boundary: Arc::new(RwLock::new(Boundary::new(node_id.clone()))),
            decision_sink: std::sync::OnceLock::new(),
            inbound_observer: std::sync::OnceLock::new(),
            signal_handlers: Arc::new(SignalHandlers::new(signal_window)),
            gossip_txs,
            default_ttl,
            kv_state:        Arc::clone(&kv_state),
            wal:             std::sync::OnceLock::new(),
            sys_namespace_violations: Arc::new(AtomicU64::new(0)),
            transport_bounds: Arc::default(),
            tls: std::sync::OnceLock::new(),
            peer_keys: Arc::new(papaya::HashMap::new()),
            peer_anchor_keys: Arc::new(papaya::HashMap::new()),
            removed: Arc::new(mycelium_core::removal::RemovedSet::default()),
            key_standing: Arc::new(mycelium_core::removal::KeyStanding::default()),
            identity_anchor_conflicts: Arc::new(AtomicU64::new(0)),
            peers: Arc::clone(&peers_arc),
            control_lane: Arc::new(mycelium_core::control_lane::ControlLane::new(
                config.control_lane, Arc::clone(&peer_writers_arc),
            )),
            swim_health: Arc::default(),
            rate_throttle: Arc::new(papaya::HashMap::new()),
            reorder_buf: if config.signal_ordered_delivery {
                Some(Arc::new(std::sync::Mutex::new(
                    crate::signal::SignalReorderBuffer::new(
                        std::time::Duration::from_millis(config.signal_reorder_max_hold_ms),
                        config.signal_reorder_max_depth,
                    )
                )))
            } else {
                None
            },
            reply_interceptor: Some({
                let rp = Arc::clone(&rpc_pending);
                let mismatches = Arc::clone(&rpc_reply_sender_mismatches);
                let names = Arc::clone(&names);
                Arc::new(move |sig: &Signal| -> bool {
                    // Claim correlated rpc.result / bulk.result: the nonce is the
                    // first 8 LE bytes of the payload. On hit, fire the oneshot and
                    // signal "claimed" so the fan-out is skipped.
                    //
                    // A claim needs the nonce **and** the sender the call was sent to. On nonce
                    // alone, a reply from any node that learned the nonce consumed the oneshot —
                    // the waiting call (now `rpc::PendingReply::wait`) then dropped it on sender mismatch, so the caller timed
                    // out although the provider answered. Such a reply is counted and ignored;
                    // the pending call stays pending for the sender it was sent to. `sig.sender` is
                    // emitter-written and relayed, so this stops a stray or mismatched reply, not a
                    // forger that writes the target's id as its sender.
                    if sig.payload.len() >= 8
                        && (sig.kind.as_ref() == signal_kind::RPC_RESULT
                            || sig.kind.as_ref() == signal_kind::BULK_RESULT
                            || sig.kind.as_ref() == mycelium_core::process::PROCESS_IS
                            || sig.kind.as_ref() == mycelium_core::busy::CALL_BUSY)
                    {
                        let call_nonce = u64::from_le_bytes(
                            sig.payload[..8].try_into()
                                .expect("RPC/bulk result nonce occupies first 8 bytes; payload length checked"),
                        );
                        let mut pending = rp.lock().unwrap_or_else(|e| e.into_inner());
                        // A refusal of a call that waits says who is there now: known before the caller is told, so that its next call names it.
                        if sig.kind.as_ref() == mycelium_core::process::PROCESS_IS
                            && pending.get(&call_nonce).is_some_and(|(expected, ..)| *expected == sig.sender)
                            && let Some(started) = mycelium_core::process::answered_start(&sig.payload)
                        {
                            names.answered(&sig.sender, sig.process, started);
                        }
                        // Said of a call that began long ago it may be of a frame made up since the callee forgot this one (`busy`).
                        // Nor where it was not known which process the call was for. Another process of the target does not know what the one before it
                        // ran: its word says that the target restarted, and no more.
                        let mut said = std::borrow::Cow::Borrowed(sig);
                        if sig.kind.as_ref() == mycelium_core::busy::CALL_BUSY
                            && let Some((.., at, process)) = pending.get(&call_nonce)
                        {
                            if *process == 0 || mycelium_core::sim_seam::mono_since(*at) >= mycelium_core::busy::BELIEVED_FOR { return false; }
                            if *process != sig.process { said.to_mut().kind = Arc::from(mycelium_core::process::PROCESS_IS); }
                        }
                        match pending.get(&call_nonce) {
                            Some((expected, ReplyTo::Every(tx), ..)) if *expected == sig.sender => {
                                let _ = tx.try_send(said.into_owned());
                                return true;
                            }
                            Some((expected, ..)) if *expected == sig.sender => {
                                if let Some((_, ReplyTo::Once(tx), ..)) = pending.remove(&call_nonce) {
                                    let _ = tx.send(said.into_owned());
                                }
                                return true;
                            }
                            Some((expected, ..)) => {
                                tracing::warn!(
                                    nonce = call_nonce, from = %sig.sender, expected = %expected,
                                    "rpc reply for a pending call from a node it was not sent to; ignored"
                                );
                                mismatches.fetch_add(1, Ordering::Relaxed);
                            }
                            None => {}
                        }
                    }
                    false
                })
            }),
            soft_state_advertised: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            soft_state_gate:       Arc::default(),
            soft_state_holders:    Arc::default(),
            shutdown_tx:         Arc::clone(&shutdown_tx_arc),
            task_handles:        Arc::clone(&task_handles_arc),
        });
        // Layer III's kinds get a per-door tally of what this node loses of them (`/stats` `consensus_signal_drops`) —
        // with or without the `consensus` feature, since a node without it still relays them.
        for kind in CONSENSUS_SIGNAL_KINDS {
            core_ctx.signal_handlers.watch_drops(Arc::from(kind));
        }
        // The pins (`connect_peer`) and the electorate routes beside them (#874 PR 3a), which read the pins.
        let pinned_peers: Arc<papaya::HashMap<NodeId, ()>> = Arc::new(papaya::HashMap::new());
        let electorate_routes = Arc::new(electorate_routes::ElectorateRoutes::new(
            Arc::clone(&peer_writers_arc), Arc::clone(&pinned_peers), peer_list_tx.clone(), config.max_forwarding_peers,
        ));
        let task_ctx = Arc::new(TaskCtx {
            loops: NodeLoops {
                shards: shard_alive.clone(), gc: Arc::clone(&gc_alive), health_monitor: Arc::clone(&health_monitor_alive),
                writers: Arc::clone(&peer_writers_arc),
            },
            #[cfg(feature = "consensus")]
            consensus_accepted: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            own_claim_watch: papaya::HashMap::new(),
            #[cfg(feature = "consensus")]
            split_decisions: Arc::default(),
            #[cfg(feature = "consensus")]
            consensus_refused: Default::default(),
            #[cfg(feature = "consensus")]
            acceptor_records: std::sync::Mutex::new(()),
            core: Arc::clone(&core_ctx),
            schedules_running: Arc::new(papaya::HashMap::new()),
            bulk_transport:  Arc::new(bulk::BulkTransport::with_limits(
                config.http_port.unwrap_or(0),
                std::time::Duration::from_secs(config.bulk_fetch_timeout_secs),
                config.max_concurrent_bulk_handlers,
                // The caller's scheme, carried on its tickets (R7): its gateway serves TLS.
                config.gateway_tls.is_some(),
                config.max_bulk_payload_bytes,
            )),
            rpc_pending: Arc::clone(&rpc_pending),
            rpc_reply_sender_mismatches,
            commit_conflicts: Arc::new(AtomicU64::new(0)),
            commit_conflict_slots: Arc::new(papaya::HashMap::new()),
            decided_floor_anomaly_slots: Arc::new(papaya::HashSet::new()),
            decided_floor_anomalies_unrecorded: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "consensus")]
            consensus_verified_ballots: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorates: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorate_refused: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            electorate_fences: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            acceptor_withheld: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            acceptor_notices: Arc::new(acceptor_guard::notice_sets()),
            #[cfg(feature = "consensus")]
            electorate_retired: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorate_completed: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorate_drops: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorate_migrations: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            migrations_running: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            electorate_epochs_known: Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "consensus")]
            electorate_retire_known: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            electorate_carried_known: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            electorate_dropped_known: Arc::new(papaya::HashSet::new()),
            #[cfg(feature = "consensus")]
            electorate_records_watch: Arc::new(std::sync::OnceLock::new()),
            #[cfg(feature = "consensus")]
            electorate_records_scanned: Arc::new(AtomicU64::new(u64::MAX)),
            #[cfg(feature = "consensus")]
            electorate_groups_known: Arc::new(papaya::HashSet::new()),
            ballot_space_exhausted: Arc::new(AtomicU64::new(0)),
            event_ring: Arc::new(emergent::EventRing::default()),
            governed_group_conflicts: Arc::new(AtomicU64::new(0)),
            capability_coverage_gaps: Arc::new(AtomicU64::new(0)),
            role_concentration_pct: Arc::new(AtomicU64::new(0)),
            membership_flaps: Arc::new(AtomicU64::new(0)),
            membership_flaps_by_group: Arc::new(papaya::HashMap::new()),
            membership_intents_inverted: Arc::new(AtomicU64::new(0)),
            control_profile: AtomicU8::new(0),
            control_would_hold: Arc::new(AtomicU64::new(0)),
            opacity_releases_spaced: Arc::new(AtomicU64::new(0)),
            opacity_oscillations: Arc::new(AtomicU64::new(0)),
            cap_authz_violations: Arc::new(AtomicU64::new(0)),
            cap_authz_unsigned_policies: Arc::new(AtomicU64::new(0)),
            locality_withdrawals: Arc::new(AtomicU64::new(0)),
            schema_mismatch: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "gateway")]
            governance_changes: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "gateway")]
            governance_unaudited: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "compliance")]
            audit_chain: Arc::new(std::sync::Mutex::new(audit::AuditChainState::new())),
            #[cfg(feature = "compliance")]
            audit_history: Arc::new(audit_history::AuditHistory::default()),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            action_evaluator: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            deployed_policy_revision: arc_swap::ArcSwapOption::from(None),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            evidence_journal: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            history_index: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            exposure_policy: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            exposure_source: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            exposure_counters: exposure::ExposureCounters::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            door_kinds: papaya::HashMap::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            ae_tally_heartbeat: std::sync::atomic::AtomicBool::new(false),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            ae_tally_lock: std::sync::Mutex::new(()),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            execution_authority: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_uses: Arc::new(grant_use::GrantUseLedger::default()),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_decisions_spent: Arc::new(grant_spent::SpentDecisions::default()),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            call_issuer: call_issuer::CallIssuer::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            rpc_rx_late_answers: papaya::HashMap::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            rpc_serve_late_answers: papaya::HashMap::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            door_stops: papaya::HashMap::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            provider_enforcement: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "compliance")]
            declared_authority: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            declared_attached: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "tls")]
            membership: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            capauthz_authorities: std::sync::OnceLock::new(),
            #[cfg(feature = "tls")]
            identity_ledger: Arc::new(revocation::IdentityLedger::default()),
            #[cfg(feature = "tls")]
            ca_commitment: Arc::default(),
            #[cfg(feature = "tls")]
            client_certs: Arc::new(client_cert::ClientCertLedger::default()),
            #[cfg(feature = "tls")]
            client_key_sinks: papaya::HashMap::new(),
            caller_replay: Default::default(),
            request_sends: Default::default(),
            #[cfg(feature = "gateway")]
            passed_over: Default::default(),
            #[cfg(feature = "tls")]
            client_replay: Default::default(),
            #[cfg(feature = "tls")]
            unsigned_actions: Default::default(),
            #[cfg(feature = "gateway")]
            self_dispatches: papaya::HashMap::new(),
            #[cfg(feature = "gateway")]
            gateway_hosted_dropped: std::sync::atomic::AtomicU64::new(0),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_decisions_in_flight: papaya::HashSet::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_issued_refused: Default::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_refusals_unverified: Default::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_refusal_verdicts: Default::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_decision_refusals: Default::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            refusal_rate: Default::default(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            grant_request_refusals: Default::default(),
            #[cfg(feature = "compliance")]
            oidc_verifier: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            exchanged_token_replay: Default::default(),
            #[cfg(feature = "compliance")]
            oidc_exchanger: std::sync::OnceLock::new(),
            causal_misplaced: papaya::HashMap::new(),
            #[cfg(feature = "a2a")]
            a2a_mounted: AtomicBool::new(false),
            #[cfg(feature = "a2a")]
            a2a_default_skill: std::sync::OnceLock::new(),
            guarantees: parking_lot::Mutex::new(guarantee::core_guarantees()),
            started: AtomicBool::new(false),
            late_attachments: std::sync::atomic::AtomicU32::new(0),
            at_rest_cipher_attached: AtomicBool::new(false),
            host_policy: std::sync::OnceLock::new(),
            activation_assessor: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            cohort_budget: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            federation_edge: std::sync::OnceLock::new(),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            federation_clients: std::sync::OnceLock::new(),
            #[cfg(feature = "gateway")]
            egress_credentials: std::sync::OnceLock::new(),
            #[cfg(feature = "gateway")]
            mcp_bridges: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            audit_sink: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            audit_sink_tx: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            audit_sink_unmirrored: AtomicU64::new(0),
            #[cfg(feature = "compliance")]
            decision_trace_file: std::sync::OnceLock::new(),
            #[cfg(feature = "compliance")]
            record_index: Arc::new(record_index::RecordIndex::default()),
            filter_opacity_registry: Arc::new(capability_ops::FilterOpacityRegistry::new()),
            group_roster_cache:  Arc::clone(&group_roster_cache),
            tuning_governor:     Arc::new(tuning_governor::TuningGovernor::default()),
            #[cfg(feature = "llm")]
            llm_skills: std::sync::Arc::new(papaya::HashMap::new()),
            #[cfg(feature = "llm")]
            llm_skill_holders: Arc::default(),
            #[cfg(feature = "llm")]
            llm_dispatch_spawned: std::sync::atomic::AtomicBool::new(false),
            mailbox_in_flight: Default::default(),
            electorate_routes: Arc::clone(&electorate_routes),
        });
        // The acceptor's forgotten-promise detector watches inbound copies of this node's own acceptor records
        // (`acceptor_guard`); installed before any connection exists, once, on the core seam.
        #[cfg(feature = "consensus")]
        acceptor_guard::install(&task_ctx);

        Self {
            node_id,
            config,
            peers: peers_arc,
            bootstrap_peers,
            peer_list_tx,
            gossip_rxs: std::sync::Mutex::new(Some(gossip_rxs_inner)),
            peer_writers: peer_writers_arc,
            pinned_peers,
            driven_stores: Arc::new(papaya::HashMap::new()),
            live_entries: Arc::new(AtomicUsize::new(0)),
            state: AtomicU8::new(AgentState::Idle as u8),
            shutdown_tx: shutdown_tx_arc,
            shard_alive,
            listener_alive: Arc::new(AtomicUsize::new(0)),
            health_monitor_alive,
            depin_rounds: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            gc_alive,
            kv_state,
            task_ctx,
            #[cfg(feature = "compliance")]
            own_heads: Default::default(),
            #[cfg(feature = "gateway")]
            extra_routes: std::sync::Mutex::new(None),
            data_at_rest_cipher: std::sync::OnceLock::new(),
        }
    }

    /// Attach an operator-supplied [`DataAtRestCipher`](crate::DataAtRestCipher)
    /// (WS3 crown-jewel) that envelope-encrypts this node's WAL records and
    /// snapshots before they hit disk, and decrypts them on replay. Opt-in: with
    /// no cipher attached, persistence bytes are written in the clear (unchanged).
    ///
    /// Call **before** [`start`](Self::start); it is read once at startup. Calling
    /// it twice keeps the first cipher (a `warn!` is logged). The substrate stays
    /// neutral on key custody — your impl wraps your KMS/keyring; the same key must
    /// be available across restarts or the node cannot replay its own data.
    ///
    /// Only affects data **at rest**; the gossip wire is secured separately by the
    /// `tls` feature.
    pub fn with_data_at_rest_cipher(
        &self,
        cipher: Arc<dyn crate::persistence::DataAtRestCipher>,
    ) {
        self.note_attachment("with_data_at_rest_cipher");
        // G13: after the lifecycle boundary the writer has already read its cipher, so an attach now
        // would be accepted and do nothing — plaintext on disk with a report saying `enforced`. It
        // is **rejected**: not set, not reported, and counted (`late_attachments`).
        if self.task_ctx.started.load(Ordering::Acquire) {
            tracing::error!("with_data_at_rest_cipher after start(): rejected — the WAL writer already runs without it; attach before start()");
            return;
        }
        self.task_ctx.at_rest_cipher_attached.store(true, Ordering::Release);
        if self.data_at_rest_cipher.set(cipher).is_err() {
            tracing::warn!("with_data_at_rest_cipher called more than once; keeping the first cipher");
        }
    }

    /// Attach the runtime [`ActionEvaluator`](action_evaluator::ActionEvaluator) this node's
    /// gateway consults before dispatching a client's call (AE slice,
    /// `docs/design/action-envelope-ae0.md`).
    ///
    /// **Inert until attached:** with no evaluator the gateway dispatches exactly as before, so
    /// this is additive for every existing deployment. With one attached, a call whose authority
    /// the policy does not establish is refused **at this gateway** — a route-level preflight, not
    /// enforcement at the effect: anything reaching the provider without traversing this gateway is
    /// outside the guarantee, and the evidence must say so. Settable once; a second call is ignored.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_action_evaluator(&self, evaluator: Arc<dyn action_evaluator::ActionEvaluator>) {
        self.note_attachment("with_action_evaluator");
        // A build without `compliance` has no audit chain, so decisions cannot be recorded. The
        // gateway will still enforce — and that is enforcement without attribution, which is a
        // materially weaker thing than it looks like. Say so at attach time rather than leaving an
        // operator to discover it from an empty evidence stream.
        #[cfg(not(feature = "compliance"))]
        tracing::warn!(
            "with_action_evaluator: this build has no audit chain (`compliance` is off), so gateway \
             decisions will be enforced but NOT recorded"
        );
        if self.task_ctx.evidence_journal.get().is_none() {
            tracing::warn!(
                "with_action_evaluator: no evidence journal is attached (see with_evidence_journal), \
                 so gateway decisions will be enforced but NOT recorded"
            );
        }
        if self.task_ctx.action_evaluator.set(evaluator).is_err() {
            tracing::warn!("with_action_evaluator: an evaluator is already attached; ignoring");
            return;
        }
        self.load_history_if_wanted();
    }

    /// Attach the **causal exposure policy** (adopter-surface Y5): the `[[rule]]`s carrying an `exposure` table,
    /// which hold new dependent work at the gateway's doors while the actor's unresolved closure is past a threshold
    /// — its size, or the age of its oldest record. It never holds a probe, a compensation, a protective shed or a
    /// rescue from zero ([`exposure`] says why that is structural). **Shadow first:** under the `legacy` and
    /// `observe` profiles it decides and counts ([`exposure_counts`](Self::exposure_counts)) and holds nothing; under
    /// `enforce-local` and `enforce-allocated` it holds. Attach a source too
    /// ([`with_exposure_source`](Self::with_exposure_source)): without one every request a rule selects is *not
    /// established*. A second attach is ignored, with a warning.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_exposure_policy(&self, policy: Arc<exposure::ExposurePolicy>) {
        self.note_attachment("with_exposure_policy");
        if self.task_ctx.action_evaluator.get().is_none() {
            tracing::warn!(
                "with_exposure_policy: no action evaluator is attached, so the gateway's doors decide nothing and the \
                 exposure policy is never consulted (see with_action_evaluator)"
            );
        }
        if self.task_ctx.exposure_policy.set(policy).is_err() {
            tracing::warn!("with_exposure_policy: a policy is already attached; ignoring");
        }
    }

    /// Attach where an actor's unresolved closure is read for the exposure policy (Y5) — the external-effect
    /// reconciler (`mycelium::effects::external::Reconciler`), or a source of the embedder's own. Its actors are
    /// the verified principals the effects' compositions name. A second attach is ignored, with a warning.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_exposure_source(&self, source: Arc<dyn exposure::ExposureSource>) {
        self.note_attachment("with_exposure_source");
        if self.task_ctx.exposure_source.set(source).is_err() {
            tracing::warn!("with_exposure_source: a source is already attached; ignoring");
        }
    }

    /// What the exposure policy has judged, held and would have held since it was attached (Y5).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn exposure_counts(&self) -> exposure::ExposureCounts {
        self.task_ctx.exposure_counters.snapshot()
    }

    /// Read the actor histories from the evidence journal — in the background — once both a journal and an
    /// evaluator that asks for history are attached (post-360 row K). A node whose evaluator never asks never
    /// reads its journal for this.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    fn load_history_if_wanted(&self) {
        let (Some(evaluator), Some(index)) = (self.task_ctx.action_evaluator.get(), self.task_ctx.history_index.get())
        else {
            return;
        };
        let wants = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| evaluator.history_request()))
            .ok()
            .flatten()
            .is_some();
        if wants {
            index.start_loading(self.task_ctx.hlc.decision_now_ms());
        }
    }

    /// Attach the **decision trace** (`docs/plans/guarantees-and-rule-catalogue.md` I7): the
    /// membership governor records every decision it makes and signal admission records its refusals
    /// and sheds, from the values each already produced — no decision changes, nothing is recorded
    /// under a lock, the sink never waits. Set once, before `start()`; a second call warns and is
    /// ignored. Off unless called. The records are read with `mycelium explain`.
    pub fn with_decision_trace(&self, sink: Arc<mycelium_core::decision::DecisionSink>) {
        self.note_attachment("with_decision_trace");
        #[cfg(feature = "compliance")]
        let for_index = Arc::clone(&sink);
        if self.task_ctx.core.decision_sink.set(sink).is_err() {
            tracing::warn!("with_decision_trace: a sink is already attached; ignoring");
        } else {
            // The by-hash read route reads it through its own tap, never through the ring's lock (Y4).
            #[cfg(feature = "compliance")]
            self.with_decision_record_source("agent", for_index);
        }
    }

    /// Register a decision sink with the by-hash read route (`GET /gateway/records/decision/{sha256}`, adopter-surface
    /// Y4) — one this agent does not hold, such as a stem provisioner's (`Provisioner::with_decision_trace`) or an
    /// activation hook's. The route reads it through the sink's record-index tap, so registering never makes a decision
    /// point wait or drop; records the sink kept before it was registered are not served, and are counted as `missed`.
    /// The agent's own sink ([`with_decision_trace`](Self::with_decision_trace)) is registered as `agent`. Labels are
    /// unique: a second source under a registered label, or a sink whose record-index tap already has a live reader, is
    /// refused with a warning. The slot is held for the agent's life. A read-only pointer: it may be set before
    /// or after `start()` and is not counted as a late attachment.
    #[cfg(feature = "compliance")]
    pub fn with_decision_record_source(&self, label: &str, sink: Arc<mycelium_core::decision::DecisionSink>) {
        if let Err(why) = self.task_ctx.record_index.add_source(label, sink) {
            tracing::warn!("with_decision_record_source: {label}: {why}; ignoring");
        }
    }

    /// Declare the decision trace this node's embedder writes (`decisions.jsonl`: one record per line, as
    /// [`DecisionSink::to_jsonl`](mycelium_core::decision::DecisionSink::to_jsonl) renders the records it
    /// [`drain`](mycelium_core::decision::DecisionSink::drain)s), so `GET /gateway/records/decision/{sha256}`
    /// (adopter-surface Y4) can serve a record that has left the sink. The route reads the file; nothing here writes
    /// it. A read-only pointer that changes no decision, so it may be set before or after `start()` and is not counted
    /// as a late attachment; set once, a second call warns and is ignored.
    #[cfg(feature = "compliance")]
    pub fn with_decision_trace_file(&self, path: impl Into<std::path::PathBuf>) {
        if self.task_ctx.decision_trace_file.set(path.into()).is_err() {
            tracing::warn!("with_decision_trace_file: a trace file is already declared; ignoring");
        }
    }

    /// **Whose refusals this node answered and did not record**, and how many, since it started: the most first (#1079). The evidence
    /// journal and the audit chain hold nothing of them but a line in the presenter's next record. Kept for a day after a
    /// presenter's last one.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn evidence_refusals_not_recorded(&self) -> Vec<refusal_rate::RefusalsNotRecorded> {
        self.task_ctx.refusal_rate.left_out()
    }

    /// Attach the node-local evidence journal decisions are recorded in (AE0 §5).
    ///
    /// **Evidence never gossips.** The journal is a local append-only file; what reaches the
    /// tamper-evident chain is an [`AeReference`](action_evaluator::AeReference) carrying the
    /// journal record's content hash and nothing that would disseminate the decision's details.
    ///
    /// Without a journal an attached evaluator still enforces, and records nothing —
    /// [`with_action_evaluator`](Self::with_action_evaluator) warns about that, because an operator
    /// should not have to infer it from an empty evidence stream.
    ///
    /// The journal waits for its disk as long as this node's `evidence_ack_timeout_ms` says, from here on.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_evidence_journal(&self, journal: Arc<evidence_journal::EvidenceJournal>) {
        self.note_attachment("with_evidence_journal");
        if self.task_ctx.evidence_journal.get().is_some() {
            tracing::warn!("with_evidence_journal: a journal is already attached; ignoring");
            return;
        }
        // The actor histories an evaluator may decide on (post-360 row K): read from what the journal already
        // holds — so a restart keeps them — in the background, and only once an evaluator asks for history.
        let index = Arc::new(evidence_journal::HistoryIndex::new(&journal));
        let bounded = Arc::clone(&journal);
        if self.task_ctx.evidence_journal.set(journal).is_err() {
            tracing::warn!("with_evidence_journal: a journal is already attached; ignoring");
            return;
        }
        bounded.set_ack_timeout_ms(self.config.evidence_ack_timeout_ms);
        let _ = self.task_ctx.history_index.set(index);
        self.load_history_if_wanted();
    }

    /// **Enforce authority where the work happens** (Boundary H closure plan C3).
    ///
    /// With this on, every **protected** RPC this node receives (`mcp.invoke`, `skill.invoke`, and
    /// any kind in `protected_rpc_kinds`) runs the same action preflight a gateway runs, as the
    /// enforcement point `provider`, before any handler sees it: in the MCP tool loop, in every
    /// [`rpc_rx`](crate::ServiceHandle::rpc_rx) receiver, and in the SDK serve stream. The node's
    /// action evaluator decides; a presented mandate is verified by the node's own
    /// [`ExecutionAuthority`](crate::ExecutionAuthority) (P2 and A1), never taken from a gateway;
    /// the decision is recorded in the node's evidence journal. A refusal is answered with an error
    /// and the handler never runs.
    ///
    /// **Fails closed:** with enforcement on and no action evaluator attached, protected work is
    /// refused. Direct member calls are checked the same as gateway calls, which is the point: the
    /// gateway is no longer the only door that asks.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_provider_enforcement(&self) {
        self.note_attachment("with_provider_enforcement");
        self.task_ctx.provider_enforcement.store(true, std::sync::atomic::Ordering::Release);
    }

    /// **Cap a declared population together** at this provider (Boundary H closure plan C4, H6).
    ///
    /// Every protected call this node admits takes a place in `budget` for each cohort its
    /// **verified** principal belongs to in `view` (declarations from operators this node trusts,
    /// verified through `external`), or in the single undeclared pool. The place is held while the
    /// call is in flight; a full pool refuses the call `AtCapacity` (JSON-RPC `-32004`) and nothing
    /// runs. A caller cannot name its cohort: membership comes only from `view`.
    ///
    /// Independent of [`with_provider_enforcement`](Self::with_provider_enforcement); with both on, a
    /// call takes budget only once the policy has admitted it. Stated limits, as H6's: per provider
    /// instance, and concurrency, not rate. Set once; a second call is ignored with a warning.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_cohort_budget(
        &self,
        budget: Arc<crate::knowledge::cohort_budget::CohortBudget>,
        view: crate::knowledge::cohort::CohortView,
        external: impl Into<crate::knowledge::issuer::SharedExternalIssuers>,
    ) {
        self.note_attachment("with_cohort_budget");
        let b = Arc::new(provider_enforcement::ProviderBudget::new(budget, view, external));
        if self.task_ctx.cohort_budget.set(b).is_err() {
            tracing::warn!("with_cohort_budget: a cohort budget is already attached; ignoring");
        }
    }

    /// Offer a signed cohort declaration to the provider's budget view. It must have been signed for this node's fleet
    /// ([`fleet_id`](Self::fleet_id)). `None` if no budget is attached.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn offer_cohort_declaration(
        &self,
        signed: &crate::knowledge::cohort::SignedCohortDeclaration,
    ) -> Option<crate::knowledge::cohort::CohortOffer> {
        let b = self.task_ctx.cohort_budget.get()?;
        Some(b.offer(signed, fleet_of(&self.task_ctx), &gateway_member_keys(&self.task_ctx)))
    }

    /// Protected calls this provider refused for want of room in a cohort budget, since the budget
    /// was attached. `0` without one.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn cohort_budget_refusals(&self) -> u64 {
        self.task_ctx.cohort_budget.get().map_or(0, |b| b.refusals())
    }

    #[cfg(all(feature = "gateway", feature = "tls"))]
    /// **Establish mandates at this gateway** (Boundary H A1). With an authority attached, a call
    /// that presents a signed grant in `params._meta.mandate` gets a real mandate finding in its
    /// action envelope — established, refused or unknown — after P2's checks and A1's execution gate,
    /// and the envelope's window is clamped to the mandate's. Without one, the gateway binds no
    /// mandate, exactly as before. Set once; a second call is ignored with a warning.
    pub fn with_execution_authority(&self, authority: Arc<gateway_authority::ExecutionAuthority>) {
        self.note_attachment("with_execution_authority");
        // Closure plan C8: this reader starts now, so a checkpoint replayed from before the start
        // cannot refresh its revocation view.
        authority.mark_started(self.task_ctx.hlc.decision_now_ms());
        // Closure plan C10: re-check running work periodically, so work admitted under a mandate
        // stops when the mandate expires, is revoked, goes stale or is superseded.
        {
            let (ctx, sweeper) = (Arc::clone(&self.task_ctx), Arc::clone(&authority));
            let mut shutdown = self.task_ctx.shutdown_tx.subscribe();
            self.task_ctx.spawn_task(async move {
                loop {
                    let interval = sweeper.sweep_interval_ms();
                    tokio::select! {
                        biased;
                        _ = capability_ops::await_shutdown(&mut shutdown) => break,
                        _ = mycelium_core::sim_seam::sleep_ms("authority/sweep", interval) => {}
                    }
                    sweeper.sweep(ctx.hlc.decision_now_ms());
                }
            });
        }
        // Adopter-surface X3 (second PR): a grant's checkpoints travel in the KV (`grant/{agent}/{request}/checkpoint`);
        // every one that lands here is offered to this authority, so a grant issued — or revoked — at another node is
        // known to this node's verifier and to its sweep.
        // Woken by a checkpoint's or a revocation's write only, not by every key under the prefix (#678's review, finding 4).
        grant_revocations::feed(&self.task_ctx, Arc::clone(&authority));
        // And each revocation as it arrives, for a member may write over it before the store is read.
        grant_revocations::read_on_arrival(&self.task_ctx, Arc::clone(&authority), "authority/grant-arrivals", "grant/", grant_revocations::holds_revocations, |authority, key, c| {
            // Of a grant this node has heard of, as it has of every one it ran work under.
            grant_revocations::concerns_a_grant(authority, key, c) && authority.holds_checkpoint(&c.authority, &c.scope, 0)
        });
        // The same of a call's cancel, where this node holds that call's window.
        grant_revocations::read_on_arrival(&self.task_ctx, Arc::clone(&authority), "authority/call-arrivals", gateway_authority::CALL_KEY_PREFIX, gateway_authority::holds_call_checkpoints, |authority, key, c| {
            gateway_authority::call_key_scope(key).is_some_and(|(by, scope)| by == c.authority && scope == c.scope && authority.holds_call_window(&by, &scope))
        });
        // What is deleted at a revocation key is remembered, for the store does not for long (#1167).
        grant_revocations::GrantEndings::start(&self.task_ctx);
        // Identity-and-lifecycle I4: a `call:` mandate's checkpoints travel in the KV too
        // (`call/{gateway}/{term}/checkpoint`). A write under the family wakes this loop, which reads the written key
        // if this node holds that call's window — never the family, and not the windows it holds — so a call
        // cancelled at its gateway is known to this node's sweep, and another node's calls cost it one map lookup.
        {
            let (ctx, authority) = (Arc::clone(&self.task_ctx), Arc::clone(&authority));
            let mut shutdown = self.task_ctx.shutdown_tx.subscribe();
            // Subscribed before the task is spawned, so no write between attaching and the task's first poll is missed.
            let mut feed = gateway_authority::CallFeed::subscribe(&ctx);
            self.task_ctx.spawn_task(async move {
                loop {
                    tokio::select! {
                        _ = capability_ops::await_shutdown(&mut shutdown) => break,
                        changed = feed.changed() => { if !changed { break; } }
                    }
                    gateway_authority::feed_call_checkpoints(&ctx, &authority, &mut feed).await;
                }
            });
        }
        // Identity-and-lifecycle I4, PR 2: the collector of the `call/` and `grant/` families (D-5), once per node — only
        // with `collect_expired_records` on (#794's review, K3).
        let _ = call_issuer::start_collector(&self.task_ctx);
        // Identity-and-lifecycle I1: the authority verifies a client holder's possession by the client's current key, so
        // its external issuers are fed each one — those on record now, and each as the fold raises it. Only the
        // authority attached is fed (#743's review, item 9): one refused as a second is not registered.
        let sink = authority.external_issuers();
        if self.task_ctx.execution_authority.set(authority).is_err() {
            tracing::warn!("with_execution_authority: an execution authority is already attached; ignoring");
        } else {
            self.task_ctx.client_key_sinks.pin().insert(sink.id(), sink);
            client_cert::feed_client_keys(&self.task_ctx);
        }
    }

    #[cfg(all(feature = "gateway", feature = "tls"))]
    /// Offer a revocation checkpoint to this gateway's execution authority. `None` if none is attached.
    pub fn offer_revocation_checkpoint(
        &self,
        signed: &crate::mandate::authority::SignedRevocationCheckpoint,
    ) -> Option<crate::mandate::authority::CheckpointOffer> {
        let authority = self.task_ctx.execution_authority.get()?;
        // Checkpoint freshness is a deadline comparison, so it needs a live clock — a frozen
        // one would make a stale checkpoint look current forever. See `Hlc::decision_now_ms`.
        let now_ms = self.task_ctx.hlc.decision_now_ms();
        Some(authority.offer_checkpoint(signed, now_ms, fleet_of(&self.task_ctx), &gateway_member_keys(&self.task_ctx)))
    }

    /// Record the policy revision an operator has reported as **deployed**.
    ///
    /// The gateway puts this on every action envelope as `expected_policy_revision`. Until it is
    /// set the seam's stale-policy check has nothing to compare against and simply does not fire —
    /// so a gateway running a superseded policy is undetectable, which is the condition the check
    /// exists for. Set it to the same string the deployment report carries.
    ///
    /// Callable again after a policy reload: the value is replaced wholesale, and the next dispatch
    /// uses the new one.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn set_deployed_policy_revision(&self, revision: impl Into<String>) {
        self.task_ctx
            .deployed_policy_revision
            .store(Some(Arc::new(revision.into())));
    }

    /// The deployed policy revision this node is comparing decisions against, if any.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn deployed_policy_revision(&self) -> Option<String> {
        self.task_ctx
            .deployed_policy_revision
            .load_full()
            .map(|s| (*s).clone())
    }

    /// Attach an external audit sink (SOC 2 WS-C) — a SIEM / WORM destination. Every record
    /// sealed after `start()` is mirrored to it on a background drain task, off the write path.
    /// The in-cluster hash-chain remains authoritative. Call before `start()`; idempotent
    /// (first sink wins). Needs the `compliance` feature and `GossipConfig::tls`.
    #[cfg(feature = "compliance")]
    pub fn with_audit_sink(&self, sink: Arc<dyn audit::AuditSink>) {
        self.note_attachment("with_audit_sink");
        if self.task_ctx.audit_sink.set(sink).is_err() {
            tracing::warn!("with_audit_sink called more than once; keeping the first sink");
        }
    }
}

#[cfg(feature = "gateway")]
impl GossipAgent {
    /// Registers application-level axum routes to be merged into the embedded HTTP gateway.
    /// **Every route it brings is gated** (SR1), and so is a fallback it sets: on a gateway with a
    /// credential model it answers only to a bearer, and under `compliance` only to the scope `required_scope` names for it —
    /// deny-by-default `admin` for a path the library does not know. A route meant to answer without
    /// a credential, or under a scope of its own, is declared with
    /// [`with_declared_routes`](Self::with_declared_routes).
    ///
    /// Call this after [`new`](Self::new) and before [`start`](Self::start).
    /// The supplied `routes` must already have their state attached (call `.with_state(…)`
    /// on them before passing here so they are `Router<()>`). Routes registered after
    /// `start` is called are silently ignored.
    ///
    /// May be called multiple times; routers are **merged**, so application
    /// routes compose with [`with_a2a`](Self::with_a2a) and other adapters
    /// rather than replacing them.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use mycelium::{GossipAgent, GossipConfig, NodeId};
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// # let agent = GossipAgent::new(NodeId::new("127.0.0.1", 7000)?, GossipConfig::default());
    /// async fn my_handler() -> &'static str { "ok" }
    /// // Attach state with `.with_state(…)` before passing so the router is `Router<()>`.
    /// let extra = axum::Router::new()
    ///     .route("/my-endpoint", axum::routing::get(my_handler));
    /// agent.with_http_routes(extra);
    /// agent.start().await?;
    /// # Ok(()) }
    /// ```
    pub fn with_http_routes(&self, routes: axum::Router) {
        self.note_attachment("with_http_routes");
        // Merge, don't replace: callers compose routers (`with_a2a()` +
        // application routes) and a last-caller-wins slot silently dropped
        // every earlier registration — skillrunner's management dashboard
        // erased the A2A endpoints for as long as both were enabled.
        let mut slot = self.extra_routes.lock().unwrap_or_else(|e| e.into_inner());
        let extra = slot.get_or_insert_with(Default::default);
        extra.undeclared = Some(match extra.undeclared.take() {
            Some(existing) => existing.merge(routes),
            None           => routes,
        });
    }

    /// Registers routes **with their policy** (SR1): each one declared public, with its reason, or gated
    /// under a scope — see [`DeclaredRoutes`]. A route declared public is the only kind a gateway with a
    /// credential model answers without a bearer; the declared public set is logged at start. Call before
    /// [`start`](Self::start), like [`with_http_routes`](Self::with_http_routes); may be called more than
    /// once. The routers are merged when the gateway's router is assembled, inside `start()`: two that
    /// register one path and method refuse the start before anything is started:
    /// `start()` returns an error naming the conflict; under `panic = "abort"` (Mycelium's own release
    /// profile) the process aborts at start instead.
    pub fn with_declared_routes(&self, routes: DeclaredRoutes) {
        self.note_attachment("with_declared_routes");
        self.merge_declared_routes(routes);
    }

    /// The merge [`with_declared_routes`](Self::with_declared_routes) performs, without counting — for an
    /// attacher that has already counted itself under its own name.
    fn merge_declared_routes(&self, routes: DeclaredRoutes) {
        let mut slot = self.extra_routes.lock().unwrap_or_else(|e| e.into_inner());
        slot.get_or_insert_with(Default::default).declared.push(routes);
    }

    /// Attach the federation edge (item 2 PR 8): this domain's identity, exports, policy and
    /// trust bundle. Serves the filtered catalogue on `/federation/catalog` and admits federated
    /// credentials on `/a2a`. Call **before** `start()`, like [`with_a2a`](Self::with_a2a): the
    /// catalogue route is merged into the gateway's routes at start. A second call keeps the
    /// first edge and warns.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_federation_edge(self, edge: Arc<crate::federation::edge::FederationEdge>) -> Self {
        self.note_attachment("with_federation_edge");
        if self.federation_attachment_is_inert("with_federation_edge") {
            return self;
        }
        if self.task_ctx.federation_edge.set(Arc::clone(&edge)).is_err() {
            tracing::warn!("with_federation_edge: an edge is already attached; keeping the first");
            return self;
        }
        self.merge_declared_routes(DeclaredRoutes::declare_paths(federation_http::federation_router(edge), http::FEDERATION_ROUTES));
        self
    }

    /// Whether a federation attachment arriving now must be ignored (adopter-surface Y7, review
    /// finding 1). After `start()` under `secure-multi-domain`, an edge or clients are **inert**: that
    /// profile's check ran at the boundary over what was attached then, and its `fed.*` guarantees read a
    /// node with no edge or client as facing no partner — so an edge attached later, unchecked, would
    /// admit federated credentials the check never saw. Only that profile requires anything of an edge
    /// or a client, so only it is narrowed (the confirmation round's decision): under `dev` and
    /// `secure-single-domain` the attachment takes effect as before. Counted as late either way (G13).
    /// The caller is told by a warning, not an error — the builders return `Self`, and the fail-safe
    /// outcome is the node as it was checked.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    fn federation_attachment_is_inert(&self, what: &'static str) -> bool {
        if !self.task_ctx.started.load(Ordering::Acquire) {
            return false;
        }
        let (profile, _) = guarantee::selected_profile(&self.config);
        if profile.name != guarantee::SECURE_MULTI_DOMAIN.name {
            return false;
        }
        tracing::warn!(
            profile = profile.name,
            "{what}: ignored — attached after start() under profile `{}`, whose check at start did not see it; \
             attach federation before start()",
            profile.name
        );
        true
    }

    /// Attach this node's **consumer** side of federation (item 2 row 11): one
    /// [`FederationClient`](crate::federation::client::FederationClient) per partner domain this
    /// node may call out to.
    ///
    /// This is what makes the `/gateway/federation/*` routes — and so the Python and TypeScript
    /// SDK verbs — do anything: without it they answer *no client is configured for that domain*.
    /// The edge ([`with_federation_edge`](Self::with_federation_edge)) is the other direction and
    /// is independent; a node may have either, both or neither.
    ///
    /// **The principal on the wire is the gateway caller's, not the client's.** Each configured
    /// client carries a principal for its own discovery, but a call dispatched through the gateway
    /// is minted under the authenticated local caller's principal
    /// ([`FederationClient::call_as`](crate::federation::client::FederationClient::call_as)) — the
    /// gateway never speaks to a partner as itself on a client's behalf.
    ///
    /// Two clients for the same partner is a configuration fault: the second is dropped with a
    /// warning, because which one answered would otherwise depend on registration order. Call
    /// **before** `start()`; a second call keeps the first set and warns.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub fn with_federation_clients(
        self,
        clients: impl IntoIterator<Item = Arc<crate::federation::client::FederationClient>>,
    ) -> Self {
        // Counted like every other attachment after the boundary (G13): the `fed.*` guarantees read
        // these clients, so a set attached after `start()` is one the logged report never saw.
        self.note_attachment("with_federation_clients");
        if self.federation_attachment_is_inert("with_federation_clients") {
            return self;
        }
        let mut kept: Vec<Arc<crate::federation::client::FederationClient>> = Vec::new();
        for c in clients {
            // The node's outbound allow-list reaches a client built without one (`report.egress`,
            // plan §8); a client that carries its own policy keeps it.
            if !self.config.egress.allow_hosts.is_empty() && c.set_egress(self.config.egress.clone()) {
                tracing::debug!(partner = %c.partner(), "with_federation_clients: the node's egress policy applies to this client");
            }
            if kept.iter().any(|k| k.partner() == c.partner()) {
                tracing::warn!(partner = %c.partner(), "with_federation_clients: a client for this partner is already configured; dropping the duplicate");
                continue;
            }
            kept.push(c);
        }
        if self.task_ctx.federation_clients.set(kept).is_err() {
            tracing::warn!("with_federation_clients: clients are already attached; keeping the first set");
        }
        self
    }

    /// Registers the A2A (Agent-to-Agent protocol) endpoints on this node's HTTP gateway.
    ///
    /// Adds the agent card at `GET /.well-known/agent-card.json` (and at the pre-0.3 path
    /// `/.well-known/agent.json`, kept for one release) and `POST /a2a` (JSON-RPC: the A2A 1.0 methods,
    /// their 0.3 names, and the pre-0.2 `tasks/*` methods, kept for one release — `a2a` module doc).
    /// The card is built from the live `cap/` KV prefix, so skills become visible as capabilities are
    /// advertised. A message names its skill in `metadata.skillId`; one that names none reaches
    /// [`with_a2a_default_skill`](Self::with_a2a_default_skill)'s skill, or is refused.
    ///
    /// Must be called before [`start`](Self::start). Requires the `a2a` cargo feature.
    ///
    /// Mount the A2A (agent-to-agent) surface at `POST /a2a`.
    ///
    /// **`/a2a` uses *optional* authentication, and that is the thing to understand before calling
    /// this.** Three cases:
    ///
    /// - a **federation credential** is presented → the caller is that partner, authenticated here
    ///   and authorised for its export in the handler (present-and-refused is a refusal, never
    ///   anonymous);
    /// - a **bearer token** is presented → it resolves to a named principal, but its **scopes are
    ///   deliberately dropped**: authority on this surface comes from policy, not the scope table;
    /// - **nothing** is presented → the caller is anonymous.
    ///
    /// Unlike `/mcp`, which requires the `mcp:invoke` scope, `/a2a` has **no scope floor**. With an
    /// [`ActionEvaluator`](action_evaluator::ActionEvaluator) attached, that is by design — the
    /// evaluator decides per call, which is a finer instrument than a scope. With **no** evaluator
    /// attached the AE seam is inert, and an anonymous caller reaches skill dispatch.
    ///
    /// That is fine on a trusted LAN and is not fine on an untrusted network, so this warns when it
    /// mounts into the second configuration rather than leaving it to be discovered.
    ///
    /// The same mount is made by `start()` when the configuration sets
    /// [`gateway_a2a`](crate::GossipConfig::gateway_a2a) — the switch for a node built from configuration
    /// alone. Either way it is mounted once: a second call, or this call beside the switch, mounts nothing more.
    #[cfg(feature = "a2a")]
    pub fn with_a2a(self) -> Self {
        self.mount_a2a();
        self
    }

    /// The mount behind [`with_a2a`](Self::with_a2a) and `gateway_a2a`: once per node.
    #[cfg(feature = "a2a")]
    pub(crate) fn mount_a2a(&self) {
        // An open surface is a deployment decision; it must not be an accident. `/a2a` has no scope
        // floor and a bearer does not gate it, so without an evaluator an anonymous caller reaches
        // skill dispatch. Verified by probe (2026-09-25): `tasks/send` from an unauthenticated
        // client returned `skill not found` rather than a refusal — it had passed every gate and
        // failed only on resolution. The warning is raised by `start()` from
        // `a2a_dispatch_is_anonymous`, not here: an evaluator attached after this call counts, and
        // the attach-time predicate once required *no bearer* too, so a node with a bearer and no
        // evaluator — the exact exposed case — got no warning (I1 audit, 2026-10-02).
        // Once: a second router with the same paths would make axum's merge panic (overlapping routes).
        if self.task_ctx.a2a_mounted.swap(true, Ordering::AcqRel) {
            return;
        }

        let ctx   = Arc::clone(&self.task_ctx);
        let tasks = Arc::new(papaya::HashMap::<String, a2a::A2aTask>::new());
        a2a::spawn_cleanup(Arc::clone(&tasks), self.task_ctx.shutdown_tx.subscribe());
        let router = a2a::a2a_router_full(ctx, tasks);
        self.note_attachment("with_http_routes");
        self.merge_declared_routes(DeclaredRoutes::declare_paths(router, http::A2A_ROUTES));
    }

    /// The skill an A2A message reaches when it names none (plan row N). A standard A2A client — the
    /// `a2a-sdk`, Strands Agents — sends a message and never a skill; Mycelium's own `skillId` parameter
    /// is not something it knows to set. A message that names a skill in `metadata.skillId` (the
    /// message's or the request's) still reaches that skill; one that names none reaches this one, and
    /// without it is refused `-32602` naming `metadata.skillId`. The card states which.
    ///
    /// `namespace`/`name` must each be one key segment (`capability_name_problem`) with no leading or trailing
    /// whitespace (`a2a_default_skill_problem`); one that is not,
    /// or a second call, is ignored with a warning and the first setting kept. The default is a name,
    /// not a grant: the call runs the same doors as a named skill — the evaluator, mandates, evidence.
    ///
    /// The same default from configuration is
    /// [`gateway_a2a_default_skill`](crate::GossipConfig::gateway_a2a_default_skill); beside this call it must name
    /// the same skill, or `start()` refuses it by name rather than let one silently win.
    #[cfg(feature = "a2a")]
    pub fn with_a2a_default_skill(self, namespace: &str, name: &str) -> Self {
        if let Some(problem) = a2a_default_skill_problem(namespace, name) {
            tracing::warn!(namespace, name, problem, "with_a2a_default_skill: not a skill name; no default set");
            return self;
        }
        if self.task_ctx.a2a_default_skill.set(format!("{namespace}/{name}")).is_err() {
            tracing::warn!(namespace, name, "with_a2a_default_skill: a default is already set; keeping the first");
        }
        self
    }
}

/// Why `namespace`/`name` cannot be `/a2a`'s default skill, or `None` when they can: a capability name
/// (`capability_name_problem`), with no leading or trailing whitespace in either segment — such a name would be
/// accepted and no advertised skill would ever match it, so every message without a skill would fail to resolve.
/// Shared by `with_a2a_default_skill` and the `gateway_a2a_default_skill` check in `preflight()`.
#[cfg(feature = "a2a")]
pub(crate) fn a2a_default_skill_problem(namespace: &str, name: &str) -> Option<&'static str> {
    crate::capability::capability_name_problem(namespace, name).or_else(|| {
        [namespace, name]
            .iter()
            .any(|s| s.trim() != *s)
            .then_some("ns and name must have no leading or trailing whitespace")
    })
}

impl GossipAgent {
    /// Whether an anonymous caller to `/a2a` reaches skill dispatch on this node: the route is
    /// served (mounted, or `gateway_a2a` set) and no action evaluator is attached. A configured bearer does **not** change this —
    /// `/a2a` admits an absent bearer as anonymous and drops a present one's scopes
    /// (`a2a_optional_auth`). In a build without `gateway` + `tls` there cannot be an evaluator.
    ///
    /// A planned `[authority]` counts as the evaluator: `start()` attaches it after `preflight()` has logged this
    /// warning and before the boundary (or refuses), and `mycelium doctor` sets it in memory — the reading
    /// `ae.recorded_before_dispatch` takes of the declared journal (#749's review, finding 1).
    #[cfg(feature = "a2a")]
    pub(crate) fn a2a_dispatch_is_anonymous(&self) -> bool {
        #[cfg(all(feature = "gateway", feature = "tls"))]
        #[allow(unused_mut)]
        let mut no_evaluator = self.task_ctx.action_evaluator.get().is_none();
        #[cfg(feature = "compliance")]
        if self.task_ctx.declared_authority.get().is_some() {
            no_evaluator = false;
        }
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        let no_evaluator = true;
        self.task_ctx.a2a_served() && no_evaluator
    }

    /// **Every registered guarantee, resolved against this node as built and configured** — the
    /// startup report (`docs/plans/guarantees-and-rule-catalogue.md` I2), recomputed live. Its
    /// strongest sentence is `node_requirements_satisfied()`; what a node cannot see is `unresolved()`.
    pub fn guarantee_report(&self) -> guarantee::GuaranteeReport {
        guarantee::report(&self.task_ctx)
    }

    /// Register a guarantee from outside the core set — a companion's — **before `start()`**. A
    /// duplicate id, a core id, or a registration after the boundary is refused by name (plan G11).
    pub fn register_guarantee(&self, desc: guarantee::GuaranteeDescriptor) -> Result<(), crate::error::GossipError> {
        guarantee::register(&self.task_ctx, desc)
    }

    /// How many attachments were made after the lifecycle boundary. Non-zero means the report logged
    /// at `start()` is stale; `guarantee_report()` is live.
    pub fn late_attachments(&self) -> u32 {
        self.task_ctx.late_attachments.load(Ordering::Relaxed)
    }

    /// Plan G13: an attachment after `start()` is counted and said, because the startup report was
    /// computed without it — and for the at-rest cipher, because the WAL has been written without it.
    pub(crate) fn note_attachment(&self, what: &'static str) {
        if self.task_ctx.started.load(Ordering::Acquire) {
            self.task_ctx.late_attachments.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                "{what}: attached after start(). The guarantee report logged at start did not see it; \
                 call `guarantee_report()` for the live view, and attach before start() in production"
            );
        }
    }

    /// Creates an [`AgentStateMachine`] bound to this node.
    ///
    /// The state machine writes every committed transition to `agent/{node}/state`
    /// in the gossip KV store (visible to the whole mesh) and emits an
    /// `agent.state` signal. Policy guards in `policy` are checked synchronously
    /// (and asynchronously for approval flows) before each transition.
    ///
    /// Turn and tool-call counters are reset when the state machine enters
    /// `Idle`, `Done`, or `Failed` — i.e., at the start of each new task.
    pub fn agent_state_machine(&self, policy: AgentPolicy) -> Arc<AgentStateMachine> {
        AgentStateMachine::new(Arc::clone(&self.task_ctx), policy)
    }

    /// This node's outbound [`EgressPolicy`](crate::EgressPolicy) (WS3). Consulted
    /// before the substrate makes outbound HTTP requests it *chooses* to make —
    /// the MCP client bridge, capability probes, and LLM-backend calls. Empty
    /// `allow_hosts` (default) permits all.
    pub fn egress_policy(&self) -> &crate::config::EgressPolicy {
        &self.config.egress
    }

    /// The egress gate's credential bindings (post-360 plan row L): what resolves a
    /// [`credential_placeholder`](crate::config::credential_placeholder) into a secret, only on a
    /// request to the host its binding names. `None` before `start()` (the values are read there,
    /// once) and when `GossipConfig::egress_credentials` is empty. Hand it to a client that sends
    /// placeholders — `OpenAiBackend::with_credentials`, or [`EgressCredentials::send`](crate::EgressCredentials::send).
    #[cfg(feature = "gateway")]
    pub fn egress_credentials(&self) -> Option<Arc<egress_credentials::EgressCredentials>> {
        self.task_ctx.egress_credentials.get().cloned()
    }
}

/// Hot certificate / identity rotation (WS5; `tls` feature).
#[cfg(feature = "tls")]
impl GossipAgent {
    /// Where a **client** principal's key stands at this node (identity-and-lifecycle I1): `Current` when the
    /// principal's newest verified client certificate (`sys/client-cert/`) is for `key`, `Superseded` when a newer
    /// one has been read, `Unknown` when no verified certificate names `key` for `principal` (or this node has no
    /// `[tls]`). Folds the principal's records first. `principal` is `token:{issuer}/{name}`.
    pub fn client_key_standing(&self, principal: &str, key: &[u8; 32]) -> client_cert::ClientKeyStanding {
        client_cert::client_key_standing(&self.task_ctx, principal, key)
    }

    /// Where a **consent** principal's P-256 key stands at this node (identity-and-lifecycle I7): as
    /// [`client_key_standing`](Self::client_key_standing), within `consent:{issuer}/{name}` only — the developer's
    /// consent certificates supersede one another and never a `token:` key. `point` is the uncompressed X9.63 point.
    pub fn consent_key_standing(&self, principal: &str, point: &[u8; 65]) -> client_cert::ClientKeyStanding {
        client_cert::consent_key_standing(&self.task_ctx, principal, point)
    }

    /// Publish a client certificate, or a consent certificate (identity-and-lifecycle I7), as its principal's
    /// record — what `POST /gateway/identity/client-cert` does, for an embedder. Judged first: a certificate the
    /// fleet CA issued, not issued in the future, not older than the principal's newest already read. For a consent
    /// certificate the answer's `key` is **the SHA-256 of the P-256 point**, not a key (`key_hex` holds the point),
    /// and `grade` is what the issuing operator was told at enrolment.
    pub fn publish_client_cert(&self, der: &[u8]) -> Result<client_cert::Published, client_cert::PublishRefusal> {
        client_cert::publish(&self.task_ctx, der)
    }

    /// Sign `msg` with this node's Ed25519 **identity** key — the same key behind TLS and gossip
    /// `SignedData`. `None` if no `tls` identity is configured. Public so a caller can **self-certify** a
    /// document of its own form under the node identity without reaching into the substrate; the matching key is [`identity_public_key`](Self::identity_public_key).
    ///
    /// **The caller owns the message's domain.** This signs `msg` as given, so a caller **must**
    /// pass a message that says what it is — a domain prefix of its own, or a self-describing
    /// document — never bare caller-shaped bytes. The identity proof (`mycelium.identity/proof/1 ‖ …`) is verified over
    /// a tagged message, so a signature made here cannot be mistaken for one unless `msg` begins with that exact tag, which no
    /// caller should produce. A consensus message, a proof of possession and every other record of the signing envelope are out of
    /// its reach altogether (below). KV `SignedData` is tagged too (`mycelium.kv/update/1`, post-360 row F;
    /// the bare form accepted for one release). Role claims, audit records and revocation events are still verified
    /// over untagged canonical bytes (`docs/operations/what-is-proven.md`), so a message that could
    /// parse as one of those is the caller's to avoid.
    ///
    /// **Refuses a message that begins `mycelium/sig/`** (`None`): that is how the signing envelope's bytes begin, so
    /// this never makes a signature that [`sig::verify`](crate::sig::verify) accepts. To sign an application's data so
    /// that it cannot be read as anything else, use [`sign_app`](Self::sign_app).
    pub fn sign_with_identity(&self, msg: &[u8]) -> Option<[u8; 64]> {
        if crate::sig::is_enveloped(msg) {
            tracing::warn!("sign_with_identity refused a message that begins as the signing envelope does; nothing was signed");
            return None;
        }
        let tls = self.task_ctx.tls.get()?;
        Some(crate::tls::sign_bytes(&tls.signing_key(), msg))
    }

    /// Sign an application's own data with this node's identity key, as `app/{name}` in this node's fleet
    /// ([`fleet_id`](Self::fleet_id); `docs/reference/signatures.md`). A reader checks it with
    /// [`sig::verify_app`](crate::sig::verify_app), under its own fleet's id and against the keys it trusts for this node
    /// ([`trusted_identity_keys`](Self::trusted_identity_keys)). `name` is 1 to 64 of `a-z`, `0-9`, `.` and `-`; the
    /// prefix is always added, so no name makes a record of the substrate.
    pub fn sign_app(&self, name: &str, payload: &[u8]) -> Result<crate::sig::Signature, SignAppError> {
        let name = crate::sig::AppName::new(name).ok_or(SignAppError::Name)?;
        let tls = self.task_ctx.tls.get().ok_or(SignAppError::NoIdentity)?;
        crate::sig::sign_app(tls.fleet(), &name, &crate::sig::SecretKey::ed25519(&tls.signing_key()), payload).map_err(SignAppError::Sign)
    }

    /// Sign `payload` with this node's identity key as a record that **states the fleet it comes from**, for readers that
    /// may be in none: AgentFacts' two kinds, [`FACTS_DOCUMENT`](crate::sig::domain::FACTS_DOCUMENT) and
    /// [`FACTS_FIELD`](crate::sig::domain::FACTS_FIELD), are the only ones [`Origin`](crate::sig::Origin) allows. The fleet
    /// is this node's ([`fleet_id`](Self::fleet_id)), and the record must carry it. **`payload` is signed as given**: nothing
    /// here checks that it is AgentFacts, or that it is about this node. `None` without a `tls` identity. For the
    /// `mycelium-agentfacts` companion, which builds and reads the payloads.
    #[cfg(feature = "tls")]
    pub fn sign_origin(&self, domain: &crate::sig::Domain<crate::sig::Origin>, payload: &[u8]) -> Option<crate::sig::Signature> {
        let tls = self.task_ctx.tls.get()?;
        crate::sig::sign(domain, crate::sig::OriginFleet(tls.fleet()), &crate::sig::SecretKey::ed25519(&tls.signing_key()), payload).ok()
    }

    /// Prove that this node holds `grant`, for one request: what it presents beside a grant made to it
    /// ([`PresentedMandate`](crate::PresentedMandate)), signed `mandate/possession` with its identity key for its own fleet.
    /// `request` is [`possession_request`](crate::possession_request)`(operation, resource, arguments_digest)`. `None`
    /// without a `tls` identity.
    #[cfg(feature = "tls")]
    pub fn prove_possession(&self, grant: &crate::mandate::Mandate, request: &[u8]) -> Option<crate::sig::Signature> {
        let tls = self.task_ctx.tls.get()?;
        crate::mandate::grant::prove_possession(grant, request, &crate::sig::SecretKey::ed25519(&tls.signing_key()), tls.fleet()).ok()
    }

    /// The id of the fleet this node is of, from its CA certificate; `None` without a `tls` identity (before `start()`, and
    /// on a node with no `[tls]`).
    #[cfg(feature = "tls")]
    pub fn fleet_id(&self) -> Option<crate::sig::FleetId> {
        self.task_ctx.tls.get().map(|tls| tls.fleet())
    }

    /// This node's Ed25519 identity **public** (verifying) key, or `None` without the `tls`
    /// identity. A fetcher verifies a self-signed document against this; trust is the caller's to
    /// decide (self-certified — no issuer authority).
    pub fn identity_public_key(&self) -> Option<[u8; 32]> {
        let tls = self.task_ctx.tls.get()?;
        Some(tls.signing_key().verifying_key().to_bytes())
    }

    /// The verifying keys this node **trusts for `node` now** (post-360 plan row Q,
    /// `docs/design/revocation-authority.md`): for a node with a certificate record, exactly its
    /// anchored keys it has not revoked; for any other node none, whatever an identity record says, so a node this one has
    /// just met has none until its certificate record is here and judged; plus this node's own current key when `node` is
    /// self. What a companion verifying a
    /// member's signature should read — never the raw `sys/identity/{node}` value, which any member can
    /// write.
    #[cfg(feature = "tls")]
    pub fn trusted_identity_keys(&self, node: &NodeId) -> Vec<[u8; 32]> {
        let mut keys = self.task_ctx.trusted_keys(node);
        if node == &self.node_id
            && let Some(t) = self.task_ctx.tls.get()
        {
            let cur = t.verifying_key_bytes();
            if !keys.contains(&cur) {
                keys.push(cur);
            }
        }
        keys
    }

    /// [`trusted_identity_keys`](Self::trusted_identity_keys) as the signing envelope's verifier takes them
    /// ([`sig::verify`](crate::sig::verify)), each read once and kept.
    #[cfg(feature = "tls")]
    pub fn trusted_public_keys(&self, node: &NodeId) -> Vec<crate::sig::PublicKey> {
        self.trusted_identity_keys(node).iter().filter_map(|raw| self.task_ctx.sig_keys.ed25519(raw)).collect()
    }

    /// **Carry a revocation made by the fleet's CA into the fleet**: `text` is the file `mycelium tls revoke` wrote
    /// ([`SignedCaRevocation::from_pem`](mycelium_core::tls::ca_revocation::SignedCaRevocation::from_pem)). Checked first, and
    /// refused when no CA this node trusts signed it. It needs no other authority, since it proves itself: any member can carry
    /// it, whichever node's key it ends. **Blocks the calling thread** until
    /// an identity fold has run: from async code, call it inside `tokio::task::spawn_blocking`.
    #[cfg(feature = "tls")]
    pub fn carry_ca_revocation(&self, text: &str) -> Result<mycelium_core::tls::ca_revocation::SignedCaRevocation, crate::error::GossipError> {
        ca_ended::carry(&self.task_ctx, text)
    }

    /// The keys that may have signed `node`'s **past**: those of [`trusted_identity_keys`](Self::trusted_identity_keys), and the
    /// ones it has since retired. Never one it called stolen. For a record kept as history, whose own date the reader looks
    /// at, never for something that takes effect now: whoever kept a copy of a retired key can still sign with it.
    #[cfg(feature = "tls")]
    pub fn past_identity_keys(&self, node: &NodeId) -> Vec<[u8; 32]> {
        let mut keys = self.trusted_identity_keys(node);
        for k in self.task_ctx.history_keys(node) {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
        keys
    }

    /// **A change of roots** (identity-and-lifecycle I2): this node changes **its own** trust to `roots` and presents
    /// the certificate in `node_record`, a record for its **current** key — the reload path PR 1 built, now run as one act under the
    /// identity's one owner (#796's review, must-address 8), with everything that judged a certificate under the old
    /// roots judged again:
    /// - the rustls configs and the chain checks are swapped and the roots generation bumped
    ///   ([`NodeTls::activate`](crate::tls::NodeTls::activate)); legacy stays closed (R1; every root is a 3.0 CA of this node's fleet);
    /// - the handshake anchors (`peer_anchor_keys`) are cleared — each was a verdict of the old roots (must-address 6);
    ///   one recorded by a handshake judged under the old roots after this is discarded at the sink;
    /// - each live mesh session re-judges its peer's certificate before its next frame, and closes if the new roots
    ///   refuse it (must-address 6: no verifier runs on an established session);
    /// - every node is re-folded: the kept anchors' certificates are re-judged, failing ones dropped, and a node left
    ///   with none trusts nothing (R4; must-address 7); the client marks with them (#768's M4);
    /// - when the certificate presented changed, it is published as this node's certificate record;
    /// - it returns once the kept certificates the re-fold took are journaled (under `[persistence]`).
    ///
    /// What decides **when** a node changes its roots — the successor-signed record, the phases under `succession/` —
    /// is I2's PR 2b; until it lands only tests call this. Refused, changing nothing, as
    /// [`NodeTls::reroot_material`](crate::tls::NodeTls::reroot_material) refuses.
    #[cfg(feature = "tls")]
    #[cfg_attr(not(test), allow(dead_code))] // `pub(crate)` until PR 2b's phases call it (#805's review F9)
    pub(crate) async fn change_roots(&self, node_record: Vec<u8>, roots: Vec<Vec<u8>>) -> Result<(), crate::error::GossipError> {
        let tls = self.task_ctx.tls.get().ok_or(crate::error::GossipError::InvalidField {
            field: "tls", reason: "a change of roots requires the tls identity (set GossipConfig::tls)".into(),
        })?;
        let _owner = self.task_ctx.identity_ledger.identity_owner.lock().await;
        let presented_before = tls.node_record();
        tls.activate(tls.reroot_material(node_record, roots)?)?;
        #[cfg(feature = "compliance")]
        {
            self.task_ctx.audit_history.note_sealed(&self.task_ctx);
            self.task_ctx.audit_history.wake.notify_one();
        }
        self.task_ctx.peer_anchor_keys.pin().clear();
        let presented = tls.node_record();
        if presented != presented_before {
            // Written and registered as one step against `republish_own` (2026-12-16): the path is the same key's, so a
            // republish between the write and the registration wrote the old certificate back over this one.
            let path = revocation::cert_record_key(&self.node_id, &tls.verifying_key_bytes());
            self.task_ctx.identity_ledger.publish_own(&self.task_ctx, path, presented);
        }
        // The re-fold completes, under the new roots, before this returns: a fold already running re-runs on its own,
        // and would otherwise finish after the caller went on. A fold that started after the ticket answers it, whichever
        // thread runs it (a waiter that accepted only its own fold livelocked against the identity watcher's).
        let ticket = revocation::fold_ticket(&self.task_ctx);
        while !revocation::refresh_answers(&self.task_ctx, ticket) {
            tokio::task::yield_now().await;
        }
        // The client marks too, by a client fold that started after the roots changed (#822's review, C).
        let ticket = client_cert::fold_ticket(&self.task_ctx);
        while !client_cert::refresh_answers(&self.task_ctx, ticket) {
            tokio::task::yield_now().await;
        }
        // R4: every certificate this node keeps after the re-fold is settled before this returns — journaled, or known not
        // to be (#805's review F2, N1): one whose append was already in flight is waited for too. What I2's PR 2b relies
        // on before it persists a Narrowed phase. A failed append leaves its certificate in memory, counted, and a later
        // fold retries it after its backoff.
        let ledger = &self.task_ctx.identity_ledger;
        let mut durable = ledger.anchors_durable_for(&ledger.kept_certs()).await;
        // The budget counts the anchors kept now (the maintainer's decision of 2026-11-17): when a kept certificate is
        // not journaled and the journal still holds records of anchors this change of roots (or an earlier one) dropped,
        // the journal is compacted, the fold offers the certificate again, and the wait is asked once more — so a
        // long-lived, often-rotated node's answer can be `true` again.
        if !durable && ledger.compact_anchor_journal().await > 0 {
            let ticket = revocation::fold_ticket(&self.task_ctx);
            while !revocation::refresh_answers(&self.task_ctx, ticket) {
                tokio::task::yield_now().await;
            }
            durable = ledger.anchors_durable_for(&ledger.kept_certs()).await;
        }
        if !durable {
            tracing::warn!("a change of roots: a kept anchor is not journaled (a failed append, an append of a dropped certificate still in flight while the budget is full, or more anchors kept at once than the budget); those anchors are kept in this process only");
        }
        Ok(())
    }

    /// Rotate this node's TLS / identity key **without cluster disruption**.
    ///
    /// 1. Generate a new key + CA-signed cert (reusing the cluster CA), persisted
    ///    to disk — but do not activate it yet.
    /// 2. Publish `sys/identity/{self}` = `new ‖ old` (the raw key history) so peers'
    ///    retained key sets accept both. **NOTE (2026-07-15):** this entry is currently
    ///    written UNSIGNED — a plain Layer-I KV value, not signed by the old key. The
    ///    original design intent was an old-key signature (so peers could authenticate the
    ///    rotation); it was never implemented, which is the identity-poisoning gap the audit
    ///    found (pass 3). Any admitted node can LWW-overwrite `sys/identity/{V}` to inject a
    ///    key. Byzantine-scope (CFT-not-BFT), tracked for a fix in
    ///    `docs/design/identity-authentication.md`.
    /// 3. Wait `propagation` for that to gossip.
    /// 4. Cut over: atomically swap the active key + cert ([`NodeTls::activate`](mycelium_core::tls::NodeTls::activate)).
    ///    New gossip signatures and new TLS handshakes use the new key (configs are
    ///    read per connection); existing connections keep their CA-trusted session —
    ///    no listener restart. The `new‖old` identity entry is retained so the prior
    ///    key survives one restart (historical-record verification).
    ///
    /// Requires `GossipConfig::tls`. Returns the new 32-byte verifying key.
    ///
    /// **The old key is retired at the cut-over** (`docs/design/revocation-authority.md`): this node writes a revocation of kind
    /// [`Retired`](RevocationKind::Retired), and at every node that has it the old key signs nothing more for this one: no
    /// write, vote, call or handshake. What it signed before stays this node's own. A write still in flight under it is refused
    /// where the record arrived first, and comes with the next state pull. Grants and mandates this node signed with the old
    /// key end with it. A role claim is made again under the new key.
    ///
    /// Retiring is not enough for a key somebody stole: see
    /// [`rotate_identity_on_compromise`](Self::rotate_identity_on_compromise).
    pub async fn rotate_identity(
        &self,
        propagation: std::time::Duration,
    ) -> Result<[u8; 32], crate::error::GossipError> {
        use crate::error::GossipError;
        let tls = self.task_ctx.tls.get().ok_or(GossipError::InvalidField {
            field: "tls", reason: "rotate_identity requires the tls identity (set GossipConfig::tls)".into(),
        })?;
        let tls_cfg = self.config.tls.as_ref().ok_or(GossipError::InvalidField {
            field: "tls", reason: "rotate_identity requires GossipConfig::tls".into(),
        })?;
        // I2 (#796's review, must-address 8): one owner over rotation and the change of roots. Held from building the
        // material to activating it, so the roots cannot change while the new key propagates: the activation below can
        // no longer be refused after the new key has been saved and published.
        let _owner = self.task_ctx.identity_ledger.identity_owner.lock().await;

        // 1. Generate the new material (persisted, not yet active).
        // Post-360 plan row Q: the new certificate is issued strictly after every one of this node's
        // own, so a clock stepped back cannot mint a successor that ranks below its predecessor.
        let floor = revocation::own_newest_issuance(&self.task_ctx);
        // I2 (#796's review, finding 2): over the roots this node trusts now, not the configuration file's.
        let material = tls.rotation_after(tls_cfg, &self.node_id, floor)?;
        let new_vk = material.verifying_key;

        // Post-360 plan row Q: the new key's certificate record, before anything else — the new key's
        // standing, issued after every earlier key's, so it may revoke them.
        {
            let path = revocation::cert_record_key(&self.node_id, &new_vk);
            self.task_ctx.identity_ledger.publish_own(&self.task_ctx, path, material.node_record.clone());
        }

        // 2. Publish new ‖ (every previously-published key) — the full rotation
        //    history, so historical signatures stay verifiable across any number
        //    of rotations. NOTE: written UNSIGNED (a plain KV value) — the intended
        //    old-key signature over this entry was never implemented; peers accept the
        //    new key purely because the KV entry is unauthenticated and accumulated. See
        //    docs/design/identity-authentication.md (audit 2026-07-15 pass 3).
        //
        //    Post-360 plan row S (#623's review, finding 1): the prior keys come from what this node can
        //    show it held — its current key, its certificate-anchored keys and its own verified sealed
        //    record (`revocation::own_history`, the source the start path uses) — never the raw
        //    `sys/identity/{self}` value, which any member can write. Read raw, a key a member planted
        //    there was re-signed here by the trusted prior key and laundered into the sealed record.
        let id_key = format!("sys/identity/{}", self.node_id);
        let existing = revocation::own_history(&self.task_ctx);
        let history = helpers::encode_identity_history(new_vk, &existing);
        let _ = self.kv().set(id_key, Bytes::from(history.clone()));
        // identity-auth Phase 2: sign the new history with the CURRENT (pre-cutover = prior)
        // key — cutover is step 4 below — so peers that already trust the prior key chain trust
        // to the new key and accept it; a poisoner (no prior-key proof) is rejected.
        if let Some(t) = self.task_ctx.tls.get() {
            let proof = helpers::sign_identity_proof(t, &history);
            let proof_key = format!("sys/identity-proof/{}", self.node_id);
            let _ = self.kv().set(proof_key, Bytes::from(proof.clone()));
            // Phase 3b: the sealed record carries the history too, and readers **prefer** it — so
            // a rotation that updated only the pair would leave every proof-requiring peer reading
            // the pre-rotation history and never learning the new key. Same bytes, one record.
            let sealed = helpers::encode_sealed_identity(&history, &proof);
            let sealed_key = format!("sys/identity-signed/{}", self.node_id);
            let _ = self.kv().set(sealed_key, Bytes::from(sealed));
        }

        // 3. Let it propagate.
        tokio::time::sleep(propagation).await;

        // 4. Cut over to the new key/cert.
        // Refused when the roots changed while the new key propagated: rebuild and rotate again.
        let (old_record, new_record) = (tls.node_record(), material.node_record.clone());
        tls.activate(material)?;
        // From here nothing is signed with the old key, and what was is stamped before the next tick of the clock: so the
        // old key retires as of now. Its line in the signed stamps goes first, so a crash between the two leaves the
        // next start what it needs to do the same.
        if let Some(stamps) = self.task_ctx.identity_ledger.signed_stamps.load_full() {
            stamps.rotated(&new_record);
        }
        revocation::retire(&self.task_ctx, tls, old_record, None);
        // The first record under the new key, on top of the old key's: what carries the older history over.
        #[cfg(feature = "compliance")]
        audit::link_under_current_key(&self.task_ctx);
        // What it sealed last, on disk now: a start under yet another key takes on nothing above it.
        #[cfg(feature = "compliance")]
        self.task_ctx.audit_history.note_sealed(&self.task_ctx);
        #[cfg(feature = "compliance")]
        self.task_ctx.audit_history.wake.notify_one();
        #[cfg(feature = "compliance")]
        if let Some(claim) = self.task_ctx.identity_ledger.role_claim.load_full() {
            // The claim this process made, never one read back: the record in the store is under the old key.
            let _ = self.advertise_roles(claim.0.iter().cloned(), claim.1);
        }

        // 5. Re-sign the same history with the NEW current key and republish the sealed record and the
        //    proof (#623's confirming check). Step 2's record, signed by the prior key, must reach peers
        //    first — it is what chains trust to the new key — but left as the standing record it is one
        //    this node cannot use itself: `revocation::own_history` (the next rotation) and
        //    `own_history_at_start` (the next start) accept the sealed record only when its signer is
        //    a key the node can show it holds, and on a legacy-certificate node the prior key is not
        //    one, so the original key fell out of the history. Peers that hold the new key (from step
        //    2's record) accept this one as a chained update of an unchanged history.
        if let Some(t) = self.task_ctx.tls.get() {
            let proof = helpers::sign_identity_proof(t, &history);
            let _ = self.kv().set(format!("sys/identity-proof/{}", self.node_id), Bytes::from(proof.clone()));
            let sealed = helpers::encode_sealed_identity(&history, &proof);
            let _ = self.kv().set(format!("sys/identity-signed/{}", self.node_id), Bytes::from(sealed));
        }
        Ok(new_vk)
    }
}

/// RBAC — signed node-role advertisement + verified read (WS1; `compliance` feature).
#[cfg(feature = "compliance")]
impl GossipAgent {
    /// Advertise this node's roles + data-classification clearance as a signed
    /// claim at `sys/role/{node}`. Requires the `tls` identity (roles are
    /// Ed25519-signed); returns [`GossipError::InvalidField`](crate::GossipError::InvalidField) if `GossipConfig::tls`
    /// was not set.
    ///
    /// One-shot write — the signed claim persists and anti-entropy-syncs like any
    /// KV entry; re-call to update. (Periodic re-advertisement / evaporation is a
    /// later refinement.)
    pub fn advertise_roles(
        &self,
        roles: impl IntoIterator<Item = Arc<str>>,
        clearance: u8,
    ) -> Result<(), crate::error::GossipError> {
        let tls = self.task_ctx.tls.get().ok_or(crate::error::GossipError::InvalidField {
            field:  "tls",
            reason: "role advertisement requires the tls identity (set GossipConfig::tls)".into(),
        })?;
        let roles: Vec<Arc<str>> = roles.into_iter().collect();
        self.task_ctx.identity_ledger.role_claim.store(Some(Arc::new((roles.clone(), clearance))));
        let issued_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let claim  = rbac::RoleClaim::new(self.node_id.clone(), roles, clearance, issued_at_ms);
        let signed = rbac::SignedRoleClaim::sign(claim, &tls.signing_key());
        // Local + WAL write is guaranteed; a `false` here only means this gossip
        // tick's channel was full — the entry still anti-entropy-syncs and a
        // re-advertise retries, so a dropped dispatch is not an error.
        let _ = self.kv().set(rbac::role_key(&self.node_id), signed.encode());
        Ok(())
    }

    /// Read and **verify** `node`'s role claim. Returns the claim only if its
    /// signature checks out against **any** verifying key known for `node` (the
    /// WS5 retained set, plus this node's own current key when `node` is self), so
    /// a claim signed before a key rotation still verifies. A forged or
    /// mis-attributed `sys/role/` write reads back as `None`.
    pub fn roles_of(&self, node: &NodeId) -> Option<rbac::RoleClaim> {
        let bytes = self.kv().get(&rbac::role_key(node))?;
        helpers::known_verifying_keys(&self.task_ctx, node)
            .iter()
            .find_map(|vk| rbac::verified_roles(&bytes, node, vk))
    }

    /// **Call one of this node's earlier keys stolen**, as of `stolen_since_ms` (wall clock, ms since 1970): the last moment it
    /// was certainly safe. A replaced key is [retired](RevocationKind::Retired) already and signs nothing more; this says that
    /// somebody else may have used it, so its history no longer verifies either.
    ///
    /// **There is no default for the time**, because both mistakes cost something. Given too late, what a thief signed between
    /// the theft and that time counts as this node's own, and nothing can show it. Given too early, honest records of this
    /// node after that time lose their standing. So when in doubt give an early one; an earlier time can be given later, and a
    /// later one changes nothing.
    ///
    /// Writes a record signed by the node's current key pair to `sys/revocation/{self}/{revoked}/{current}/stolen`, which
    /// carries both keys' certificates and counts at every node that reads it, also after those certificates end. Refuses the
    /// key this node signs with (replace it first), a key that is not one of its earlier ones, and a time to come. Returns the
    /// time that holds.
    ///
    /// **Blocks the calling thread** until an identity fold that started after the revocation was written has run —
    /// on any thread, for as long as one already running takes. From async code, call it inside
    /// `tokio::task::spawn_blocking`, as [`rotate_identity_on_compromise`](Self::rotate_identity_on_compromise) and the
    /// gateway's `POST /gateway/identity/revoke` do (SF-F1).
    pub fn revoke_identity_key(&self, revoked_key: [u8; 32], stolen_since_ms: u64) -> Result<u64, crate::error::GossipError> {
        revocation::revoke_key(&self.task_ctx, revoked_key, stolen_since_ms, None)
    }

    /// Replace this node's key **and call the old one stolen** as of `stolen_since_ms`, the last moment it was certainly safe
    /// (see [`revoke_identity_key`](Self::revoke_identity_key) for what a wrong time costs). A time to come is refused before
    /// anything changes.
    ///
    /// It relies on the new key's certificate, which this node makes with the fleet CA's key beside it, and does **not**
    /// protect against a holder of that key. Where the CA's key is off the node this call cannot run: the operator issues a
    /// new key (`mycelium tls issue`), the node restarts under it and retires the old one, and then
    /// [`revoke_identity_key`](Self::revoke_identity_key) says when it was stolen (`docs/operations/cert-rotation.md`).
    /// Returns the new verifying key.
    #[cfg(feature = "compliance")]
    pub async fn rotate_identity_on_compromise(
        &self,
        propagation: std::time::Duration,
        stolen_since_ms: u64,
    ) -> Result<[u8; 32], crate::error::GossipError> {
        let old_vk = self
            .task_ctx
            .tls
            .get()
            .ok_or(crate::error::GossipError::InvalidField {
                field:  "tls",
                reason: "rotate_identity_on_compromise requires the tls identity".into(),
            })?
            .verifying_key_bytes();
        revocation::refuse_time_to_come(stolen_since_ms)?;
        let new_vk = self.rotate_identity(propagation).await?;
        // Off the executor (SF-F1): the revocation waits on this thread for a fold to run.
        let ctx = Arc::clone(&self.task_ctx);
        match tokio::task::spawn_blocking(move || revocation::revoke_key(&ctx, old_vk, stolen_since_ms, None)).await {
            Ok(revoked) => revoked?,
            // Not a field the caller gave (SF-F1 review): the revocation's thread panicked or was cancelled — the
            // panic carries on here, and a cancellation (the runtime shutting down) is said as one.
            Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
            Err(_) => return Err(crate::error::GossipError::Shutdown),
        };
        Ok(new_vk)
    }

    /// This node's **revocation-log head** (WS-D / D3): `(merkle_root_hex, count)` over its validated
    /// revocations — the same root `/gateway/transparency` serves. Surfacing it in the federation
    /// edge (e.g. the `mycelium-agentfacts` AgentFacts `certification`) lets a NANDA-quilt fetcher
    /// see "is this domain's key set current?" and check inclusion proofs against it — no new trust
    /// authority. `None` if there are no revocations yet.
    pub fn revocation_head(&self) -> Option<(String, usize)> {
        let (root, count) = transparency::revocation_head(&self.task_ctx, &self.task_ctx.node_id);
        (count > 0).then(|| {
            let hex: String = root.iter().map(|b| format!("{b:02x}")).collect();
            (hex, count)
        })
    }

    /// Set the **gossip-level capability-authorization policy** for `ns/name` (WS-D / M6 · D4): an
    /// any-of list of roles an advertiser must hold (a *signature-verified* `sys/role/` claim) for
    /// resolvers to admit it. Writes `sys/capauthz/{ns}/{name}`; every node then **routes around**
    /// unauthorized advertisers of `ns/name` at every resolver door — `resolve`, the gateway's lookups,
    /// `/a2a` and its card, wiring and wired dispatch, demand, the watches, governed-group eligibility
    /// and the coverage-gap detector — and counts each rejection a caller-facing read makes on `/stats`
    /// (`cap_authz_violations`) — **beyond `resolve` only for a policy signed by a configured capauthz
    /// authority** (ER35 PR B, [`with_capauthz_authorities`](Self::with_capauthz_authorities)). This
    /// writes a signed record only where an authority is this node's own member issuer; otherwise an
    /// unsigned one, which applies at `resolve` only, as before. An operator holding an authority's
    /// key uses [`set_capability_authz_signed`](Self::set_capability_authz_signed). An empty `roles` opens the capability again. Enforce-at-resolve,
    /// detect-at-write — never a Layer I write guard. Returns whether the write was queued.
    pub fn set_capability_authz(&self, ns: &str, name: &str, roles: Vec<String>) -> bool {
        capauthz::set_policy(&self.task_ctx, ns, name, roles)
    }

    /// **Take capability-authorization policies from these authorities** (ER35 PR B), verified through `external`
    /// (their configured keys) — the shape of [`with_membership_authorities`](Self::with_membership_authorities). Only
    /// a policy signed by one of them reaches the doors beyond `resolve` (wiring, wired dispatch, demand, the gateway's
    /// lookups, `/a2a`, sharding, the requirement paths, the watches, governed-group eligibility, the coverage-gap
    /// detector); with none set, every policy applies at `resolve` / `resolve_for_caller` only. Set once.
    pub fn with_capauthz_authorities(
        &self,
        authorities: impl IntoIterator<Item = crate::knowledge::IssuerId>,
        external: impl Into<crate::knowledge::issuer::SharedExternalIssuers>,
    ) {
        let auth = Arc::new(crate::capability::CapAuthzAuthorities::new(authorities, external));
        if self.task_ctx.capauthz_authorities.set(auth).is_err() {
            tracing::warn!("with_capauthz_authorities: already configured; ignoring");
        }
    }

    /// Set the policy for `ns/name` **signed as `issuer`** with `key` — the path for an operator holding a configured
    /// capauthz authority's key (ER35 PR B). Nodes that list `issuer` among their capauthz authorities, with `key`'s
    /// public half configured for it, apply it at every resolver door. Returns whether the write was queued.
    pub fn set_capability_authz_signed(
        &self,
        ns: &str,
        name: &str,
        roles: Vec<String>,
        issuer: crate::knowledge::IssuerId,
        key: &ed25519_dalek::SigningKey,
    ) -> bool {
        let body = capauthz::CapAuthzPolicyBody {
            ns: ns.to_string(), name: name.to_string(), required_roles: roles, issuer,
            issued_at_ms: mycelium_core::sim_seam::wall_now_ms(),
        };
        let sig = crate::tls::sign_bytes(key, &body.canonical_bytes()).to_vec();
        self.kv().set(capauthz::capauthz_key(ns, name), capauthz::signed_record(body, sig))
    }

    /// Set the capability-authorization policy for `ns/name` **through consensus** (WS-D / M6 · D6),
    /// so the cluster *agrees* the policy rather than accepting a unilateral LWW write — a single
    /// rogue or buggy operator cannot impose a cluster-wide authz policy alone. Proposes the policy
    /// on the consensus slot `capauthz/{ns}/{name}`; on commit, the agreed value is applied to
    /// `sys/capauthz/{ns}/{name}` (the key resolvers read, unchanged from D4) so enforcement stays
    /// at each resolver — **consensus carries the policy, it is not an admission coordinator**.
    ///
    /// Requires `start_consensus_listener` on every voter (multi-node quorum). Returns the
    /// [`ConsensusResult`](crate::ConsensusResult); the policy is applied only on `Committed`, and that only when this
    /// node counted the votes: a decision record carries none, so one that says this policy was decided is not enough to
    /// put it in force. A policy decided after its proposer was told `Timeout` is therefore `AlreadyDecided` when this is
    /// called again, and **not applied** (#1127).
    #[cfg(feature = "consensus")]
    pub async fn set_capability_authz_via_consensus(
        &self,
        ns: &str,
        name: &str,
        roles: Vec<String>,
        config: crate::consensus::ConsensusConfig,
    ) -> crate::consensus::ConsensusResult {
        let policy = capauthz::CapAuthzPolicy { required_roles: roles.clone() }.encode();
        let slot = format!("capauthz/{ns}/{name}");
        // A cluster-wide authorisation policy is an exclusive outcome (P2): marked safety-sensitive and decided
        // where the fleet decides those.
        let config = crate::consensus::ConsensusConfig { counted_here: true, ..config };
        let result = self.consensus().exclusive_propose(&slot, policy.clone(), config).await;
        if matches!(result, crate::consensus::ConsensusResult::Committed { .. }) {
            // Apply the agreed policy to the key resolvers enforce on (D4), signed by this node (ER35 PR B): a signed
            // policy reaches every resolver door, an unsigned one `resolve` only. Idempotent under LWW.
            let _ = self.kv().set(capauthz::capauthz_key(ns, name), capauthz::policy_record(&self.task_ctx, ns, name, roles));
        }
        result
    }

    /// Provider-side authorization check: may the (verified) `sender` invoke a
    /// capability whose `authorized_callers` allowlist is `allow`? Empty `allow`
    /// ⇒ unrestricted; otherwise admits if `sender`'s NodeId is listed or it holds
    /// a listed role (verified via [`roles_of`](Self::roles_of)).
    ///
    /// **Identity-bound:** under the `tls` identity, an incoming RPC/invoke frame's
    /// sender is signature-verified at the connection layer, so `request.sender()`
    /// is a trustworthy input. Call this in a provider's `rpc_rx` serve loop before
    /// honoring an invocation — `authorized_callers` is only *enforced* where the
    /// provider serves, never at the caller's resolve (which the caller controls).
    pub fn caller_authorized(&self, sender: &NodeId, allow: &[Arc<str>]) -> bool {
        if allow.is_empty() {
            return true;
        }
        let roles = self.roles_of(sender).map(|c| c.roles).unwrap_or_default();
        rbac::caller_admitted(allow, sender, &roles)
    }

    /// Seal one event into this node's tamper-evident audit chain (WS2) and write
    /// it to `sys/audit/{self}/{seq}`. Returns the record's content hash — the
    /// stable, citable identifier of the sealed event — or that it is [waiting](AuditSealed::Waiting): a node without
    /// `[persistence]` that has just started fetches its log from its peers first, for ten seconds at most.
    ///
    /// Returns [`GossipError::InvalidField`](crate::GossipError::InvalidField) when the store did not keep the record —
    /// the live-entry cap (`max_store_entries`), an oversized `detail`, or a newer value
    /// at its key (#989): nothing is then in the chain at that slot.
    ///
    /// Requires the `tls` identity (records are Ed25519-signed); a node without
    /// `GossipConfig::tls` returns [`GossipError::InvalidField`](crate::GossipError::InvalidField). The chain head is
    /// advanced under a short lock that is released **before** the KV write, so no
    /// two lock-order-table locks are ever held together (the write itself takes
    /// the leaf index-stripe lock inside `apply_and_notify`).
    ///
    /// Detection-not-prevention: the record is a normal signed KV entry that
    /// gossips to the cluster; tampering is caught by [`verify_chain`](crate::verify_chain),
    /// never blocked at the store.
    pub fn audit(
        &self,
        action: audit::AuditAction,
        principal: impl Into<String>,
        target: impl Into<String>,
        outcome: audit::AuditOutcome,
        detail: Option<String>,
    ) -> Result<AuditSealed, crate::error::GossipError> {
        audit::seal_and_write(&self.task_ctx, action, principal, target, outcome, detail)
    }

    /// Read `node`'s audit stream from KV, decoded and ordered by sequence. This
    /// is the content-hash slice primitive the M16 consumer builds on: filter the
    /// returned records and cite each `record.content_hash()`. **What is in the store, unjudged:** which of them count, and on what
    /// basis, is [`audit_history`](Self::audit_history)'s answer.
    pub fn audit_stream(&self, node: &NodeId) -> Vec<audit::SignedAuditRecord> {
        audit::read_stream(&self.task_ctx, node)
    }

    /// `node`'s audit stream, each record **with its standing**: whether it counts, and on what basis
    /// ([`AuditStanding`]). A record under a key that has ended counts for as much as what is linked on top of it, or as this node saw of
    /// it before.
    pub fn audit_history(&self, node: &NodeId) -> Vec<JudgedRecord> {
        audit::judged_stream(&self.task_ctx, node).records
    }

    /// **Say in this node's own log that a second history of it was its own too**, and why: the two processes, the restored backup, the restart without
    /// `[persistence]`. `branches` are points of that history, each a seq and content hash, as `GET /gateway/audit` of a reader that sees the conflict lists
    /// them. That ends the conflict at every reader that remembers one of them or an earlier one of the same history. The record stays, and readers show it.
    pub fn explain_audit_branch(&self, branches: &[(u64, [u8; 32])], reason: &str, asked_by: &str) -> Result<AuditSealed, crate::error::GossipError> {
        audit_start::explain(&self.task_ctx, branches, reason, asked_by)
    }

    /// The second histories `node` has explained in its log.
    pub fn explained_audit_branches(&self, node: &NodeId) -> Vec<ExplainedBranch> {
        audit::judged_stream(&self.task_ctx, node).explained
    }

    /// Verify `node`'s full audit stream. `Ok` means it is intact from genesis, or from a checkpoint, and every record stands; the
    /// [`AuditTally`] says on what basis how many do, **and is part of the answer**: a stream resting on the node's own word after a theft is
    /// not one under its current key. An [`AuditVerifyError`](crate::AuditVerifyError) names the first violation, or `UnknownSigner` if
    /// no key of `node` is known.
    pub fn audit_verify(&self, node: &NodeId) -> Result<audit::AuditTally, audit::AuditVerifyError> {
        audit::verify_stream(&self.task_ctx, node)
    }

    /// `node`'s audit stream **segment by segment** (post-360 plan row Q): the records that verify as
    /// one hash-linked chain from its anchor — the verified prefix, and the tail sealed after records
    /// that do not verify, linked to the prefix by hash — and the records that do not (kept, never
    /// sealed over). Where [`audit_verify`](Self::audit_verify) says only *whether* every record
    /// verifies, this says which do, so one planted record does not leave the rest unverifiable.
    pub fn audit_segments(&self, node: &NodeId) -> audit::AuditSegments {
        audit::segments(&self.task_ctx, node)
    }

    /// Seal a signed **audit checkpoint** at the current chain boundary (SOC 2 WS-D): a trusted
    /// mid-chain statement that lets already-exported records be pruned while the remaining
    /// stream still verifies. Returns `(checkpoint_seq, prev_hash)`. Requires `tls`. Typical
    /// retention flow: export `[0..checkpoint_seq)` via an [`AuditSink`], `audit_checkpoint()`,
    /// then [`audit_prune_to_checkpoint`](Self::audit_prune_to_checkpoint).
    #[cfg(feature = "compliance")]
    pub fn audit_checkpoint(&self) -> Result<(u64, [u8; 32]), crate::error::GossipError> {
        audit::create_checkpoint(&self.task_ctx)
    }

    /// Prune this node's own audit records below the newest checkpoint **it made itself** under its current key and remembers
    /// (SOC 2 WS-D). Export them first — pruning is irreversible locally. Returns the number
    /// pruned; `0` if it remembers none: after a new key, or without `[persistence]` after a restart, make a checkpoint first.
    /// Verification of the pruned stream then resumes from the checkpoint.
    #[cfg(feature = "compliance")]
    pub fn audit_prune_to_checkpoint(&self) -> usize {
        audit::prune_to_checkpoint(&self.task_ctx, &self.node_id)
    }

    /// Distinct node ids that have an audit stream in the local KV view
    /// (parsed from `sys/audit/{node}/…` keys).
    pub fn audit_stream_nodes(&self) -> Vec<NodeId> {
        audit::stream_nodes(&self.task_ctx)
    }
}

/// Sends the shutdown signal on drop — best-effort only. Does not wait for
/// background tasks to exit. Call [`shutdown`](GossipAgent::shutdown) or
/// [`shutdown_with_timeout`](GossipAgent::shutdown_with_timeout) before
/// dropping for a clean drain.
impl Drop for GossipAgent {
    fn drop(&mut self) {
        self.task_ctx.gossip_txs.mark_stopping();
        let _ = self.shutdown_tx.send(true);
    }
}

impl std::fmt::Debug for GossipAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GossipAgent")
            .field("node_id", &self.node_id)
            .field("state", &self.state.load(Ordering::Relaxed))
            .field("peers", &self.peers.len())
            .field("store_entries", &self.kv_state.store.len())
            .finish_non_exhaustive()
    }
}

#[cfg(all(test, feature = "compliance"))]
mod rbac_agent_tests {
    use super::*;
    use crate::config::GossipConfig;

    #[test]
    fn advertise_roles_requires_tls_identity() {
        let node = NodeId::new("127.0.0.1", 7400).unwrap();
        let agent = GossipAgent::new(node.clone(), GossipConfig::default());
        // No tls configured → cannot sign → typed error, never a panic.
        let err = agent.advertise_roles(["admin".into()], 3).unwrap_err();
        assert!(matches!(err, crate::error::GossipError::InvalidField { field: "tls", .. }));
        // Nothing written, so nothing verifies back.
        assert!(agent.roles_of(&node).is_none());
    }

    #[test]
    fn caller_authorized_open_nodeid_and_roleless() {
        let node = NodeId::new("127.0.0.1", 7401).unwrap();
        let agent = GossipAgent::new(node, GossipConfig::default());
        let caller = NodeId::new("10.0.0.5", 8000).unwrap();
        let caller_str: Arc<str> = caller.to_string().into();
        // Empty allowlist → open.
        assert!(agent.caller_authorized(&caller, &[]));
        // Caller has no advertised/verified roles → role entries do not admit.
        assert!(!agent.caller_authorized(&caller, &["orchestrator".into()]));
        // Explicit NodeId entry admits.
        assert!(agent.caller_authorized(&caller, &[caller_str]));
    }
}

/// This node's fleet, for whom a mandate or a checkpoint has to have been signed to count here. `None` without `[tls]`.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn fleet_of(ctx: &TaskCtx) -> Option<mycelium_core::sig::FleetId> {
    ctx.tls.get().map(|tls| tls.fleet())
}

/// The member-key view the gateway's execution authority verifies member-path principals against:
/// the live identity view under `compliance`, and none without it (configured-external only).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn gateway_member_keys(
    ctx: &TaskCtx,
) -> std::collections::HashMap<crate::node_id::NodeId, crate::knowledge::issuer::MemberKeys> {
    #[cfg(feature = "compliance")]
    {
        knowledge_keys::live_member_keys_of(ctx)
    }
    #[cfg(not(feature = "compliance"))]
    {
        let _ = ctx;
        std::collections::HashMap::new()
    }
}


/// A task context over an empty store, unstarted — for unit tests of the readers that take one (`demand_snapshot`,
/// the gateway's lookups) where a bare `KvState` once sufficed.
#[cfg(test)]
pub(crate) fn bare_task_ctx_for_tests() -> Arc<TaskCtx> {
    let agent = GossipAgent::new(crate::node_id::NodeId::new("127.0.0.1", 0).expect("loopback"), crate::GossipConfig::default());
    Arc::clone(&agent.task_ctx)
}

#[cfg(test)]
impl GossipAgent {
    /// The task context, for crate tests outside `agent` (`resource_bounds_tests`).
    pub(crate) fn task_ctx_for_tests(&self) -> &Arc<TaskCtx> { &self.task_ctx }

    /// The store, for crate tests that need tombstones (`kv().get` hides them).
    pub(crate) fn kv_state_for_tests(&self) -> &Arc<KvState> { &self.kv_state }
}
