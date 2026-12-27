//! The **edge endpoint** — M16-A's serve half. Declares `GET /.well-known/agent-facts.json` **public** on the
//! agent's embedded gateway (SR1's [`DeclaredRoutes`], with its reason), so it answers without a Mycelium credential
//! even on a gateway with one; it returns the freshly built, self-signed [`SignedFacts`](crate::SignedFacts)
//! document. The NANDA-style quilt **pulls** it at the domain boundary; the `Cache-Control: max-age` realises the
//! TTL-scoped `facts_url`.
//!
//! **What `max-age` bounds** (ER35, R8-08): on `agent-facts.json` the document is built at the request, so
//! `max-age={ttl_secs}` is its age bound. On `domain.json` it is not: the board admits each field while it is
//! under `ttl_secs` old *at the request*, then is cacheable for `ttl_secs` more, so a cached board can hold a field
//! up to twice `ttl_secs` old. Each field carries its own signed `issued_at_ms`; a puller that needs the bound ages
//! the fields itself.
//!
//! Deliberately **outside the `/gateway` scope wall** — AgentFacts are meant to be *publicly
//! fetchable and cryptographically verified*, never token-gated (ROADMAP §16 precursor criterion). Both routes are
//! declared public one by one, whole paths with no parameter (SR1 refuses a parameter under `/.well-known/`); every
//! other route on the gateway keeps its own policy. A router merged with `with_http_routes` would be gated instead
//! (SR1, `deprecations.md` §233), which is why this crate hands its routes over declared.
//!
//! ```rust,ignore
//! mycelium_agentfacts::mount_agent_facts(&agent, opts);   // must be called before start
//! agent.start().await?;
//! // GET http://<node>/.well-known/agent-facts.json
//! ```

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use mycelium::{DeclaredRoutes, GossipAgent};

use crate::{try_signed_agent_facts, FactsOptions, FactsSignError};

/// The path of this node's own signed facts.
pub const AGENT_FACTS_PATH: &str = "/.well-known/agent-facts.json";
/// The path of the domain's converged, multi-author board.
pub const DOMAIN_FACTS_PATH: &str = "/.well-known/agent-facts/domain.json";

#[derive(Clone)]
struct FactsState {
    agent: Arc<GossipAgent>,
    opts:  Arc<FactsOptions>,
}

/// The AgentFacts edge routes, each **declared public** with its reason (SR1): this node's facts and the domain
/// board. Hand them to the gateway with [`GossipAgent::with_declared_routes`], or call [`mount_agent_facts`], which
/// does. Run-dark: nothing is published until the operator mounts them and starts the node.
pub fn agent_facts_routes(agent: Arc<GossipAgent>, opts: FactsOptions) -> DeclaredRoutes {
    DeclaredRoutes::new()
        // PULL of this node's fresh-built, whole-doc-signed facts (M16-A).
        .public(AGENT_FACTS_PATH,
            "AgentFacts discovery: a fetcher in another domain pulls this node's self-signed facts with no Mycelium credential and verifies them itself",
            get(serve_facts))
        // PULL of the converged, multi-author CRDT board — every node's per-field-signed facts as
        // they've gossiped intra-domain (M16-B), each field independently verifiable. Ties PUSH→PULL.
        .public(DOMAIN_FACTS_PATH,
            "the AgentFacts domain board: a fetcher in another domain pulls every node's per-field-signed facts with no Mycelium credential and verifies each field itself; it discloses every publishing node's gossip address and identity key",
            get(serve_domain))
        .with_state(FactsState { agent, opts: Arc::new(opts) })
}

/// Mount the AgentFacts edge routes on `agent`'s gateway, declared public ([`agent_facts_routes`] handed to
/// [`GossipAgent::with_declared_routes`]). Call before `start()`.
pub fn mount_agent_facts(agent: &Arc<GossipAgent>, opts: FactsOptions) {
    agent.with_declared_routes(agent_facts_routes(Arc::clone(agent), opts));
}

/// The board's body, as `domain.json` serves it.
pub(crate) fn domain_body(agent: &GossipAgent, ttl_ms: u64) -> String {
    board(&crate::domain_facts(agent, ttl_ms)).to_string()
}

/// The board: the kind of record its fields are signed as, and each node's.
pub(crate) fn board(nodes: &[crate::NodeFacts]) -> serde_json::Value {
    serde_json::json!({ "domain": mycelium::sig::domain::FACTS_FIELD.info().name, "nodes": nodes })
}

/// The domain board, with `max-age={ttl_secs}` — the time a cache may keep the board, not the age of its fields:
/// a field admitted just under `ttl_secs` old can be served from a cache for `ttl_secs` more (see the module doc).
async fn serve_domain(State(s): State<FactsState>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CACHE_CONTROL, format!("public, max-age={}", s.opts.ttl_secs)),
        ],
        domain_body(&s.agent, s.opts.ttl_secs.saturating_mul(1000)),
    )
        .into_response()
}

async fn serve_facts(State(s): State<FactsState>) -> Response {
    match try_signed_agent_facts(&s.agent, &s.opts) {
        Ok(facts) => (
            [
                (header::CONTENT_TYPE, "application/ld+json".to_string()),
                (header::CACHE_CONTROL, format!("public, max-age={}", s.opts.ttl_secs)),
            ],
            facts.to_json(),
        )
            .into_response(),
        // No tls identity ⇒ nothing to self-certify. 503 (not 500): the node is up but cannot emit.
        Err(FactsSignError::NoIdentity) => (StatusCode::SERVICE_UNAVAILABLE, "agent-facts require a tls node identity").into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("agent-facts were not signed: {e}")).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::{Capability, GossipConfig, NodeId};
    use std::time::Duration;

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    #[tokio::test]
    async fn edge_endpoint_serves_a_verifiable_signed_document() {
        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-http-{gossip_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        let _reg = agent.capabilities().advertise_capability(
            Capability::new("nlp", "summarize"),
            Duration::from_secs(5),
        );
        let opts = FactsOptions { ttl_secs: 120, ..Default::default() };
        mount_agent_facts(&agent, opts);
        agent.start().await.unwrap();

        let url = format!("http://127.0.0.1:{http_port}/.well-known/agent-facts.json");
        let client = reqwest::Client::builder().timeout(Duration::from_millis(500)).build().unwrap();

        // Poll the (declared public) endpoint until it serves the doc with the advertised cap.
        let mut body: Option<serde_json::Value> = None;
        for _ in 0..100 {
            if let Ok(r) = client.get(&url).send().await
                && r.status() == 200
            {
                let v: serde_json::Value = r.json().await.unwrap();
                if v["document"]["capabilities"].as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                    body = Some(v);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let body = body.expect("edge endpoint serves facts with the advertised capability");

        // Reconstruct SignedFacts from the served JSON and verify the self-signature.
        let signed = crate::SignedFacts::from_served(&body).expect("a served document");
        let members: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(members, ["document", "domain", "fleet", "public_key_b64", "signature_b64"]);
        assert_eq!(signed.fleet, agent.fleet_id().unwrap().to_string(), "it states its node's fleet");
        assert!(signed.verified_as_stated().is_ok(), "the publicly-served document verifies");
        assert_eq!(signed.document["certification"]["scheme"], "self-certified");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[tokio::test]
    async fn edge_endpoint_serves_the_crdt_domain_board() {
        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-dom-{gossip_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        mount_agent_facts(&agent, FactsOptions { ttl_secs: 120, ..Default::default() });
        agent.start().await.unwrap();

        // Publish per-field CRDT facts (M16-B); they should surface on the domain board at the edge.
        crate::try_publish_field(&agent, "status", serde_json::json!("ready")).unwrap();

        let url = format!("http://127.0.0.1:{http_port}/.well-known/agent-facts/domain.json");
        let client = reqwest::Client::builder().timeout(Duration::from_millis(500)).build().unwrap();
        let me = agent.node_id().to_string();
        let mut board = None;
        for _ in 0..100 {
            if let Ok(r) = client.get(&url).send().await
                && r.status() == 200
            {
                let v: serde_json::Value = r.json().await.unwrap();
                let has = v["nodes"].as_array().map(|ns| {
                    ns.iter().any(|n| n["node"] == me
                        && n["fields"].as_array().map(|f| !f.is_empty()).unwrap_or(false))
                }).unwrap_or(false);
                if has {
                    board = Some(v);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let board = board.expect("domain board serves this node's published fields");
        let node = board["nodes"].as_array().unwrap().iter().find(|n| n["node"] == me).unwrap();
        assert!(node["public_key_b64"].as_str().is_some(), "board carries the node's identity key");
        // As a puller checks it, from the board alone.
        use base64::Engine as _;
        let key: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(node["public_key_b64"].as_str().unwrap()).unwrap().try_into().unwrap();
        assert_eq!(board["domain"], "facts/field");
        let field = node["fields"].as_array().unwrap().iter().find(|f| f["field"] == "status").expect("the published field is on the board");
        let field = crate::SignedField::from_served(field).expect("a field");
        assert_eq!(field.fleet, agent.fleet_id().unwrap().to_string());
        assert_eq!(field.verified_as_stated(node["node"].as_str().unwrap(), &[key]), Ok(serde_json::json!("ready")));

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// A node serving the edge under `opts`, with one published field its own board can hold: `domain.json`'s
    /// `Cache-Control` and node count, and `agent-facts.json`'s, with the `ttl` the signed document states.
    async fn served_under(opts: FactsOptions) -> ((String, usize), (String, u64)) {
        let (gossip_port, http_port) = (alloc_port(), alloc_port());
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-ttl-{gossip_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        mount_agent_facts(&agent, opts);
        agent.start().await.unwrap();
        crate::try_publish_field(&agent, "status", serde_json::json!("ready")).unwrap();
        let mut held = false;
        for _ in 0..200 {
            held = !crate::domain_facts(&agent, 60_000).is_empty();
            if held {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(held, "the node's own view holds the field, so a board without it dropped it for its age");
        tokio::time::sleep(Duration::from_millis(20)).await; // the field is some milliseconds old, as any served one is

        let client = reqwest::Client::builder().timeout(Duration::from_secs(2)).build().unwrap();
        let get = async |path: &str| {
            for _ in 0..100 {
                if let Ok(r) = client.get(format!("http://127.0.0.1:{http_port}{path}")).send().await
                    && r.status() == 200
                {
                    let cache = r.headers()["cache-control"].to_str().unwrap().to_string();
                    return (cache, r.json::<serde_json::Value>().await.unwrap());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            panic!("{path} did not answer");
        };
        let (board_cache, board) = get(DOMAIN_FACTS_PATH).await;
        let (facts_cache, facts) = get(AGENT_FACTS_PATH).await;
        let ttl = facts["document"]["ttl"].as_u64().unwrap_or_else(|| panic!("a ttl in {facts}"));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        ((board_cache, board["nodes"].as_array().unwrap().len()), (facts_cache, ttl))
    }

    /// The options as `default()` gives them serve a board that holds what the fleet publishes.
    #[tokio::test]
    async fn the_default_options_serve_a_board_with_its_fields() {
        let (board, facts) = served_under(FactsOptions::default()).await;
        assert_eq!(board, ("public, max-age=300".to_string(), 1), "the domain board");
        assert_eq!(facts, ("public, max-age=300".to_string(), 300), "the node's document");
    }

    /// **`ttl_secs = 0`, when an operator writes it, is an empty board**: every field is older than nothing. It was the
    /// default until 3.0.0 (`deprecations.md` §266).
    #[tokio::test]
    async fn a_zero_ttl_serves_an_empty_board() {
        let (board, facts) = served_under(FactsOptions { ttl_secs: 0, ..Default::default() }).await;
        assert_eq!(board, ("public, max-age=0".to_string(), 0), "the domain board");
        assert_eq!(facts, ("public, max-age=0".to_string(), 0), "the node's document");
    }

    /// **A document that cannot be signed answers `503` and says why** (#1104): a `ttl_secs` of 2^53 or more has no RFC
    /// 8785 form. The domain board, which signs nothing, still answers.
    #[tokio::test]
    async fn an_unsignable_document_answers_503_with_the_reason() {
        let (gossip_port, http_port) = (alloc_port(), alloc_port());
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-503-{gossip_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        mount_agent_facts(&agent, FactsOptions { ttl_secs: 1 << 53, ..Default::default() });
        agent.start().await.unwrap();
        let get = |path: &str| reqwest::get(format!("http://127.0.0.1:{http_port}{path}"));
        let facts = get(AGENT_FACTS_PATH).await.unwrap();
        let (status, body) = (facts.status().as_u16(), facts.text().await.unwrap());
        let board = get(DOMAIN_FACTS_PATH).await.unwrap().status().as_u16();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!((status, board), (503, 200), "{body}");
        assert!(body.contains("2^53"), "the reason is not named: {body}");
    }

    /// SR1: the route table this crate hands the gateway — every route it mounts, each declared public with a reason.
    #[test]
    fn every_route_is_declared_public_with_a_reason() {
        let id = NodeId::new("127.0.0.1", alloc_port()).unwrap();
        let agent = Arc::new(GossipAgent::new(id, GossipConfig::default()));
        let routes = agent_facts_routes(agent, FactsOptions::default());
        let table: Vec<(&str, bool)> = routes.table().iter().map(|r| {
            let public = matches!(r.policy, mycelium::RoutePolicy::Public { reason } if !reason.trim().is_empty());
            (r.path.as_str(), public)
        }).collect();
        assert_eq!(table, vec![(AGENT_FACTS_PATH, true), (DOMAIN_FACTS_PATH, true)]);
    }

    /// SR1: on a gateway with a credential model, both agent-facts routes are declared public, so each answers
    /// without a bearer — and with one. Seen failing first with the routes merged undeclared (`with_http_routes`
    /// of the old `agent_facts_router`): SR1's default-closed layer gated them and each answered 401.
    #[tokio::test]
    async fn on_a_credentialed_gateway_each_public_route_answers_without_a_bearer() {
        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-sr1-{gossip_port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.gateway_auth_token = Some("secret".into());
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        mount_agent_facts(&agent, FactsOptions { ttl_secs: 120, ..Default::default() });
        agent.start().await.unwrap();

        let client = reqwest::Client::new();
        // Each route's (no bearer, bearer) statuses, gathered before asserting so a failure names every route.
        let mut seen = Vec::new();
        for path in ["/.well-known/agent-facts.json", "/.well-known/agent-facts/domain.json"] {
            let url = format!("http://127.0.0.1:{http_port}{path}");
            let without = client.get(&url).send().await.unwrap().status().as_u16();
            let with = client.get(&url).bearer_auth("secret").send().await.unwrap().status().as_u16();
            seen.push((path, without, with));
        }
        assert_eq!(seen, vec![
            ("/.well-known/agent-facts.json", 200, 200),
            ("/.well-known/agent-facts/domain.json", 200, 200),
        ], "each public route answers without a bearer, and with one, on a credentialed gateway");
        // The gateway's own routes stay closed beside them: the declaration opened these two paths only.
        let r = client.get(format!("http://127.0.0.1:{http_port}/signals/x")).send().await.unwrap();
        assert_eq!(r.status(), 401, "a gated route beside them still needs the bearer");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}
