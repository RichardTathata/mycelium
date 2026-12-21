//! A3 — `POST /gateway/artifacts/publish`: a named, checked door into the gossiped catalogue
//! (`docs/plans/design-time-tooling.md` §10, D10).
//!
//! The body is an **already-signed** catalogue line — the hex of [`InstallableEntry::encode`],
//! which is exactly one line of a library manifest — so the publisher's key never reaches a
//! gateway; the route verifies provenance against the node's trusted publishers and writes the
//! line with [`publish_installable`](crate::publish_installable). The bytes are not uploaded here: they live at the library
//! the librarians mirror. Refusals are by name and the plan's exit gate says **403**, not 422:
//! an unsigned or untrusted entry is a *permission* failure, not a shape failure.
//!
//! Two things this route is honest about. First, it is *a* door, not *the* door: the raw KV routes
//! refuse `installable/` since 2.27.0, but a peer can still write it through Layer I, so the defence
//! that holds in every case is the provisioner's own `require_provenance`. Second, a librarian
//! tombstones every catalogue entry under its publisher key that its manifest does not carry —
//! so an entry published here under a librarian-managed key would be deleted at the next sync,
//! and the route refuses that by name (**409**) rather than letting it vanish.
//!
//! Mounted with `agent.with_http_routes(artifact_router_with_bindings(..))` **before** `start()`; the stem
//! binary does this from `[hosts].trusted_publishers` and `[hosts].publisher_namespaces` when built with `gateway`. The scope family
//! (`artifact:publish`) is enforced by the node's auth layer, which is the `compliance` feature of
//! `mycelium`: a node built without it checks the bearer and nothing narrower, for this route as
//! for every other — the provenance checks below hold either way.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use mycelium::GossipAgent;
use serde::Deserialize;
use serde_json::{json, Value};

use mycelium::{LocalApplication, OperationId};

use crate::catalog::{hex_line, InstallableEntry, PublisherBindings, PublisherStanding};
use crate::tools::kind_name;

/// The route's state: whose entries it admits, and which key a local librarian owns.
pub struct ArtifactGateway {
    agent:               Arc<GossipAgent>,
    trusted:             Vec<[u8; 32]>,
    bindings:            PublisherBindings,
    librarian_publisher: Option<[u8; 32]>,
}

/// The router carrying `POST /gateway/artifacts/publish` (scope family `artifact:publish`).
/// `trusted` is the node's trusted publisher list (`[hosts].trusted_publishers`); an empty list
/// refuses every entry, so nothing passes by default. `librarian_publisher` is the key a
/// librarian on this node manages, if any — entries under it are refused (409).
///
/// It reads no publisher binding. **From 2.45.0 a trusted key no binding names is refused** (#1060,
/// `deprecations.md` §243), so with no binding every signed line is refused 403 `namespace_not_bound`: it is
/// deprecated for [`artifact_router_with_bindings`], which the stem binary mounts.
#[deprecated(
    since = "2.45.0",
    note = "it reads no publisher binding, and a trusted key no binding names is refused from 2.45.0 (deprecations.md §243), so it refuses every line: mount `artifact_router_with_bindings(agent, trusted, bindings, librarian_publisher)` with the operator's `PublisherBindings`"
)]
pub fn artifact_router(agent: Arc<GossipAgent>, trusted: Vec<[u8; 32]>, librarian_publisher: Option<[u8; 32]>) -> Router {
    artifact_router_with_bindings(agent, trusted, PublisherBindings::default(), librarian_publisher)
}

/// [`artifact_router`], reading the node's publisher bindings (SR5, `[hosts].publisher_namespaces`): a line whose
/// verified signer is bound, but not to the line's namespace or name — or (#1060, `deprecations.md` §243) bound
/// nowhere — is refused **403**, `namespace_not_bound`: the line the node's provisioner would refuse at both passes is
/// not written to the catalogue through this door. Counted `mycelium_artifact_namespace_not_bound_total{pass="publish"}`,
/// and an unbound key's also `mycelium_artifact_publisher_unbound_total{at="publish"}`.
pub fn artifact_router_with_bindings(
    agent: Arc<GossipAgent>,
    trusted: Vec<[u8; 32]>,
    bindings: PublisherBindings,
    librarian_publisher: Option<[u8; 32]>,
) -> Router {
    let state = Arc::new(ArtifactGateway { agent, trusted, bindings, librarian_publisher });
    Router::new().route("/gateway/artifacts/publish", post(gw_publish)).with_state(state)
}

#[derive(Deserialize)]
struct PublishBody {
    /// One manifest line: lowercase hex of `InstallableEntry::encode()`.
    entry_hex: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn refuse(status: StatusCode, error: &str, detail: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": error, "detail": detail.into() })))
}

async fn gw_publish(State(gw): State<Arc<ArtifactGateway>>, Json(body): Json<PublishBody>) -> (StatusCode, Json<Value>) {
    let Some(bytes) = hex_line(&body.entry_hex) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed entry", "entry_hex is not hex");
    };
    let Some(entry) = InstallableEntry::decode(&bytes) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed entry", "entry_hex does not decode as a catalogue line (unknown format version or kind, or a truncated line)");
    };
    if gw.trusted.is_empty() {
        return refuse(StatusCode::FORBIDDEN, "no trusted publishers configured", "this node's [hosts].trusted_publishers is empty, so no entry can be vouched for here");
    }
    if entry.signer.len() != 32 || entry.signature.len() != 64 {
        return refuse(StatusCode::FORBIDDEN, "unsigned entry", "the catalogue takes only entries a publisher signed");
    }
    let signer: [u8; 32] = entry.signer.as_slice().try_into().expect("checked");
    if !gw.trusted.contains(&signer) {
        return refuse(StatusCode::FORBIDDEN, "untrusted publisher", format!("ed25519:{} is not in this node's trusted publishers", hex(&signer)));
    }
    if !entry.verify_provenance(&gw.trusted) {
        return refuse(StatusCode::FORBIDDEN, "provenance does not verify", "the signature does not cover this entry as presented — altered after signing, or forged");
    }
    // SR9, ordered as the provisioner orders it (#1060 review round 1, L4): a line in a substrate namespace, or naming a
    // plumbing mark, is refused for every publisher, so that refusal is the one named, ahead of the binding.
    if mycelium::capability::is_reserved_for_the_substrate(&entry.provides.namespace, &entry.provides.name) {
        return refuse(
            StatusCode::FORBIDDEN,
            "reserved_namespace",
            format!(
                "{}/{} is a substrate namespace or a plumbing mark, which no publisher may provide (deprecations.md §235)",
                entry.provides.namespace, entry.provides.name
            ),
        );
    }
    // SR5: the signer is the key now. Bound to other namespaces, or (#1060) bound nowhere: the node's provisioner
    // refuses the line at both passes, so it is refused here by the same name.
    match gw.bindings.standing(&gw.trusted, &entry) {
        PublisherStanding::NotBound => {
            metrics::counter!("mycelium_artifact_namespace_not_bound_total", "pass" => "publish").increment(1);
            let bound: Vec<String> = gw.bindings.patterns(&signer).unwrap_or_default().iter().map(ToString::to_string).collect();
            return refuse(
                StatusCode::FORBIDDEN,
                "namespace_not_bound",
                format!(
                    "ed25519:{} is bound on this node to {} ([hosts].publisher_namespaces), not to {}/{}",
                    hex(&signer),
                    bound.join(", "),
                    entry.provides.namespace,
                    entry.provides.name
                ),
            );
        }
        PublisherStanding::Unbound => {
            metrics::counter!("mycelium_artifact_namespace_not_bound_total", "pass" => "publish").increment(1);
            metrics::counter!("mycelium_artifact_publisher_unbound_total", "at" => "publish").increment(1);
            return refuse(
                StatusCode::FORBIDDEN,
                "namespace_not_bound",
                format!(
                    "ed25519:{} has no binding on this node ([hosts].publisher_namespaces), so it may provide no namespace here, \
                     not {}/{} (deprecations.md §243)",
                    hex(&signer),
                    entry.provides.namespace,
                    entry.provides.name
                ),
            );
        }
        _ => {}
    }
    if gw.librarian_publisher == Some(signer) {
        return refuse(
            StatusCode::CONFLICT,
            "librarian-managed signer",
            format!("ed25519:{} is a librarian's key on this node; its manifest is the truth for that key and would tombstone this line at the next sync — publish to the library instead", hex(&signer)),
        );
    }
    // ER12 (R15-01): the receipt path the core KV route uses (`src/agent/http/kv.rs`), so the answer
    // names the rung the write reached and nothing above it. `kv.set`'s `false` was read as *not
    // written*, but it also means *applied here, gossip hand-off refused* — anti-entropy carries that.
    let kv = gw.agent.kv();
    let op = OperationId::generate(gw.agent.node_id());
    let receipt = match kv.set_with_receipt(&op, entry.kv_key(), entry.encode()).await {
        Ok(r) => r,
        // ER43: the node's store at its live-entry cap is answered by name — nothing was applied, appended or gossiped.
        Err(e @ mycelium::ReceiptError::StoreFull { .. }) => return refuse(StatusCode::INSUFFICIENT_STORAGE, "store_full", e.to_string()),
        Err(e) => return refuse(StatusCode::SERVICE_UNAVAILABLE, "not written", format!("the KV write was refused before anything was applied: {e}")),
    };
    match receipt.application {
        a if a.is_current() => {}
        // Not lost and not failed (the receipts ADR): a newer value holds the key. A 503 would invite a retry, and a retry
        // mints a fresh stamp that overwrites the newer value — so this is a conflict, by name (ER12, review round 1).
        LocalApplication::Superseded => {
            return refuse(StatusCode::CONFLICT, "superseded", "a newer value already holds this key, and last-writer-wins kept it; read it before publishing again")
        }
        // Since ER43 the receipt path answers the cap's refusal as `StoreFull` above; kept for a core that answers it here.
        LocalApplication::Refused => {
            return refuse(StatusCode::INSUFFICIENT_STORAGE, "store_full", "refused: the node's store is at its live-entry cap (max_store_entries)")
        }
        other => return refuse(StatusCode::SERVICE_UNAVAILABLE, "not written", format!("{other:?}")),
    }
    let mut answer = json!({
        "key": entry.kv_key(),
        "artifact": entry.artifact.to_hex(),
        "signer": format!("ed25519:{}", hex(&signer)),
        "kind": kind_name(entry.kind),
        "provides": { "ns": entry.provides.namespace.as_ref(), "name": entry.provides.name.as_ref() },
        "operation_id": receipt.operation_id.to_string(),
        "application": if receipt.application == LocalApplication::Applied { "applied" } else { "already_current" },
        "local_durability": receipt.local_durability.tag(),
        "queued_for_gossip": receipt.queued_for_gossip,
    });
    if let Some(reason) = receipt.local_durability.failure_reason() {
        answer["local_durability_error"] = json!(reason);
    }
    (StatusCode::OK, Json(answer))
}

/// SR5's route check, for the provisioner's test that reads all three doors: publish `entry` through a route holding
/// these lists, and the answer.
#[cfg(test)]
pub(crate) async fn publish_for_test(
    agent: &Arc<GossipAgent>,
    trusted: Vec<[u8; 32]>,
    bindings: PublisherBindings,
    entry: &InstallableEntry,
) -> (StatusCode, Value) {
    let gw = Arc::new(ArtifactGateway { agent: Arc::clone(agent), trusted, bindings, librarian_publisher: None });
    let (status, Json(body)) = gw_publish(State(gw), Json(PublishBody { entry_hex: hex(&entry.encode()) })).await;
    (status, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact::ArtifactId;
    use ed25519_dalek::SigningKey;
    use mycelium::{Capability, GossipConfig, NodeId};

    /// #1060: a key the route admits is bound (a trusted key bound nowhere is refused, §243); these tests publish under
    /// `route`.
    fn bound_to_route(key: [u8; 32]) -> PublisherBindings {
        let mut b = PublisherBindings::new();
        b.bind(key, vec![mycelium::capability::NamespacePattern::parse("route").expect("a pattern")]).expect("bound once");
        b
    }

    /// ER12 (R15-01): **the publish answer names the rung the write reached.** A node whose gossip
    /// shards have stopped (started, then shut down): every write is applied to the store and its
    /// gossip hand-off refused, on every feature set and shard count. Seen failing first: the old route
    /// answered `503 not written` for a line the KV held, and named no rung. The answer is now the
    /// receipt's local rungs, as the core KV route's, with `queued_for_gossip: false`.
    ///
    /// (The first plant — a one-slot queue on a node never started — was not deterministic: whether a
    /// write found its shard full depended on the shard count, which differs by feature set, and a full
    /// shard holds the receipt path's awaited send for good. A stopped shard refuses at once.)
    #[tokio::test]
    async fn an_applied_line_is_answered_with_its_receipt_not_as_unwritten() {
        let key = SigningKey::from_bytes(&[61u8; 32]);
        let trusted = key.verifying_key().to_bytes();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = mycelium::test_util::alloc_port();
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
        agent.start().await.unwrap();
        agent.shutdown().await;
        let gw = Arc::new(ArtifactGateway { agent: Arc::clone(&agent), trusted: vec![trusted], bindings: bound_to_route(trusted), librarian_publisher: None });
        let publish = |name: &str| {
            let e = InstallableEntry::new(Capability::new("route", name), ArtifactId::of(name.as_bytes())).signed_by(&key);
            let body = PublishBody { entry_hex: hex(&e.encode()) };
            (e, gw_publish(State(Arc::clone(&gw)), Json(body)))
        };
        // The plant: on this node `kv.set` — what the route read before — answers `false` for every write it applied.
        let plant: Vec<bool> = (0..3).map(|i| agent.kv().set(format!("plant/{i}"), b"x".to_vec())).collect();
        assert_eq!(plant, vec![false; 3], "the plant: a stopped node's shards refuse every hand-off");
        assert!((0..3).all(|i| agent.kv().get(&format!("plant/{i}")).is_some()), "and applies every write");
        for name in ["first", "second", "third"] {
            let (entry, answer) = publish(name);
            let (status, Json(body)) = answer.await;
            assert_eq!(status, StatusCode::OK, "{name}: an applied line is not 'not written': {body}");
            assert!(agent.kv().get(&entry.kv_key()).is_some(), "{name}: the line is in the store");
            assert_eq!(body["key"], entry.kv_key());
            assert_eq!(body["application"], "applied", "{body}");
            assert_eq!(body["local_durability"], "not_configured", "{body}");
            assert!(body["operation_id"].as_str().is_some_and(|s| !s.is_empty()), "{body}");
            assert_eq!(body["queued_for_gossip"], false, "{body}");
        }
    }

    /// ER12, review round 1: **a line a newer value already holds is `409 superseded`, not `503 not written`.** A 503
    /// invites a retry, and a retry mints a fresh stamp that overwrites the newer value; the receipts ADR reads
    /// `Superseded` as "not lost or failed". Seen failing first: `503 not written`.
    #[tokio::test]
    async fn a_line_a_newer_value_holds_is_answered_superseded() {
        let key = SigningKey::from_bytes(&[62u8; 32]);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = mycelium::test_util::alloc_port();
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
        let gw = Arc::new(ArtifactGateway { agent: Arc::clone(&agent), trusted: vec![key.verifying_key().to_bytes()], bindings: bound_to_route(key.verifying_key().to_bytes()), librarian_publisher: None });
        let entry = InstallableEntry::new(Capability::new("route", "held"), ArtifactId::of(b"held")).signed_by(&key);
        // The plant: a value at the line's key stamped a minute ahead of this node's clock.
        let kv = agent.kv();
        let op = OperationId::generate(agent.node_id());
        let mut ahead = kv.prepare_write(&op, entry.kv_key(), b"newer");
        ahead.stamp += 60_000 << 16;
        kv.commit_prepared(&ahead, b"newer".to_vec()).await.expect("the newer value is applied");
        let (status, Json(body)) = gw_publish(State(Arc::clone(&gw)), Json(PublishBody { entry_hex: hex(&entry.encode()) })).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::CONFLICT, Some("superseded")), "{body}");
        assert_eq!(kv.get(&entry.kv_key()).as_deref(), Some(&b"newer"[..]), "the newer value is kept");
    }

    /// #1060 review round 1, L4: **the route names `reserved_namespace` ahead of the binding, as the provisioner does.**
    /// A line in a substrate namespace, or naming a plumbing mark, signed by a trusted key bound nowhere or bound
    /// elsewhere, is refused 403 `reserved_namespace`, and nothing is written. Seen failing first with the route as it
    /// stood (`namespace_not_bound`).
    #[tokio::test]
    async fn a_substrate_line_is_refused_reserved_namespace_ahead_of_the_binding() {
        let (unbound, bound) = (SigningKey::from_bytes(&[64u8; 32]), SigningKey::from_bytes(&[65u8; 32]));
        let mut cfg = GossipConfig::default();
        cfg.bind_port = mycelium::test_util::alloc_port();
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
        let trusted = vec![unbound.verifying_key().to_bytes(), bound.verifying_key().to_bytes()];
        let gw = Arc::new(ArtifactGateway { agent: Arc::clone(&agent), trusted, bindings: bound_to_route(bound.verifying_key().to_bytes()), librarian_publisher: None });
        for key in [&unbound, &bound] {
            for (ns, name) in [("schedule", "nightly"), ("tuple", "orders.primary")] {
                let e = InstallableEntry::new(Capability::new(ns, name), ArtifactId::of(name.as_bytes())).signed_by(key);
                let (status, Json(body)) = gw_publish(State(Arc::clone(&gw)), Json(PublishBody { entry_hex: hex(&e.encode()) })).await;
                assert_eq!((status, body["error"].as_str()), (StatusCode::FORBIDDEN, Some("reserved_namespace")), "{ns}/{name}: {body}");
                assert!(agent.kv().get(&e.kv_key()).is_none(), "nothing written");
            }
        }
    }

    /// ER43 (R23; extends ER12): **a line the node's full store refuses is `507 store_full`.** The core receipt path
    /// now answers the live-entry cap's refusal as `ReceiptError::StoreFull` — nothing applied, appended or gossiped —
    /// and this route names it, as the core KV route does. A node capped at one live entry, the entry taken. Seen
    /// failing first with this route as it stood (`503 not written`) over the fixed core.
    #[tokio::test]
    async fn a_line_the_full_store_refuses_is_answered_store_full() {
        let key = SigningKey::from_bytes(&[63u8; 32]);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = mycelium::test_util::alloc_port();
        cfg.max_store_entries = 1;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", cfg.bind_port).unwrap(), cfg));
        // `set` answers whether the write was queued for gossip, which this test does not depend on (the node has no
        // peer). The precondition is that the local store holds the entry, and the next line asserts exactly that.
        let _ = agent.kv().set("app/fill", b"x".to_vec());
        assert!(agent.kv().get("app/fill").is_some(), "the one live entry is taken");
        let gw = Arc::new(ArtifactGateway { agent: Arc::clone(&agent), trusted: vec![key.verifying_key().to_bytes()], bindings: bound_to_route(key.verifying_key().to_bytes()), librarian_publisher: None });
        let entry = InstallableEntry::new(Capability::new("route", "full"), ArtifactId::of(b"full")).signed_by(&key);
        let (status, Json(body)) = gw_publish(State(Arc::clone(&gw)), Json(PublishBody { entry_hex: hex(&entry.encode()) })).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::INSUFFICIENT_STORAGE, Some("store_full")), "{body}");
        assert!(agent.kv().get(&entry.kv_key()).is_none(), "nothing was applied");
    }
}
