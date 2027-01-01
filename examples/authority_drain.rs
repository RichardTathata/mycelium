//! A right ends while the work under it is running.
//!
//! The Food-Rescue Co-op has a cold store. Its front desk may watch the store and open it during dana's shift. The co-op's
//! office signs that right, and takes it back when the shift ends early. The store checks for itself: work that runs under
//! the right is stopped, new work is refused, and a restart does not bring the right back. And a call that somebody made can
//! be stopped by the one who made it, and by nobody else.
//!
//! The program also measures how long the stop takes, and prints it beside the bound that follows from how the store is set.
//!
//! Page: docs/examples/authority-drain.md
//!
//! Run:  cargo run --example authority_drain --features compliance

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ed25519_dalek::SigningKey;
use mycelium::config::TlsConfig;
use mycelium::knowledge::issuer::TrustedExternalIssuers;
use mycelium::knowledge::IssuerId;
use mycelium::mandate::authority::{
    drain_report, ClockModel, Continuation, DrainBound, DurableEpochs, ExecutionGate, FreshnessPolicy, ResourceTier,
    RevocationCheckpoint, SignedRevocationCheckpoint, StopContract,
};
use mycelium::mandate::grant::{EntitlementTable, GrantVerifier, SignedMandateGrant};
use mycelium::mandate::{Mandate, PrincipalId, ResourceAuthority, TermId};
use mycelium::sig::{FleetId, SecretKey};
use mycelium::{
    arguments_digest, possession_request, ExecutionAuthority, GatewayNamedToken, GossipAgent, GossipConfig, NodeId, PresentedMandate,
    ReferenceEvaluator, Rule,
};
use serde_json::{json, Value};

#[path = "../tests/support/ports.rs"]
mod ports;

/// How far two clocks of the co-op may be apart.
const SKEW_MS: u64 = 100;
const SCOPE: &str = "cold-store";
const OFFICE: &str = "office:coop";

fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..300 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not within 30 s: {what}");
}

fn config(port: u16, certs: &Path) -> GossipConfig {
    let mut tls = TlsConfig::default();
    tls.auto_cert_dir = certs.into();
    let mut config = GossipConfig::default();
    config.bind_port = port;
    config.reconnect_backoff_secs = 1;
    config.tls = Some(tls);
    config
}

/// The cold store, and what it keeps count of.
struct Store {
    agent: Arc<GossipAgent>,
    authority: Arc<ExecutionAuthority>,
    /// When each watch began.
    watches: Arc<Mutex<Vec<u64>>>,
    _tools: Vec<mycelium::McpToolHandle>,
}

// ANCHOR: store
/// The store decides for itself, whoever passes a call on. It is configured with epoch 1, the first round of rights.
async fn store(port: u16, front: u16, certs: &Path, epochs: &Path, office: &SigningKey) -> Store {
    let mut config = config(port, certs);
    config.bootstrap_peers = vec![NodeId::new("127.0.0.1", front).unwrap()];
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), config));
    let here = |tool: &str| format!("tool:{tool}@127.0.0.1:{port}");
    agent.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("cold-store-1")
            .with_catalogue("cold-store", "1")
            .map_action("tools/call", "*")
            .allow(Rule::new("*", "tools/call", here("store.watch")).requiring_mandate(SCOPE))
            .allow(Rule::new("*", "tools/call", here("store.open")).requiring_mandate(SCOPE))
            .allow(Rule::new("*", "tools/call", here("store.count")).cancellable()),
    ));

    // Rights for the cold store come from the office, and count only while its word is fresh: two seconds.
    let mut entitled = EntitlementTable::new();
    entitled.entitle(SCOPE, PrincipalId::new(OFFICE).unwrap());
    let mut trusted = TrustedExternalIssuers::new();
    trusted.trust(IssuerId::new(OFFICE).unwrap(), office.verifying_key().to_bytes()).unwrap();
    let fresh = FreshnessPolicy { freshness_ms: 2_000, interval_ms: 1_000, delivery_ms: 500 };
    let gate = ExecutionGate::strict(ResourceAuthority::new(SCOPE, 1), ResourceTier::Serialised, ClockModel { skew_ms: SKEW_MS }, fresh)
        .expect("a valid profile");
    let authority = Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(entitled), trusted));
    authority.with_durable_epochs(DurableEpochs::open(epochs).expect("the journal of epochs opens"));
    agent.with_execution_authority(Arc::clone(&authority));
    agent.with_provider_enforcement();
    agent.start().await.expect("the store opens");
    // ANCHOR_END: store

    let watches: Arc<Mutex<Vec<u64>>> = Arc::default();
    let began = Arc::clone(&watches);
    let _tools = vec![
        agent.mcp().register_mcp_tool("store.watch", json!({"type": "object"}), move |_| {
            began.lock().unwrap().push(wall_ms());
            async { std::future::pending::<Result<Value, String>>().await } // until it is stopped
        }),
        agent.mcp().register_mcp_tool("store.open", json!({"type": "object"}), |_| async { Ok(json!("open")) }),
        agent.mcp().register_mcp_tool("store.count", json!({"type": "object"}), |_| async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Ok(json!("forty crates"))
        }),
    ];
    Store { agent, authority, watches, _tools }
}

/// What the front desk does under a right of the office.
#[derive(Clone)]
struct FrontDesk {
    agent: Arc<GossipAgent>,
    store: NodeId,
    office: SigningKey,
    fleet: FleetId,
}

impl FrontDesk {
    // ANCHOR: right
    /// The office's right for one term: these two tools, at the cold store, for the front desk. The office signs one right
    /// for a round. Were there two different ones, the store would take neither.
    fn right(&self, term: &str, epoch: u64) -> SignedMandateGrant {
        let mandate = Mandate {
            holder: PrincipalId::new(format!("node:{}", self.agent.node_id())).unwrap(),
            established_by: PrincipalId::new(OFFICE).unwrap(),
            purpose: "dana's shift".into(),
            scope: SCOPE.into(),
            operations: vec!["tools/call:tool:store.watch".into(), "tools/call:tool:store.open".into()],
            epoch,
            term: TermId::new(term).unwrap(),
            valid_from_ms: 0,
            valid_until_ms: wall_ms() + 600_000,
        };
        SignedMandateGrant::sign(mandate, &SecretKey::ed25519(&self.office), self.fleet).expect("the office signs")
    }

    /// Call a tool of the store under a right. The front desk proves that the right is its own, for this one call.
    async fn call(&self, tool: &str, right: SignedMandateGrant) -> Result<String, String> {
        let (arguments, resource) = (json!({}), format!("tool:{tool}@{}", self.store));
        let proof = self.agent
            .prove_possession(&right.mandate, &possession_request("tools/call", &resource, &arguments_digest(&arguments)))
            .expect("the front desk has an identity");
        let presented = serde_json::to_value(PresentedMandate::new(right, &proof)).unwrap();
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
        let answer = self.agent.service()
            .rpc_call_with_mandate(self.store.clone(), "mcp.invoke", call.to_string().into_bytes(), &presented, &resource, Duration::from_secs(15))
            .await;
        let answer: Value = serde_json::from_slice(&answer.map_err(|e| format!("{e:?}"))?).map_err(|e| e.to_string())?;
        match answer.get("error") {
            Some(e) => Err(e["message"].as_str().unwrap_or("refused").to_string()),
            None => Ok(answer["result"]["content"][0]["text"].as_str().unwrap_or("").to_string()),
        }
    }
    // ANCHOR_END: right
}

#[tokio::main]
async fn main() {
    let (front_port, http, store_port) = (ports::alloc_port(), ports::alloc_port(), ports::alloc_port());
    let dir = std::env::temp_dir().join(format!("authority-drain-{front_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (certs, epochs) = (dir.join("certs"), dir.join("epochs.journal"));
    let office = SigningKey::from_bytes(&[91u8; 32]); // fixed, for an example: a real office keeps a key nobody can read here

    // ANCHOR: front
    let mut config = config(front_port, &certs);
    config.http_port = Some(http);
    config.gateway_identity_issuer = Some("coop".into());
    config.gateway_named_tokens = ["dana", "eli"]
        .map(|name| GatewayNamedToken::new(name, format!("{name}-token"), vec!["mcp:invoke".to_string()]))
        .into();
    config.gateway_mint_call_mandates = true; // each call gets a right of its own, which ends when the call is cancelled
    let front = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", front_port).unwrap(), config));
    front.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("front-1")
            .with_catalogue("front", "1")
            .map_action("tools/call", "*")
            .allow(Rule::new("*", "tools/call", format!("tool:store.count@127.0.0.1:{store_port}")).cancellable()),
    ));
    front.start().await.expect("the front desk opens");
    // ANCHOR_END: front

    let cold = store(store_port, front_port, &certs, &epochs, &office).await;
    let (a, b) = (Arc::clone(&front), Arc::clone(&cold.agent));
    wait_until("the two know each other's keys", || {
        !a.trusted_identity_keys(b.node_id()).is_empty() && !b.trusted_identity_keys(a.node_id()).is_empty()
    })
    .await;

    // ANCHOR: office
    // The office says every second what it has taken back, also when that is nothing. A store that hears nothing for two
    // seconds no longer trusts a right.
    let fleet = front.fleet_id().expect("a node with [tls] is in a fleet");
    let (ended, said) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(0)));
    let at = Arc::new(Mutex::new(Arc::clone(&cold.agent)));
    let say = {
        let (office, ended, said, at) = (office.clone(), Arc::clone(&ended), Arc::clone(&said), Arc::clone(&at));
        move || {
            let word = RevocationCheckpoint {
                authority: PrincipalId::new(OFFICE).unwrap(),
                scope: SCOPE.into(),
                seq: said.fetch_add(1, Ordering::SeqCst) + 1,
                issued_at_ms: wall_ms(),
                revoked: if ended.load(Ordering::SeqCst) { [TermId::new("shift-1").unwrap()].into() } else { Default::default() },
            };
            let signed = SignedRevocationCheckpoint::sign(word, &SecretKey::ed25519(&office), fleet).expect("the office signs");
            at.lock().unwrap().offer_revocation_checkpoint(&signed);
        }
    };
    say();
    let every_second = say.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            every_second();
        }
    });
    // ANCHOR_END: office

    let desk = FrontDesk { agent: Arc::clone(&front), store: cold.agent.node_id().clone(), office: office.clone(), fleet };

    // ── the right ends while work runs under it ─────────────────────────────
    let shift_1 = desk.right("shift-1", 1);
    assert_eq!(desk.call("store.open", shift_1.clone()).await.as_deref(), Ok("\"open\""));
    println!("the shift   dana's front desk opens the store under the right shift-1");
    // ANCHOR: load
    // The front desk starts a watch again and again. The store runs one at a time, and the others wait behind it.
    let load = {
        let (desk, shift_1) = (desk.clone(), shift_1.clone());
        tokio::spawn(async move {
            loop {
                let (desk, shift_1) = (desk.clone(), shift_1.clone());
                tokio::spawn(async move { desk.call("store.watch", shift_1).await });
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    };
    // ANCHOR_END: load
    let watches = Arc::clone(&cold.watches);
    wait_until("a watch runs", || !watches.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let running = cold.watches.lock().unwrap().len();

    // ANCHOR: end
    let ended_at = wall_ms();
    ended.store(true, Ordering::SeqCst);
    say(); // at once, and then every second with the rest
    // ANCHOR_END: end
    let authority = Arc::clone(&cold.authority);
    wait_until("the watch is stopped, and that is confirmed", || {
        let stops = authority.stop_records();
        stops.len() >= running && stops.iter().all(|s| s.confirmed_ms.is_some())
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await; // the front desk keeps trying
    load.abort();

    // ANCHOR: measure
    let begun = cold.watches.lock().unwrap().clone();
    let stops = cold.authority.stop_records();
    let report = drain_report(ended_at, &begun, &stops);
    let promise = StopContract {
        continuation: Continuation::ReauthorizeAt { interval_ms: cold.authority.sweep_interval_ms() },
        cancellation_latency_ms: Some(50), // ours to say: how long this work needs to notice
        confirmation_latency_ms: Some(50), // and to be gone
    };
    let DrainBound::Bounded(bound) = promise.drain_bound(ClockModel { skew_ms: SKEW_MS }, 0) else {
        panic!("work that can be stopped has a bound");
    };
    // ANCHOR_END: measure
    let stopped = report.t_drain_confirmed_ms.expect("the watch was stopped, and that is confirmed");
    assert!(report.t_admit_ms.unwrap_or(0) <= SKEW_MS, "no watch begins after the end, but for the clocks' difference");
    assert_eq!((report.unconfirmed, stops.len()), (0, running), "each watch that ran was stopped, and that is confirmed");
    println!("the end     the office takes shift-1 back: {running} watch ran, and was stopped after {stopped} ms (to expect: {bound} ms at most)");
    let refused = desk.call("store.open", shift_1).await.expect_err("the right has ended");
    println!("afterwards  the same right opens nothing: {refused}");

    // ── a restart does not bring a right back ───────────────────────────────
    let shift_2 = desk.right("shift-2", 2);
    assert_eq!(desk.call("store.open", shift_2.clone()).await.as_deref(), Ok("\"open\""), "the right of the second round");
    // ANCHOR: epoch
    // Whoever runs the store sets a new round. Every right that the office signed for an earlier round ends with it.
    cold.authority.install_epoch_durably(3).await.expect("the new epoch is on the disk");
    // ANCHOR_END: epoch
    desk.call("store.open", shift_2.clone()).await.expect_err("a right of the round before");
    cold.agent.shutdown().await;
    let cold = store(store_port, front_port, &certs, &epochs, &office).await; // configured with epoch 1 again
    *at.lock().unwrap() = Arc::clone(&cold.agent);
    say();
    let (a, b) = (Arc::clone(&front), Arc::clone(&cold.agent));
    wait_until("the two are connected again", || a.peers().contains(b.node_id()) && !b.trusted_identity_keys(a.node_id()).is_empty()).await;
    // The old right first: a store that has seen one of the new round would refuse it for that alone.
    let mut refused = String::new();
    for _ in 0..50 {
        refused = desk.call("store.open", shift_2.clone()).await.expect_err("the restart did not bring it back");
        if refused.contains("superseded") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(refused.contains("superseded"), "refused for its round, and not because the store is not ready: {refused}");
    let (shift_3, mut new_round) = (desk.right("shift-3", 3), Err(String::new()));
    for _ in 0..50 {
        new_round = desk.call("store.open", shift_3.clone()).await;
        if new_round.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(new_round.as_deref(), Ok("\"open\""), "a right of the new round opens the store after the restart");
    println!("a restart   the store is configured with round 1 and still knows round 3: {refused}");

    // ── stopped by the one who asked ────────────────────────────────────────
    let client = reqwest::Client::new();
    let post = |who: &str, body: Value| client.post(format!("http://127.0.0.1:{http}/mcp")).bearer_auth(format!("{who}-token")).json(&body).send();
    // ANCHOR: cancel
    let count = post("dana", json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "store.count", "arguments": {}}}));
    let count = tokio::spawn(count);
    let authority = Arc::clone(&cold.authority);
    wait_until("the count runs", || authority.running_count() == 1).await;

    let stop = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 7}});
    post("eli", stop.clone()).await.expect("the front desk answers");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(cold.authority.running_count(), 1, "eli did not ask for the count, and cannot stop it");

    post("dana", stop).await.expect("the front desk answers");
    wait_until("the count is stopped", || authority.running_count() == 0).await;
    // ANCHOR_END: cancel
    let answer: Value = count.await.unwrap().expect("dana is answered").json().await.unwrap();
    assert!(answer.get("error").is_some(), "{answer}");
    println!("a cancel    eli cannot stop dana's count, and dana can: {}", answer["error"]["message"].as_str().unwrap_or(""));

    cold.agent.shutdown().await;
    front.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    println!("\nauthority_drain: PASS");
}
