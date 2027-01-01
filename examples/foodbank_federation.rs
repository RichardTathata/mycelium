//! A food bank and a kitchen work together, and neither joins the other's fleet.
//!
//! The Food Bank books deliveries for its partners. The Community Kitchen is a partner and may use that one service. Both keep
//! their own nodes, their own keys and their own list of who they trust. The program sets up the link over HTTPS, uses it,
//! tries it as a stranger, meets somebody else at the partner's address, and ends it.
//!
//! Page: docs/examples/foodbank-federation.md
//!
//! Run:  cargo run --example foodbank_federation --features tls,a2a

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::SigningKey;
use mycelium::federation::{
    call::CallPolicy,
    client::{ClientError, FederationClient, GatewayEndpoint, TlsRefusal},
    edge::FederationEdge,
    gateway::Repeatability,
    pinning::ed25519_spki_sha256,
    DomainId, DomainPolicy, TrustBundle,
};
use mycelium::{Capability, GatewayTlsConfig, GossipAgent, GossipConfig, NodeId, TlsConfig};

#[path = "../tests/support/ports.rs"]
mod ports;

fn domain(name: &str) -> DomainId {
    DomainId::new(name).expect("a domain's name")
}

/// An organisation's signing key. Made from a number here; a real one is made once, and never shown to anybody.
fn signing_key(n: u8) -> SigningKey {
    SigningKey::from_bytes(&[n; 32])
}

/// A node of its own fleet, with a gateway over HTTPS. Answers the node, the gateway's address and where its CA lies.
async fn open(name: &str, edge: Option<Arc<FederationEdge>>) -> (Arc<GossipAgent>, String, std::path::PathBuf) {
    let (port, http) = (ports::alloc_port(), ports::alloc_port());
    let certs = std::env::temp_dir().join(format!("foodbank-{name}-{port}"));
    let _ = std::fs::remove_dir_all(&certs);
    let mut tls = TlsConfig::default();
    tls.auto_cert_dir = certs.clone(); // each organisation has a CA of its own
    let mut config = GossipConfig::default();
    config.bind_port = port;
    config.http_port = Some(http);
    config.tls = Some(tls);
    config.gateway_tls = Some(GatewayTlsConfig::default());
    let agent = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config).with_a2a();
    let agent = Arc::new(match edge {
        Some(edge) => agent.with_federation_edge(edge),
        None => agent,
    });
    agent.start().await.expect("the gateway opens");
    (agent, format!("https://127.0.0.1:{http}"), certs)
}

/// The SHA-256 of the key that a gateway shows on HTTPS: what its operator hands to a partner.
fn pin(agent: &GossipAgent) -> [u8; 32] {
    ed25519_spki_sha256(&agent.identity_public_key().expect("a node with [tls] has a key"))
}

#[tokio::main]
async fn main() {
    let (bank, kitchen, club) = (domain("foodbank.example"), domain("kitchen.example"), domain("gardenclub.example"));
    let (bank_key, kitchen_key, club_key) = (signing_key(1), signing_key(2), signing_key(3));

    // ── the food bank's side ────────────────────────────────────────────────
    // ANCHOR: edge
    let edge = Arc::new(FederationEdge::new(
        bank.clone(),
        bank_key.clone(),
        ["delivery/book", "stock/list"], // what it offers to partners at all
        DomainPolicy { domain: bank.clone(), revision: 1, grants: vec![(kitchen.clone(), "delivery/book".into())] }, // to whom
        TrustBundle::trusting([(kitchen.clone(), kitchen_key.verifying_key().to_bytes())]), // and by which key it knows them
        CallPolicy::default(),
    ));
    // ANCHOR_END: edge
    let (bank_node, bank_url, bank_certs) = open("bank", Some(Arc::clone(&edge))).await;

    // ANCHOR: serve
    let booked = Arc::new(AtomicUsize::new(0));
    let _offer = bank_node.capabilities().advertise_capability(Capability::new("delivery", "book"), Duration::from_secs(30));
    let mut requests = bank_node.service().rpc_rx("skill.invoke");
    let (office, count) = (Arc::clone(&bank_node), Arc::clone(&booked));
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let who = office.request_principal(&request).map_or_else(|e| format!("refused: {e}"), |p| p.name());
            count.fetch_add(1, Ordering::SeqCst);
            office.service().rpc_respond(&request, format!("booked for {who}").into_bytes());
        }
    });
    // ANCHOR_END: serve

    // ── the kitchen's side ──────────────────────────────────────────────────
    // ANCHOR: client
    // Two things the food bank's operator handed over, by a way of its own: the public half of its signing key, and the
    // fingerprint of the key its gateway shows on HTTPS.
    let mut trusts = TrustBundle::trusting([(bank.clone(), bank_key.verifying_key().to_bytes())]);
    assert!(trusts.pin_tls(&bank, pin(&bank_node)));
    let partner = trusts.partners[0].clone();
    let link = |who: &DomainId, principal: &str, key: &SigningKey, url: &str| {
        let gateway = vec![GatewayEndpoint { id: "gate-1".into(), base_url: url.into() }];
        FederationClient::new(who.clone(), principal, key.clone(), partner.clone(), gateway, 2, Duration::from_secs(30)).expect("a usable partner")
    };
    let to_the_bank = link(&kitchen, "dana", &kitchen_key, &bank_url);
    // ANCHOR_END: client

    // The gateway may still be opening.
    let mut shown = to_the_bank.connect().await;
    for _ in 0..100 {
        if shown.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        shown = to_the_bank.connect().await;
    }
    let shown = shown.expect("the kitchen is a partner");
    assert_eq!(shown, ["delivery/book"]);
    println!("shown      the kitchen sees {shown:?}, and is not told that there is a stock list too");

    // ── a booking ───────────────────────────────────────────────────────────
    // ANCHOR: call
    let mut answer = to_the_bank.call("delivery/book", "six crates, Friday", Repeatability::AtMostOnce).await;
    // ANCHOR_END: call
    for _ in 0..50 {
        // Refused before anything ran: the office's offer has not reached the gateway yet.
        if !matches!(answer, Err(ClientError::Refused { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer = to_the_bank.call("delivery/book", "six crates, Friday", Repeatability::AtMostOnce).await;
    }
    let answer = answer.expect("the booking is taken");
    assert_eq!(answer, "booked for federation:kitchen.example/dana");
    assert_eq!(booked.load(Ordering::SeqCst), 1);
    println!("booked     the bank's office answers: {answer}");

    // ── a stranger ──────────────────────────────────────────────────────────
    // ANCHOR: stranger
    // The garden club is a friend of the kitchen. It has the bank's address, and signs honestly with a key of its own.
    let stranger = link(&club, "sam", &club_key, &bank_url);
    let refused = stranger.connect().await.expect_err("the bank does not know the garden club");
    // ANCHOR_END: stranger
    println!("a stranger the garden club is refused: {refused}");

    // ── somebody else at the address ────────────────────────────────────────
    // ANCHOR: impostor
    let (other_node, other_url, other_certs) = open("other", None).await;
    let misled = link(&kitchen, "dana", &kitchen_key, &other_url);
    let refused = misled.connect().await.expect_err("it is not the bank that answers");
    assert!(matches!(refused, ClientError::Tls(TlsRefusal::PinMismatch { .. })), "{refused}");
    // ANCHOR_END: impostor
    println!("not them   another gateway answers, and its key is not the one written down: the kitchen asks it nothing");

    // ── the end of the link ─────────────────────────────────────────────────
    // ANCHOR: revoke
    edge.revoke(&kitchen);
    let refused = to_the_bank.call("delivery/book", "two crates, Monday", Repeatability::AtMostOnce).await;
    // ANCHOR_END: revoke
    let refused = refused.expect_err("the bank no longer trusts the kitchen");
    assert_eq!(booked.load(Ordering::SeqCst), 1, "only the first booking reached the office");
    println!("the end    the bank takes the kitchen off its list: {refused}");

    other_node.shutdown().await;
    bank_node.shutdown().await;
    for certs in [bank_certs, other_certs] {
        let _ = std::fs::remove_dir_all(certs);
    }
    println!("\nfoodbank_federation: PASS");
}
