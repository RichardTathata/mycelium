//! Adopter-surface X3 at the live doors: a grant-required tool is refused on silence and on a plain transition; an
//! issued grant lets the call run, is bound to its arguments at the gateway and the provider, and is on the record;
//! issuing is an action the evaluator decides; the namespace is route-owned.

use crate::agent::action_evaluator::AeEvidence;
use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
use crate::agent::gateway_authority::ExecutionAuthority;
use crate::agent::state_machine::{AgentPolicy, ExecutionState, PolicyViolation};
use crate::config::{GatewayNamedToken, TlsConfig};
use crate::knowledge::issuer::TrustedExternalIssuers;
use crate::mandate::authority::{ClockModel, ExecutionGate, FreshnessPolicy, ResourceTier};
use crate::mandate::grant::{EntitlementTable, GrantVerifier};
use crate::mandate::{PrincipalId, ResourceAuthority};
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId, ReferenceEvaluator, Rule};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

// A named token's principal is `token:{issuer}/{name}`; the node names its issuer `gw` below.
const SUPERVISOR: &str = "token:gw/alice";

/// One node that is the agent, the gateway and the provider: TLS identity (the node signs grants and possession
/// proofs), an evaluator that permits the tool under a grant and lets only the supervisor issue one, a strict
/// journal, an execution authority entitled to this node's grants, provider enforcement, and a gateway with two
/// named tokens: the supervisor's (`grant:read`, `grant:issue`) and a bystander's (`grant:read`, `grant:issue` too —
/// the policy, not the scope, decides who may grant).
async fn node(http_port: u16) -> (Arc<GossipAgent>, std::path::PathBuf, Arc<AtomicUsize>) {
    node_with(http_port, Opts::default()).await
}

/// What a test node differs in (adopter-surface X3, second PR).
#[derive(Default, Clone)]
struct Opts {
    /// Fixed ports (a restart over the same identity); fresh ones otherwise.
    gossip_port: Option<u16>,
    /// `[persistence]` under the node's directory, and the directory kept across a restart.
    persist: bool,
    /// The gate's freshness window: the sweep runs every twentieth of it (the drain bound).
    freshness_ms: Option<u64>,
    /// The tool sleeps this long before it counts — work that a revocation can stop.
    slow_ms: u64,
    /// A shared certificate directory, so two nodes trust one another; and the peers to bootstrap to.
    cert_dir: Option<std::path::PathBuf>,
    bootstrap: Vec<NodeId>,
    /// Entitle grants from every fleet member, not only this node (the agent's node in the cross-node test).
    fleet_grants: bool,
    /// `/a2a` mounted.
    #[cfg_attr(not(feature = "a2a"), allow(dead_code))]
    a2a: bool,
    /// `max_store_entries`, when set.
    cap: usize,
    /// `max_clock_drift_ms`, when set.
    drift_ms: Option<u64>,
    /// The gate's own scope has an operator, [`OPERATOR`], whose key this node trusts.
    operator: bool,
    /// The life of the grant that is issued across; and whether the issuing node's clock is moved ahead before it issues.
    ttl_secs: Option<u64>,
    moved: bool,
    /// The issuing node's own clock was ahead by this, and is right again, before it issues.
    was_ahead_ms: u64,
}

const OPERATOR: &str = "operator:acme";
fn operator_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[91u8; 32])
}

/// What any member can send: a write stamped one and a half drift bounds of `to` ahead, which moves its clock and which it does not refuse. `from` does not apply it.
fn stamp_ahead(from: &GossipAgent, key: &str, to: &GossipAgent) {
    let ahead = to.task_ctx.config.max_clock_drift_ms * 3 / 2;
    let u = crate::framing::make_gossip_update_stamped(from.node_id(), 5, Arc::from(key), bytes::Bytes::from_static(b"x"), false, mycelium_core::hlc::pack(mycelium_core::sim_seam::wall_now_ms() + ahead, 0));
    let msg = crate::framing::local_kv_wire_msg(&from.task_ctx, u);
    crate::framing::dispatch_gossip_try_send(&from.task_ctx.gossip_txs, msg, from.node_id().id_hash(), crate::framing::ForwardHint::All, &from.task_ctx.kv_state.dropped_frames);
}

/// How far the clock that orders `n`'s writes is ahead of its wall clock: what a stamp from elsewhere moves.
fn ahead_ms(n: &GossipAgent) -> u64 {
    mycelium_core::hlc::physical_ms(n.task_ctx.hlc.tick()).saturating_sub(mycelium_core::sim_seam::wall_now_ms())
}

async fn node_with(http_port: u16, opts: Opts) -> (Arc<GossipAgent>, std::path::PathBuf, Arc<AtomicUsize>) {
    let gossip_port = opts.gossip_port.unwrap_or_else(alloc_port);
    let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    if opts.gossip_port.is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.bootstrap_peers = opts.bootstrap.clone();
    cfg.reconnect_backoff_secs = 1;
    cfg.tls = Some({
        let mut tls_cfg = TlsConfig::default();
        tls_cfg.auto_cert_dir = opts.cert_dir.clone().unwrap_or_else(|| dir.join("tls"));
        tls_cfg
    });
    if opts.persist {
        use crate::config::{PersistenceConfig, SyncMode};
        cfg.persistence = Some({
            let mut persistence = PersistenceConfig::new(dir.join("persist"));
            persistence.sync_mode = SyncMode::Flush;
            persistence.snapshot_wal_threshold = 1_000;
            persistence.snapshot_interval_secs = 3_600;
            persistence
        });
    }
    cfg.max_store_entries = opts.cap;
    if let Some(ms) = opts.drift_ms {
        cfg.max_clock_drift_ms = ms;
    }
    cfg.gateway_identity_issuer = Some("gw".into());
    cfg.gateway_named_tokens = vec![
        GatewayNamedToken::new("alice", "alice-secret", vec!["grant:read".into(), "grant:issue".into(), "mcp:invoke".into()]),
        GatewayNamedToken::new("bob", "bob-secret", vec!["grant:read".into(), "grant:issue".into(), "kv:write".into()]),
    ];
    cfg.persistence.get_or_insert_with(crate::test_util::memory);
    let a = GossipAgent::new(id.clone(), cfg);
    #[cfg(feature = "a2a")]
    let a = if opts.a2a { a.with_a2a() } else { a };
    let a = Arc::new(a);
    let me = id.to_string();
    let tool = format!("tool:deploy@{me}");
    let node_principal = crate::agent::gateway_caller::node_principal(&id);
    let journal = dir.join("evidence.log");
    a.with_evidence_journal(EvidenceJournal::open(journal.clone(), EvidenceProfile::Strict).unwrap());
    a.with_action_evaluator(Arc::new(
        ReferenceEvaluator::new("rev-grant")
            .with_catalogue("cat-grant", "1")
            .map_action("tools/call", "*")
            .map_action("skill.invoke", "*")
            .allow(Rule::new("*", "skill.invoke", format!("skill:depot/dispatch@{me}")))
            .map_action("grant.issue", "*")
            // The agent (this node) may call the tool only under a grant.
            .allow(Rule::new(&node_principal, "tools/call", &tool).requiring_grant())
            // Only the supervisor may grant — or refuse — it.
            .map_action("grant.refuse", "*")
            .allow(Rule::new(SUPERVISOR, "grant.issue", &tool))
            .allow(Rule::new(SUPERVISOR, "grant.refuse", &tool))
            // The supervisor may revoke what they issued — and, in the cross-node test, grant and revoke for the
            // other node's tool (the reference evaluator matches a resource exactly or as `*`).
            .map_action("grant.revoke", "*")
            .allow(Rule::new(SUPERVISOR, "grant.revoke", &tool))
            .allow(Rule::new(SUPERVISOR, "grant.issue", "*"))
            .allow(Rule::new(SUPERVISOR, "grant.refuse", "*"))
            .allow(Rule::new(SUPERVISOR, "grant.revoke", "*")),
    ));
    let mut entitlements = EntitlementTable::new();
    entitlements.entitle_grants(PrincipalId::new(&node_principal).unwrap());
    if opts.fleet_grants {
        entitlements.entitle_grants_from_fleet();
    }
    let mut external = TrustedExternalIssuers::new();
    if opts.operator {
        entitlements.entitle("unused", PrincipalId::new(OPERATOR).unwrap());
        external.trust(crate::knowledge::IssuerId::new(OPERATOR).unwrap(), operator_key().verifying_key().to_bytes()).unwrap();
    }
    let freshness_ms = opts.freshness_ms.unwrap_or(120_000);
    let gate = ExecutionGate::strict(
        ResourceAuthority::new("unused", 1),
        ResourceTier::Serialised,
        ClockModel { skew_ms: 100 },
        FreshnessPolicy { freshness_ms, interval_ms: freshness_ms / 4, delivery_ms: freshness_ms / 12 },
    )
    .unwrap();
    a.with_execution_authority(Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(entitlements), external)));
    a.with_provider_enforcement();
    a.start().await.unwrap();
    crate::agent::grant_test_signer::register(&a, &opts.cert_dir.clone().unwrap_or_else(|| dir.join("tls")));
    let ran = Arc::new(AtomicUsize::new(0));
    let (ran2, slow_ms) = (Arc::clone(&ran), opts.slow_ms);
    let handle = a.mcp().register_mcp_tool("deploy", serde_json::json!({"type": "object"}), move |_| {
        let ran = Arc::clone(&ran2);
        async move {
            if slow_ms > 0 {
                tokio::time::sleep(Duration::from_millis(slow_ms)).await;
            }
            ran.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!("deployed"))
        }
    });
    std::mem::forget(handle);
    tokio::time::sleep(Duration::from_millis(100)).await;
    (a, journal, ran)
}

fn records(journal: &std::path::Path) -> Vec<AeEvidence> {
    crate::read_evidence_journal(journal).unwrap().iter().map(|b| serde_json::from_slice(b).unwrap()).collect()
}

async fn until(cond: impl Fn() -> bool, within: Duration) -> bool {
    let deadline = std::time::Instant::now() + within;
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    cond()
}

fn policy(window_ms: u64) -> AgentPolicy {
    AgentPolicy { require_grant_for: vec!["deploy".into()], grant_window: Some(Duration::from_millis(window_ms)), ..AgentPolicy::default() }
}

/// The block each request was named with the first time a decision was sent on it (identity-and-lifecycle I7-S), by
/// the decision route's path: a repeated decision names what the first one did.
static NAMED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, serde_json::Value>>> = std::sync::LazyLock::new(Default::default);

/// A request to the gateway as a supervisor makes it, under `token`. An unsigned issue or refusal carrying no `shown`
/// names what the supervisor read (I7-S, D4): the pending record of the path's request, the first time; the same block
/// after, so a repeated decision is answered as one.
async fn supervisor(http_port: u16, token: &str, method: reqwest::Method, path: &str, mut body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
    let decision = method == reqwest::Method::POST && path.starts_with("/gateway/grants/") && !path.ends_with("/revoke") && !path.starts_with("/gateway/grants/request");
    if decision && let Some(b) = body.as_mut().filter(|b| b.get("signed").is_none() && b.get("shown").is_none()) {
        let held = NAMED.lock().unwrap().get(&format!("{http_port}{path}")).cloned();
        let shown = match held {
            Some(s) => Some(s),
            None => {
                let (_, listed) = Box::pin(supervisor(http_port, token, reqwest::Method::GET, "/gateway/grants/pending", None)).await;
                let request = path.rsplit('/').next().unwrap_or_default();
                listed["pending"].as_array().and_then(|rows| rows.iter().find(|r| r["request"].as_str() == Some(request))).and_then(crate::Shown::from_record).map(|s| serde_json::to_value(s).unwrap())
            }
        };
        if let Some(s) = shown {
            NAMED.lock().unwrap().insert(format!("{http_port}{path}"), s.clone());
            b["shown"] = s;
        }
    }
    // Then signed, as the supervisor the bearer names (§9 O6).
    if let Some(name) = token.strip_suffix("-secret")
        && method == reqwest::Method::POST
    {
        crate::agent::grant_test_signer::sign_body(http_port, name, path, &mut body).await;
    }
    let mut req = reqwest::Client::new().request(method, format!("http://127.0.0.1:{http_port}{path}")).bearer_auth(token);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.expect("gateway");
    (resp.status().as_u16(), resp.json().await.unwrap_or(serde_json::Value::Null))
}

/// **A grant request the store refuses fails at once, by name** (ER43's review, M2). The state machine wrote the
/// request record and discarded what the store answered, so at the live-entry cap no request stood for a supervisor
/// to answer and the agent waited out its whole window to be told no grant was presented. Seen failing first on #863's
/// head: the refusal came after the 3 s window, naming no store.
#[tokio::test]
async fn a_grant_request_the_store_refuses_fails_at_once_naming_store_full() {
    const CAP: usize = 1_000_000;
    let http_port = alloc_port();
    let (a, _journal, ran) = node_with(http_port, Opts { cap: CAP, ..Opts::default() }).await;
    let sm = a.agent_state_machine(policy(3_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let live = a.task_ctx.kv_state.live_count.swap(CAP, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let err = sm.transition_invoking("deploy", &serde_json::json!({"env": "prod"})).await.unwrap_err();
    let took = started.elapsed();
    a.task_ctx.kv_state.live_count.store(live, Ordering::SeqCst);
    a.shutdown().await;
    assert!(matches!(&err, PolicyViolation::GrantNotPresented(m) if m.contains("store_full")), "{err}");
    assert!(took < Duration::from_millis(1_500), "the agent waited {took:?} for a request that was never written");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

/// **An agent's grant request for an over-long tool name is refused at once, by name, and counted** (#1089). A
/// decision names the tool twice, so a request for a name near 32 KiB could only be answered by a decision the decision
/// routes refuse `413`; the agent wrote it anyway and waited out its window. Now nothing is written and the refusal
/// names the bound, the name itself cut (a multi-byte name, so the cut falls inside a char). Seen failing first on
/// unfixed main: the request was written and the window waited out, ending "no grant presented" without the code.
#[tokio::test]
async fn an_agent_grant_request_for_an_over_long_tool_name_is_refused_at_once_naming_it() {
    use crate::agent::state_machine::MAX_GRANT_TOOL_NAME_BYTES;
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let long = "€".repeat(MAX_GRANT_TOOL_NAME_BYTES / 3 + 1);
    assert!(long.len() > MAX_GRANT_TOOL_NAME_BYTES);
    let sm = a.agent_state_machine(AgentPolicy { require_grant_for: vec![long.clone()], ..policy(3_000) });
    sm.transition(ExecutionState::Planning).await.unwrap();
    let started = std::time::Instant::now();
    let err = sm.transition_invoking(&long, &serde_json::json!({})).await.unwrap_err();
    let took = started.elapsed();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let recs = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("grant/{agent_principal}/"));
    let counted = a.task_ctx.grant_request_refusals.tool_name_too_long.load(Ordering::Relaxed);
    let (_, stats) = supervisor(http_port, "alice-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let PolicyViolation::GrantNotPresented(m) = &err else { panic!("{err}") };
    assert!(m.contains("tool_name_too_long") && m.contains(&format!("at most {MAX_GRANT_TOOL_NAME_BYTES} bytes")), "named: {m}");
    assert!(m.len() < 512, "the name is cut, not echoed whole: {} bytes", m.len());
    assert!(recs.is_empty(), "no request was written: {recs:?}");
    assert!(took < Duration::from_millis(1_500), "the agent waited {took:?} for a request it should not have written");
    assert_eq!(sm.state(), ExecutionState::Planning);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    assert_eq!(counted, 1, "the refusal is counted");
    assert_eq!(stats["grant_requests_refused"]["tool_name_too_long"], 1, "and on /stats: {stats}");
    assert_eq!(stats["grant_requests_refused"]["store_full"], 0, "{stats}");
}

/// **The name check comes first** (#1089's review, L1): an over-long name with arguments holding an integer a grant
/// cannot bind is refused `tool_name_too_long`, the name cut — not the unsafe-integer refusal echoing the name whole.
/// Seen failing first with the name check below the integer check: a `GrantRefused` of over 32 KiB.
#[tokio::test]
async fn an_over_long_tool_name_is_refused_before_any_check_that_would_echo_it() {
    let http_port = alloc_port();
    let (a, _journal, _ran) = node(http_port).await;
    let long = "t".repeat(32 * 1024);
    let sm = a.agent_state_machine(AgentPolicy { require_grant_for: vec![long.clone()], ..policy(3_000) });
    sm.transition(ExecutionState::Planning).await.unwrap();
    let err = sm.transition_invoking(&long, &serde_json::json!({"n": 9_007_199_254_740_993u64})).await.unwrap_err();
    a.shutdown().await;
    let m = err.to_string();
    assert!(matches!(&err, PolicyViolation::GrantNotPresented(m) if m.contains("tool_name_too_long")), "the name check first: {} bytes", m.len());
    assert!(m.len() < 512, "the name is cut, not echoed whole: {} bytes", m.len());
}

/// **At the bound, a request is written and its decision is answered, not refused `413`** (#1089). The worst case: a
/// name of exactly [`MAX_GRANT_TOOL_NAME_BYTES`] control characters, each escaped six-fold in JSON, named by the
/// supervisor's decision in its block and its resource. The decision route answers it, so the bound keeps every
/// decision under the routes' body limit; the shared check lets the name through at the agent and refuses one more.
#[tokio::test]
async fn an_agent_grant_request_at_the_tool_name_bound_is_written_and_answerable() {
    use crate::agent::state_machine::{grant_tool_name_too_long, MAX_GRANT_TOOL_NAME_BYTES};
    let at = "\u{1}".repeat(MAX_GRANT_TOOL_NAME_BYTES);
    assert!(grant_tool_name_too_long(&at).is_none() && grant_tool_name_too_long(&format!("{at}x")).is_some(), "one check, one bound");
    let http_port = alloc_port();
    let (a, _journal, _ran) = node(http_port).await;
    let sm = a.agent_state_machine(AgentPolicy { require_grant_for: vec![at.clone()], ..policy(10_000) });
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let (sm2, at2) = (Arc::clone(&sm), at.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking(&at2, &serde_json::json!({})).await });
    let prefix = format!("grant/{agent_principal}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await, "the request is written");
    let recs = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix);
    let rec: serde_json::Value = serde_json::from_slice(&recs[0].1).unwrap();
    let request = rec["request"].as_str().unwrap().to_string();
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "issue", "ttl_secs": 60}))).await;
    let answered = waiting.await.unwrap();
    a.shutdown().await;
    assert_eq!(rec["tool"].as_str(), Some(at.as_str()));
    assert_ne!(status, 413, "a decision on a request at the bound fits the decision route's body limit: {body}");
    assert_eq!(status, 200, "{body}");
    assert!(answered.is_ok(), "the agent's wait was answered: {answered:?}");
}

/// **Silence refuses, never proceeds** — and a plain `transition` to a grant-required tool is refused outright, since
/// it carries no arguments to bind. The request record is written under the route-owned namespace with the digest,
/// the rendering and the expiry; the supervisor's list shows it while it stands and not after.
#[tokio::test]
async fn silence_refuses_and_a_plain_transition_to_a_grant_tool_is_refused() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(400));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let err = sm.transition(ExecutionState::Invoking { tool: "deploy".into() }).await.unwrap_err();
    assert!(matches!(err, PolicyViolation::GrantNotPresented(_)), "{err}");
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let started = std::time::Instant::now();
    let err = sm.transition_invoking("deploy", &args).await.unwrap_err();
    assert!(matches!(err, PolicyViolation::GrantNotPresented(_)), "{err}");
    assert!(started.elapsed() >= Duration::from_millis(350), "the window was waited out");
    assert_eq!(sm.state(), ExecutionState::Planning, "the transition never committed");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    // The record: under grant/{agent}/{request}, with the digest and a rendering a human reads.
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let recs = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("grant/{agent_principal}/"));
    assert_eq!(recs.len(), 1, "one request record: {recs:?}");
    let rec: serde_json::Value = serde_json::from_slice(&recs[0].1).unwrap();
    assert_eq!(rec["tool"], "deploy");
    assert_eq!(rec["arguments"], args);
    assert_eq!(rec["arguments_digest"].as_str().unwrap().len(), 64);
    // Expired now: the supervisor's list does not show it.
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["pending"].as_array().unwrap().len(), 0, "an expired request is not pending: {body}");
    a.shutdown().await;
}

/// **An issued grant lets the call run, bound to its arguments.** The agent asks; the supervisor sees the request,
/// issues; the agent's wait verifies the grant with this node's authority and commits `Invoking`; the grant presented
/// on `/mcp` is established at the gateway and at the provider, and both records carry its hash. The same grant
/// presented for other arguments is refused by name at the gateway, and the tool does not run.
#[tokio::test]
async fn an_issued_grant_lets_the_call_run_and_binds_it_to_its_arguments() {
    let http_port = alloc_port();
    let (a, journal, ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    // The agent waits in the background; the supervisor answers.
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let prefix = format!("grant/{agent_principal}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await, "the request is written");
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    assert_eq!(status, 200);
    let pending = body["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{body}");
    let request = pending[0]["request"].as_str().unwrap().to_string();
    assert_eq!(pending[0]["arguments"], args, "a human reads the arguments");
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "issue", "ttl_secs": 60}))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["local_durability"].as_str().map(|_| true), Some(true), "the receipt names its rung: {body}");
    let mandate_json = waiting.await.unwrap().expect("the grant verified at the agent").expect("a grant-required tool returns its grant");
    let presented: crate::agent::gateway_authority::PresentedMandate = serde_json::from_value(mandate_json.clone()).unwrap();
    assert_eq!(sm.state(), ExecutionState::Invoking { tool: "deploy".into() });
    assert!(presented.grant.mandate.is_grant());
    // Answered: no longer pending; answering again is a conflict.
    let (_, body) = supervisor(http_port, "alice-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    assert_eq!(body["pending"].as_array().unwrap().len(), 0);
    let (status, _) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 409);

    // The call, with the grant presented: permitted at the gateway and at the provider, the hash on both records.
    // The grant's holder is the node, so the call is the agent's own — a member's direct call carrying the grant in its
    // caller envelope (`rpc_call_with_mandate`), the door the bypass matrix names; the provider verifies it there.
    let resource = format!("tool:deploy@{}", a.node_id());
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": args}}).to_string();
    let reply = a.service().rpc_call_with_mandate(a.node_id().clone(), "mcp.invoke", payload.into_bytes(), &mandate_json, &resource, Duration::from_secs(5)).await.unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert!(until(|| records(&journal).iter().any(|r| r.enforcement_point == "provider"), Duration::from_secs(5)).await);
    let grant_hash = crate::agent::action_evaluator::hex32(&presented.grant.mandate.digest());
    let provider: Vec<_> = records(&journal).into_iter().filter(|r| r.enforcement_point == "provider").collect();
    assert!(provider.iter().any(|r| r.mandate_digest.as_deref() == Some(grant_hash.as_str())), "the grant's hash is on the record: {provider:?}");
    // Other arguments under the same grant: refused by name, the tool does not run.
    let other = serde_json::json!({"env": "prod", "replicas": 300});
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "deploy", "arguments": other}}).to_string();
    let reply = a.service().rpc_call_with_mandate(a.node_id().clone(), "mcp.invoke", payload.into_bytes(), &mandate_json, &resource, Duration::from_secs(5)).await.unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply.get("error").is_some(), "{reply}");
    assert!(reply["error"]["message"].as_str().unwrap_or("").contains("bound to arguments"), "{reply}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the tool did not run for other arguments");
    a.shutdown().await;
}

/// **Issuing — and refusing — is an action the evaluator decides; the namespace is route-owned.** A bystander
/// holding `grant:issue` is refused by policy (403, `authority_not_established`: no allowance names them) for issuing
/// and for refusing, and nothing is written; a refusal by the supervisor reaches the agent as `GrantRefused` with the
/// reason; the raw KV route refuses a write under `grant/` (403 `protected_key`); an agent on another node is
/// refused `not_this_node` until the second PR carried grants across nodes (now `not_a_member`, for a non-member only).
#[tokio::test]
async fn issuing_is_an_action_the_evaluator_decides_and_the_namespace_is_route_owned() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let (sm2, args) = (Arc::clone(&sm), serde_json::json!({"env": "prod"}));
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args).await });
    let prefix = format!("grant/{agent_principal}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await);
    let (_, body) = supervisor(http_port, "bob-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    let request = body["pending"][0]["request"].as_str().unwrap().to_string();
    // The bystander may read, and holds grant:issue — the policy still says no.
    let (status, body) = supervisor(http_port, "bob-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 403, "{body}");
    // A default-deny evaluator with no allowance for the bystander answers *not established* — the honest word for an
    // approver the policy never named — never a permit.
    assert_eq!(body["error"], "authority_not_established", "{body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{request}/issued")).is_none(), "nothing issued");
    let (status, body) = supervisor(http_port, "bob-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "refuse", "reason": "no"}))).await;
    assert_eq!((status, body["error"].as_str()), (403, Some("authority_not_established")), "a bystander cannot refuse either: {body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{request}/refused")).is_none(), "nothing refused");
    // An agent on a node this one holds no key of is no member's: refused by name (a member's agent is served since
    // the second PR, `a_grant_is_issued_at_one_node_for_an_agent_on_another_and_revoked_there`).
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/node:127.0.0.1:1/{request}"), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!((status, body["error"].as_str()), (409, Some("not_a_member")), "{body}");
    // The raw KV route cannot forge an answer.
    let (status, body) = supervisor(http_port, "bob-secret", reqwest::Method::POST, "/gateway/kv", Some(serde_json::json!({"key": format!("grant/{agent_principal}/{request}/issued"), "value_b64": ""}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "protected_key", "{body}");
    // Nor a `call:` mandate's checkpoint (identity-and-lifecycle I4): the family is its issuing gateway's. The raw
    // doors share one check (`refuse_protected_key`); this is the write.
    let call_key = format!("call/{agent_principal}/c1/checkpoint");
    let (status, body) = supervisor(http_port, "bob-secret", reqwest::Method::POST, "/gateway/kv", Some(serde_json::json!({"key": call_key, "value_b64": ""}))).await;
    assert_eq!((status, body["error"].as_str()), (403, Some("protected_key")), "{body}");
    assert!(body["message"].as_str().is_some_and(|m| m.contains("call/")), "the refusal names the family: {body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &call_key).is_none(), "nothing was written");
    // The supervisor refuses, with a reason the agent sees.
    let (status, _) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "refuse", "reason": "not during the freeze"}))).await;
    assert_eq!(status, 200);
    let err = waiting.await.unwrap().unwrap_err();
    assert!(matches!(&err, PolicyViolation::GrantRefused(why) if why.contains("not during the freeze") && why.contains("token:gw/alice")), "{err}");
    assert_eq!(sm.state(), ExecutionState::Planning);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    a.shutdown().await;
}

/// The grant and its request for a tool call, as a test gets them: the agent asks in the background, the supervisor
/// issues at `http_port`, the agent's wait returns the presented grant.
async fn granted(a: &Arc<GossipAgent>, http_port: u16, sm: &Arc<crate::agent::state_machine::AgentStateMachine>, args: &serde_json::Value) -> (serde_json::Value, String) {
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let (sm2, args2) = (Arc::clone(sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let request = issue_pending(Arc::clone(a), http_port, agent_principal).await;
    let mandate = waiting.await.unwrap().expect("the grant verified at the agent").expect("a grant-required tool returns its grant");
    (mandate, request)
}

/// One `tools/call` under a presented grant at a door: a member's direct call (the provider alone) or `POST /mcp`
/// (the gateway, then the provider). `Ok` is the tool's answer; `Err` the refusal's text.
async fn call_deploy(a: &Arc<GossipAgent>, http_port: Option<u16>, mandate: &serde_json::Value, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let resource = format!("tool:deploy@{}", a.node_id());
    match http_port {
        None => {
            let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": args}}).to_string();
            let reply = a.service().rpc_call_with_mandate(a.node_id().clone(), "mcp.invoke", payload.into_bytes(), mandate, &resource, Duration::from_secs(10)).await.map_err(|e| e.to_string())?;
            let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
            match reply.get("error") { Some(e) => Err(e.to_string()), None => Ok(reply["result"].clone()) }
        }
        Some(port) => {
            let body = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": args, "_meta": {"mandate": mandate}}});
            let resp = reqwest::Client::new().post(format!("http://127.0.0.1:{port}/mcp")).bearer_auth("alice-secret").json(&body).send().await.map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            let reply: serde_json::Value = resp.json().await.unwrap_or_default();
            if status != 200 || reply.get("error").is_some() { Err(format!("{status} {reply}")) } else { Ok(reply["result"].clone()) }
        }
    }
}

/// **A grant admits one call at each door** (the second PR). The grant the agent's wait returned is presented twice
/// on a member's direct call: the first runs the tool, the second is refused `GrantUsed` at the provider and the tool
/// does not run again; the marker under the request names the door. The gateway's door is the same claim in the same
/// preflight under its own tag (a node-held grant is presented by the node, so the provider is the door it reaches;
/// a client-held grant at `/mcp` claims `used/gateway` the same way). Seen failing first: before the claim, the
/// second direct call ran the tool a second time under one approval.
#[tokio::test]
async fn a_grant_admits_one_call_at_each_door() {
    let http_port = alloc_port();
    let (a, journal, ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (mandate, request) = granted(&a, http_port, &sm, &args).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    assert!(call_deploy(&a, None, &mandate, &args).await.is_ok());
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    let again = call_deploy(&a, None, &mandate, &args).await.unwrap_err();
    assert!(again.contains("already used at provider"), "the second direct call is refused by name: {again}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the tool did not run twice under one grant");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{request}/used/provider")).is_some(), "the provider's marker");
    // The marker alone refuses too: a restart forgets the authority's set, not the WAL — the authority's set is cleared
    // by a fresh authority in the restart test; here the marker is read first, as the preflight does.
    let third = call_deploy(&a, None, &mandate, &args).await.unwrap_err();
    assert!(third.contains("already used at provider"), "{third}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    // The refusals are **denials**, sealed into the audit chain — exactly the records `prove_denials`
    // (mycelium-guardrails) reconstructs a refused grant from: the sealed reference names the operation, and the
    // evidence record it cites carries the reason.
    #[cfg(feature = "compliance")]
    {
        a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
        let denied: Vec<String> = a.audit_stream(a.node_id()).into_iter()
            .filter(|r| r.record.action == crate::AuditAction::Invoke && r.record.outcome == crate::AuditOutcome::Denied && r.record.principal == agent_principal)
            .filter_map(|r| serde_json::from_str::<serde_json::Value>(r.record.detail.as_deref()?).ok()?["operation_id"].as_str().map(str::to_string))
            .collect();
        assert!(!denied.is_empty(), "a sealed denial for the agent");
        let evidence = records(&journal);
        assert!(denied.iter().any(|op| evidence.iter().any(|e| e.operation_id == *op && e.reason.contains("already used"))), "the sealed denial's evidence record names the used grant: {denied:?}");
    }
    a.shutdown().await;
}

/// **A revoked grant is refused at every door, and stops work already admitted under it** (the second PR). A slow
/// tool is called under a grant; the supervisor revokes at the issuing node; the authority's sweep — judging a
/// grant by its issuer's checkpoint, not the resource gate — cancels the running call within the drain bound, the
/// tool never counts, a stop is recorded. A second grant, revoked before use, is refused `revoked` on a member's
/// direct call (the door a node-held grant reaches; `/mcp` refuses a node's grant to a bearer client as not the
/// holder's, before revocation is asked) and the raw RPC route refuses the protected kind; the tool count does not
/// move. The provider's denials are sealed into the audit chain, which is what `prove_denials` reconstructs from.
/// Seen failing first: the sweep cancelled granted work at its first tick, revoked or not (the resource gate's scope
/// rule).
#[tokio::test]
async fn a_revoked_grant_is_refused_at_every_door_and_stops_admitted_work() {
    let http_port = alloc_port();
    let (a, journal, ran) = node_with(http_port, Opts { freshness_ms: Some(2_000), slow_ms: 3_000, ..Opts::default() }).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (mandate, request) = granted(&a, http_port, &sm, &args).await;
    // The slow call starts under the grant; the grant is revoked while it runs.
    let (a2, m2, args2) = (Arc::clone(&a), mandate.clone(), args.clone());
    let running = tokio::spawn(async move { call_deploy(&a2, None, &m2, &args2).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Still running at the revocation: the sweep has ticked three or four times and left granted work alone (the
    // defect this test found: the resource gate's scope rule cancelled it at the first tick).
    assert!(!running.is_finished(), "the granted call was stopped before anything revoked it");
    let started = std::time::Instant::now();
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}/revoke"), Some(serde_json::json!({"reason": "freeze"}))).await;
    assert_eq!(status, 200, "{body}");
    let outcome = running.await.unwrap();
    let stopped_after = started.elapsed();
    assert!(outcome.is_err(), "the admitted call was stopped, not completed: {outcome:?}");
    assert!(stopped_after < Duration::from_millis(1_500), "stopped within the drain bound (sweep every 100 ms, plus the handler's own stop): {stopped_after:?}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the tool never counted: it was cancelled before its sleep ended");
    let authority = a.task_ctx.execution_authority.get().unwrap();
    assert!(!authority.stop_records().is_empty(), "the stop is recorded for T_drain");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{request}/revoked")).is_some(), "at a key of its own too");
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}/revoke"), None).await;
    assert_eq!((status, body["error"].as_str()), (409, Some("already_revoked")), "{body}");
    // A second grant, revoked before it is used: every door refuses it as revoked.
    sm.transition(ExecutionState::Planning).await.ok();
    let (grant2, request2) = granted(&a, http_port, &sm, &args).await;
    let (status, _) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request2}/revoke"), None).await;
    assert_eq!(status, 200);
    let direct = call_deploy(&a, None, &grant2, &args).await.unwrap_err();
    assert!(direct.contains("revoked"), "the provider: {direct}");
    // A bearer presenting the node's grant at /mcp is refused before revocation is asked: the grant is not theirs.
    let gateway = call_deploy(&a, Some(http_port), &grant2, &args).await.unwrap_err();
    assert!(!gateway.contains("deployed"), "{gateway}");
    let raw = reqwest::Client::new().post(format!("http://127.0.0.1:{http_port}/gateway/rpc/call")).bearer_auth("bob-secret")
        .json(&serde_json::json!({"target": a.node_id().to_string(), "method": "mcp.invoke", "payload_b64": "e30=", "timeout_secs": 2})).send().await.unwrap();
    assert_eq!(raw.status().as_u16(), 403, "the raw route refuses the protected kind whatever is carried");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "no door ran the tool");
    // A bystander may not revoke: the evaluator decides, as for issuing.
    sm.transition(ExecutionState::Planning).await.ok();
    let (_, request3) = granted(&a, http_port, &sm, &args).await;
    let (status, body) = supervisor(http_port, "bob-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request3}/revoke"), None).await;
    assert_eq!(status, 403, "{body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{request3}/checkpoint")).is_none_or(|b| !String::from_utf8_lossy(&b).contains(r#""seq":2"#)));
    // A revoked grant is *authority not established* — the AE vocabulary for revocation, as for any revoked mandate —
    // sealed into the audit chain as an error outcome, not a denial; `prove_denials` lists denials (a used or
    // mis-bound grant, the test above), not this. Stated on the feature page.
    #[cfg(feature = "compliance")]
    {
        a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
        let errored: Vec<String> = a.audit_stream(a.node_id()).into_iter()
            .filter(|r| r.record.action == crate::AuditAction::Invoke && r.record.outcome == crate::AuditOutcome::Error && r.record.principal == agent_principal)
            .filter_map(|r| serde_json::from_str::<serde_json::Value>(r.record.detail.as_deref()?).ok()?["operation_id"].as_str().map(str::to_string))
            .collect();
        let evidence = records(&journal);
        // The record is *indeterminate* and names the grant (its hash); the standing's own words ("the grant is
        // revoked") are in the door's answer (asserted above) and in the decision's missing facts, which the evidence
        // record does not carry — a legibility gap recorded on the feature page and the plan row, not closed here.
        let grant2_hash = crate::agent::action_evaluator::hex32(&serde_json::from_value::<crate::agent::gateway_authority::PresentedMandate>(grant2.clone()).unwrap().grant.mandate.digest());
        let indeterminate = |e: &AeEvidence| e.decision == crate::agent::action_evaluator::DecisionKind::Indeterminate && e.mandate_digest.as_deref() == Some(grant2_hash.as_str());
        assert!(errored.iter().any(|op| evidence.iter().any(|e| e.operation_id == *op && indeterminate(e))), "the revoked call sealed as not established, its record indeterminate with the grant's hash: {:?}", evidence.iter().filter(|e| errored.contains(&e.operation_id)).map(|e| (e.decision, e.reason.clone(), e.mandate_digest.clone())).collect::<Vec<_>>());
    }
    a.shutdown().await;
}

/// **A grant revoked between the provider's preflight and its registration refuses the call** (the check-then-act
/// window at the provider, `admit_after`). The provider's preflight finds the grant established and permits; the call
/// is held there by a test hook while the supervisor revokes; then the re-assessment that registers the running work
/// finds the grant revoked. The call is refused as authority not established, `detail` `mandate_lapsed_before_run`, the
/// tool does not run, and the provider's journal records that nothing ran (`Execution::None`). Seen failing
/// first: with the refusal taken out (the code before this fix), the re-assessment's non-established answer only
/// skipped the registration, and the tool ran unregistered under the revoked grant, where no sweep could stop it.
#[tokio::test]
async fn a_grant_revoked_between_the_preflight_and_the_registration_refuses_the_call() {
    use crate::agent::provider_enforcement::test_hooks::PAUSE;
    let http_port = alloc_port();
    let (a, journal, ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (mandate, request) = granted(&a, http_port, &sm, &args).await;
    let (reached, resume) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()));
    PAUSE.pin().insert(a.node_id().to_string(), (Arc::clone(&reached), Arc::clone(&resume)));
    let (a2, m2, args2) = (Arc::clone(&a), mandate.clone(), args.clone());
    let call = tokio::spawn(async move { call_deploy(&a2, None, &m2, &args2).await });
    // The preflight has permitted (the hook sits after it); the grant is revoked in the window.
    tokio::time::timeout(Duration::from_secs(10), reached.notified()).await.expect("the call reached the window after its preflight");
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}/revoke"), Some(serde_json::json!({"reason": "freeze"}))).await;
    assert_eq!(status, 200, "{body}");
    resume.notify_one();
    let outcome = call.await.unwrap();
    let err = outcome.expect_err("the call under the revoked grant is refused, not run unregistered");
    // The shape: the JSON-RPC error a client classifies — *authority not established*, the family a revocation refused
    // at the preflight is in (both SDKs read `data.reason`), with the window named in `detail`.
    let error: serde_json::Value = serde_json::from_str(&err).unwrap_or_else(|_| panic!("a JSON-RPC error object: {err}"));
    assert_eq!(error["code"], -32031, "{error}");
    assert_eq!(error["data"]["reason"], "authority_not_established", "{error}");
    assert_eq!(error["data"]["detail"], "mandate_lapsed_before_run", "{error}");
    assert!(error["data"]["found"].as_str().is_some_and(|f| f.contains("revoked")), "what the re-assessment found: {error}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the tool did not run");
    // The provider's journal: the permit (`Attempted`), then an execution record for the same attempt saying nothing ran.
    a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
    let evidence = records(&journal);
    let at_provider = |e: &&AeEvidence| e.enforcement_point == crate::agent::provider_enforcement::ENFORCEMENT_POINT_PROVIDER;
    let none = evidence.iter().filter(at_provider)
        .find(|e| e.kind == crate::agent::action_evaluator::RecordKind::Execution && e.execution == crate::agent::action_evaluator::Execution::None)
        .unwrap_or_else(|| panic!("an execution record saying nothing ran: {:?}", evidence.iter().map(|e| (&e.enforcement_point, e.kind, e.execution)).collect::<Vec<_>>()));
    assert!(evidence.iter().filter(at_provider).any(|e| e.kind == crate::agent::action_evaluator::RecordKind::Decided
        && e.attempt_id == none.attempt_id && e.execution == crate::agent::action_evaluator::Execution::Attempted), "it cites the permit's attempt");
    a.shutdown().await;
}

/// **A permit the cohort budget then refuses is on the record as nothing ran** (#735's confirm round). The provider's
/// preflight permits a call under a grant; the budget's one undeclared place is held, so `admit_after` refuses
/// `at_capacity`. The provider's journal holds the permit (`Attempted`) and, for the same attempt, `Execution::None`.
/// Seen failing first: before the record, the journal held the permit alone, `Attempted` for work that never ran.
#[tokio::test]
async fn a_permit_the_cohort_budget_refuses_is_recorded_as_nothing_ran() {
    use crate::knowledge::cohort::CohortView;
    use crate::knowledge::cohort_budget::CohortBudget;
    let http_port = alloc_port();
    let (a, journal, ran) = node(http_port).await;
    a.with_cohort_budget(CohortBudget::new(1, 1), CohortView::trusting([]), TrustedExternalIssuers::new());
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (mandate, _request) = granted(&a, http_port, &sm, &args).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let _held = crate::agent::provider_enforcement::test_hold_place(&a.task_ctx, &agent_principal).expect("the one place");
    let err = call_deploy(&a, None, &mandate, &args).await.expect_err("the budget is full");
    assert!(err.contains("at_capacity"), "{err}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the tool did not run");
    a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
    let evidence = records(&journal);
    let at_provider = |e: &&AeEvidence| e.enforcement_point == crate::agent::provider_enforcement::ENFORCEMENT_POINT_PROVIDER;
    let permit = evidence.iter().filter(at_provider)
        .find(|e| e.kind == crate::agent::action_evaluator::RecordKind::Decided && e.execution == crate::agent::action_evaluator::Execution::Attempted)
        .expect("the provider's permit");
    assert!(evidence.iter().filter(at_provider).any(|e| e.kind == crate::agent::action_evaluator::RecordKind::Execution
        && e.execution == crate::agent::action_evaluator::Execution::None && e.attempt_id == permit.attempt_id),
        "an execution record for the permit's attempt saying nothing ran: {:?}", evidence.iter().map(|e| (&e.enforcement_point, e.kind, e.execution)).collect::<Vec<_>>());
    a.shutdown().await;
}

/// **A grant is issued at one node for an agent on another, and revoked there** (the second PR). Node A is the
/// supervisor's gateway; node B runs the agent, entitles grants from the fleet, and trusts A's key as a member's.
/// B's agent asks; A's pending list shows the request by gossip; the supervisor issues at A; B's wait reads A's
/// grant and A's checkpoint from the KV, verifies both against A's member key, and runs the call at B. A second
/// request, issued and then revoked at A: B's authority is fed the revoking checkpoint, and the agent's wait refuses
/// `GrantRefused … revoked`. Revoking at B is refused `not_the_issuer`.
#[tokio::test]
async fn a_grant_is_issued_at_one_node_for_an_agent_on_another_and_revoked_there() {
    let (http_a, http_b) = (alloc_port(), alloc_port());
    let cert_dir = std::env::temp_dir().join(format!("x3-grant-fleet-{http_a}"));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let (a, _ja, _ran_a) = node_with(http_a, Opts { cert_dir: Some(cert_dir.clone()), ..Opts::default() }).await;
    let (b, _jb, ran_b) = node_with(http_b, Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![a.node_id().clone()], fleet_grants: true, ..Opts::default() }).await;
    let knows = |x: &GossipAgent, n: &NodeId| x.task_ctx.peer_keys.pin().get(n).is_some_and(|k| !k.is_empty());
    assert!(until(|| knows(&a, b.node_id()) && knows(&b, a.node_id()), Duration::from_secs(15)).await, "the two nodes learned each other's keys");
    let sm = b.agent_state_machine(policy(15_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_b = crate::agent::gateway_caller::node_principal(b.node_id());
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    // The request reaches A by gossip. A cannot vouch for an earlier process and did not mint it, so its start fence
    // refuses the supervisor's issue until the drift bound after its start (§249, §259); then it is issued.
    let at_a = format!("grant/{agent_b}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &at_a).is_empty(), Duration::from_secs(10)).await, "B's request reached A");
    let standing = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &at_a)[0].0.to_string();
    let (status, fenced) = supervisor(http_a, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{}", &standing[at_a.len()..]), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!((status, fenced["error"].as_str()), (409, Some("decision_predates_start")), "{fenced}");
    crate::agent::grant_test_signer::past_the_start_fence(http_a);
    let request = issue_pending(Arc::clone(&a), http_a, agent_b.clone()).await;
    let mandate = waiting.await.unwrap().expect("B's agent verified A's grant").expect("a grant");
    assert_eq!(sm.state(), ExecutionState::Invoking { tool: "deploy".into() });
    assert!(call_deploy(&b, None, &mandate, &args).await.is_ok(), "the call runs at B under A's grant");
    assert_eq!(ran_b.load(Ordering::SeqCst), 1);
    // Revoking at B: not the issuer.
    let (status, body) = supervisor(http_b, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{request}/revoke"), None).await;
    assert_eq!((status, body["error"].as_str()), (409, Some("not_the_issuer")), "{body}");
    // A second request: issued at A, revoked at A before B's wait reads it — B's authority is fed the revocation.
    sm.transition(ExecutionState::Planning).await.ok();
    let b_kv = Arc::clone(&b);
    let (sm3, args3) = (Arc::clone(&sm), args.clone());
    // Hold the agent's wait until the revocation has landed: the issue and the revoke are written at A back to back.
    let waiting = tokio::spawn(async move { sm3.transition_invoking("deploy", &args3).await });
    let prefix = format!("grant/{agent_b}/");
    let a_kv = Arc::clone(&a);
    let fresh = move || {
        let entries = crate::store::scan_kv_prefix(&a_kv.task_ctx.kv_state, &prefix);
        entries.iter().find_map(|(k, _)| {
            let rest = k.strip_prefix(prefix.as_str())?;
            if rest.contains('/') || rest == request.as_str() { return None; }
            Some(rest.to_string())
        })
    };
    assert!(until(|| fresh().is_some(), Duration::from_secs(10)).await, "B's second request reached A");
    let request2 = fresh().unwrap();
    // Issue and revoke at A in one breath: B's wait may see the grant first and the revocation a moment later, or
    // both at once; either way the outcome below is a refusal, because B's door re-feeds the checkpoint on every
    // assessment and the agent's wait checks the standing before it commits.
    let (status, body) = supervisor(http_a, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{request2}"), Some(serde_json::json!({"decision": "issue", "ttl_secs": 60}))).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = supervisor(http_a, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{request2}/revoke"), Some(serde_json::json!({"reason": "freeze"}))).await;
    assert_eq!(status, 200, "{body}");
    let outcome = waiting.await.unwrap();
    match outcome {
        Err(PolicyViolation::GrantRefused(why)) => assert!(why.contains("revoked"), "{why}"),
        Ok(Some(m)) => {
            // The wait read the grant before the revocation reached B: the doors refuse it once the checkpoint lands.
            assert!(until(|| mycelium_core::ops::kv_get(&b_kv.task_ctx, &format!("grant/{agent_b}/{request2}/checkpoint")).is_some_and(|b| String::from_utf8_lossy(&b).contains(r#""seq":2"#)), Duration::from_secs(10)).await);
            let err = call_deploy(&b_kv, None, &m, &args).await.unwrap_err();
            assert!(err.contains("revoked"), "the revocation reached B's authority: {err}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(ran_b.load(Ordering::SeqCst), 1, "the revoked grant ran nothing");
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
}

/// A supervisor's gateway A and an agent's node B that takes A's grants, with one grant issued at A for a call at B, not yet made.
struct GrantedAcross {
    a: Arc<GossipAgent>,
    b: Arc<GossipAgent>,
    ran_at_b: Arc<AtomicUsize>,
    http: [u16; 2],
    opts: [Opts; 2],
    cert_dir: std::path::PathBuf,
    /// The grant's key, `grant/{agent}/{request}`, and what B presents.
    key: String,
    mandate: serde_json::Value,
    /// Just before the grant was issued.
    issued: std::time::Instant,
}

/// What a member writes at the grant's revocation key: something, or a deletion.
const JUNK: Option<&[u8]> = Some(b"{}");
const DELETED: Option<&[u8]> = None;

impl GrantedAcross {
    async fn up() -> Self {
        Self::up_with(0).await
    }
    /// `cap_at_b`: B's `max_store_entries`.
    async fn up_with(cap_at_b: usize) -> Self {
        Self::up_as(|_, b| b.cap = cap_at_b).await
    }
    /// `differ`: what A and B differ in.
    async fn up_as(differ: impl Fn(&mut Opts, &mut Opts)) -> Self {
        let http = [alloc_port(), alloc_port()];
        let cert_dir = std::env::temp_dir().join(format!("x3-grant-unstoppable-{}", http[0]));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let opts = |bootstrap| {
            let port = alloc_port();
            let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("x3-grant-{port}")));
            Opts { cert_dir: Some(cert_dir.clone()), gossip_port: Some(port), persist: true, bootstrap, fleet_grants: true, ..Opts::default() }
        };
        let (mut at_a, mut at_b) = (opts(vec![]), opts(vec![]));
        differ(&mut at_a, &mut at_b);
        let (a, ..) = node_with(http[0], at_a.clone()).await;
        at_b.bootstrap = vec![a.node_id().clone()];
        let (b, _, ran_at_b) = node_with(http[1], at_b.clone()).await;
        Self::know(&a, &b).await;
        let sm = b.agent_state_machine(policy(15_000));
        sm.transition(ExecutionState::Planning).await.unwrap();
        let waiting = tokio::spawn(async move { sm.transition_invoking("deploy", &Self::args()).await });
        let agent_b = crate::agent::gateway_caller::node_principal(b.node_id());
        assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("grant/{agent_b}/")).is_empty(), Duration::from_secs(10)).await, "B's request reached A");
        crate::agent::grant_test_signer::past_the_start_fence(http[0]);
        if at_a.moved {
            stamp_ahead(&b, "app/ahead", &a);
            assert!(until(|| ahead_ms(&a) > 0, Duration::from_secs(10)).await);
        }
        a.task_ctx.hlc.decides().at(mycelium_core::sim_seam::wall_now_ms() + at_a.was_ahead_ms);
        let issued = std::time::Instant::now();
        let request = issue_pending_for(Arc::clone(&a), http[0], agent_b.clone(), at_a.ttl_secs).await;
        let mandate = waiting.await.unwrap().expect("B's agent verified A's grant").expect("a grant");
        Self { a, b, ran_at_b, http, opts: [at_a, at_b], cert_dir, key: format!("grant/{agent_b}/{request}"), mandate, issued }
    }
    async fn know(x: &GossipAgent, y: &GossipAgent) {
        let knows = |x: &GossipAgent, n: &NodeId| x.task_ctx.peer_keys.pin().get(n).is_some_and(|k| !k.is_empty());
        assert!(until(|| knows(x, y.node_id()) && knows(y, x.node_id()), Duration::from_secs(20)).await, "the two nodes learned each other's keys");
    }
    fn args() -> serde_json::Value {
        serde_json::json!({"env": "prod", "replicas": 3})
    }
    /// A third member of the fleet.
    async fn member(&self) -> Arc<GossipAgent> {
        let (c, ..) = node_with(alloc_port(), Opts { cert_dir: Some(self.cert_dir.clone()), bootstrap: vec![self.a.node_id().clone()], ..Opts::default() }).await;
        Self::know(&self.a, &c).await;
        c
    }
    /// Stop `n`, and give its directory and ports free.
    async fn stopped(n: Arc<GossipAgent>) {
        n.shutdown().await;
        let held = Arc::downgrade(&n.task_ctx);
        drop(n);
        assert!(until(|| held.strong_count() == 0, Duration::from_secs(10)).await);
    }
    async fn restart_a(&mut self) {
        Self::stopped(std::mem::replace(&mut self.a, Arc::clone(&self.b))).await;
        (self.a, ..) = node_with(self.http[0], self.opts[0].clone()).await;
    }
    async fn stop_b(&mut self) {
        Self::stopped(std::mem::replace(&mut self.b, Arc::clone(&self.a))).await;
    }
    async fn start_b(&mut self) {
        (self.b, _, self.ran_at_b) = node_with(self.http[1], self.opts[1].clone()).await;
    }
    fn at(&self, record: &str) -> String {
        format!("{}/{record}", self.key)
    }
    /// `by` writes `value` beside the grant, or deletes what is there; and `sees` holds it.
    async fn planted(&self, by: &GossipAgent, sees: &GossipAgent, record: &str, value: Option<&[u8]>) {
        let key = self.at(record);
        assert!(match value {
            Some(v) => by.kv().set(key.clone(), bytes::Bytes::copy_from_slice(v)),
            None => by.kv().delete(key.clone()),
        });
        assert!(until(|| sees.task_ctx.kv_state.store.pin().get(key.as_str()).is_some_and(|e| e.data.as_deref() == value), Duration::from_secs(10)).await, "{key} arrived");
    }
    fn first_checkpoint(&self) -> bytes::Bytes {
        let first = mycelium_core::ops::kv_get(&self.a.task_ctx, &self.at("checkpoint")).unwrap();
        assert!(String::from_utf8_lossy(&first).contains(r#""seq":1"#));
        first
    }
    async fn revoke(&self) -> (u16, serde_json::Value) {
        supervisor(self.http[0], "alice-secret", reqwest::Method::POST, &format!("/gateway/{}/revoke", self.key.replacen("grant/", "grants/", 1)), Some(serde_json::json!({"reason": "freeze"}))).await
    }
    /// Whether `n` holds A's signed revocation at `record`.
    fn revoked_at(&self, n: &GossipAgent, record: &str) -> bool {
        mycelium_core::ops::kv_get(&n.task_ctx, &self.at(record)).is_some_and(|b| String::from_utf8_lossy(&b).contains(r#""seq":2"#))
    }
    /// The call at B's own door: the refusal, or `ran`.
    async fn call(&self) -> String {
        let said = call_deploy(&self.b, None, &self.mandate, &Self::args()).await.map_or_else(|e| e, |_| "ran".into());
        assert_eq!(self.ran_at_b.load(Ordering::SeqCst), usize::from(said == "ran"));
        said
    }
    async fn down(self) {
        self.a.shutdown().await;
        self.b.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.cert_dir);
        for o in &self.opts {
            let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("x3-grant-{}", o.gossip_port.unwrap())));
        }
    }
}

fn ended(said: &str) -> bool {
    said.contains(crate::agent::gateway_authority::GRANT_REVOKED) || said.contains(crate::agent::gateway_authority::GRANT_BARRED)
}

/// **No member prevents a revocation by writing one** (#1167; the owner-signed rule), before the supervisor revokes, with a restart of the
/// issuing node in between, or with a new key. The issuing node signs the revocation, and a second one is told that it stands. What the
/// member wrote ends the grant at the provider already. Seen failing first: `409 already_revoked`, nothing signed, and the call ran.
#[tokio::test]
async fn a_member_that_writes_a_revocation_prevents_none() {
    for between in ["nothing", "a restart", "a new key"] {
        let mut f = GrantedAcross::up().await;
        f.planted(&f.b, &f.a, "revoked", JUNK).await;
        let before = f.call().await;
        match between {
            "a restart" => f.restart_a().await,
            "a new key" => assert!(f.a.rotate_identity(Duration::from_millis(50)).await.is_ok()),
            _ => {}
        }
        let (status, body) = f.revoke().await;
        let again = f.revoke().await;
        let signed = f.revoked_at(&f.a, "revoked") && f.revoked_at(&f.a, "checkpoint");
        f.down().await;
        assert!(before.contains(crate::agent::gateway_authority::GRANT_BARRED), "{between}: {before}");
        assert!(status == 200 && signed, "{between}: {status} {body}");
        assert_eq!((again.0, again.1["error"].as_str()), (409, Some("already_revoked")), "{between}");
    }
}

/// **Nor by what it does to the grant's own record** (#1219): a member removes it, writes something else there, and the issuing node
/// restarts in one case. The supervisor revokes, by what the node remembers issuing; the grant ends at the provider, and the evaluator was
/// asked about the resource the grant was issued on. Seen failing first: `404 not_issued`, `409 unreadable_grant`, and the call ran.
#[tokio::test]
async fn a_member_that_removes_or_overwrites_a_grants_record_prevents_no_revocation() {
    for (what, restart) in [("removed", false), ("removed", true), ("overwritten", false), ("another node's", false)] {
        let mut f = GrantedAcross::up().await;
        let genuine = mycelium_core::ops::kv_get(&f.a.task_ctx, &f.at("issued")).unwrap();
        let mut forged: serde_json::Value = serde_json::from_slice(&genuine).unwrap();
        forged["mandate"]["established_by"] = crate::agent::gateway_caller::node_principal(f.b.node_id()).into();
        let forged = serde_json::to_vec(&forged).unwrap();
        f.planted(&f.b, &f.a, "issued", match what { "removed" => DELETED, "overwritten" => JUNK, _ => Some(&forged) }).await;
        if restart {
            f.restart_a().await;
        }
        let (status, body) = f.revoke().await;
        let journal = records(&std::env::temp_dir().join(format!("x3-grant-{}", f.opts[0].gossip_port.unwrap())).join("evidence.log"));
        let on = format!("tool:deploy@{}", f.b.node_id());
        let asked_about = journal.iter().any(|r| r.operation == "grant.revoke" && r.resource == on);
        let arrived = until(|| f.revoked_at(&f.b, "revoked"), Duration::from_secs(10)).await;
        let said = f.call().await;
        f.down().await;
        assert!(status == 200 && arrived && ended(&said) && asked_about, "{what}, restarted {restart}: {status} {body}; at the provider: {said}; about {on}: {asked_about}");
    }
}

/// **Two revocations at once are one** (#1167): one is answered, and the other told so.
#[tokio::test]
async fn two_revocations_at_once_are_one() {
    let f = GrantedAcross::up().await;
    let (one, two) = tokio::join!(f.revoke(), f.revoke());
    let said = f.call().await;
    f.down().await;
    let mut codes = [(one.0, one.1["error"].clone()), (two.0, two.1["error"].clone())];
    codes.sort_by_key(|c| c.0);
    assert!(codes[0].0 == 200 && codes[1].0 == 409 && ["already_revoked", "decision_in_flight"].contains(&codes[1].1.as_str().unwrap_or_default()), "{codes:?}");
    assert!(ended(&said), "{said}");
}

/// How long a revocation may take to the provider under a member that writes without a pause: 1.6 s was the most seen, on slow cores.
const FLOODED: Duration = Duration::from_secs(30);

/// **A member that never stops writing hides no revocation** (#1167, the reviewer's probe): every 0.2 ms it writes the grant's genuine first
/// checkpoint back, and at the revocation key nothing, something, or a deletion; from the issuing node's store or from the provider's.
/// The revocation arrives at the provider while it writes, behind what it writes, within [`FLOODED`]; from then on no call begins, while it
/// writes and after. The issuing node answers `200` only where its record stood when it read it back. Seen failing first: `200`, the
/// revocation never seen at the provider, and the call ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_that_never_stops_writing_hides_no_revocation() {
    for (from_a, at_key) in [(true, None), (false, None), (true, Some(JUNK)), (false, Some(DELETED))] {
        let f = GrantedAcross::up().await;
        let (first, stop) = (f.first_checkpoint(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (writer, until_stopped) = (Arc::clone(if from_a { &f.a } else { &f.b }), Arc::clone(&stop));
        let [checkpoint, revoked] = ["checkpoint", "revoked"].map(|r| f.at(r));
        let hammer = tokio::spawn(async move {
            while !until_stopped.load(Ordering::Relaxed) {
                let _ = writer.kv().set(checkpoint.clone(), first.clone());
                match at_key {
                    None => {}
                    Some(Some(v)) => drop(writer.kv().set(revoked.clone(), bytes::Bytes::from_static(v))),
                    Some(None) => drop(writer.kv().delete(revoked.clone())),
                }
                tokio::time::sleep(Duration::from_micros(200)).await;
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let (status, body) = f.revoke().await;
        let arrived = until(|| crate::agent::grant_revocations::is_barred(&f.b.task_ctx, &f.key), FLOODED).await;
        let during = f.call().await;
        stop.store(true, Ordering::Relaxed);
        hammer.await.unwrap();
        // Its next turn is at most 30 s away by then.
        let put_right = until(|| f.revoked_at(&f.b, "revoked") && f.revoked_at(&f.b, "checkpoint"), Duration::from_secs(45)).await;
        let after = f.call().await;
        f.down().await;
        let case = format!("from the issuer {from_a}, at the key {at_key:?}: {status} {body}");
        assert!(status == 200 || (status == 503 && body["error"] == "superseded"), "{case}");
        assert!(arrived, "it arrives while the member writes: {case}");
        assert!(ended(&during) && ended(&after), "{case}; {during}; {after}");
        assert!(put_right, "the issuing node writes both again: {case}");
    }
}

/// **Work under way is stopped while a member writes over the revocation without a pause** (the delay under a flood, 2027-01-01): at the
/// provider it writes the grant's first checkpoint back and deletes at the revocation key, every 0.2 ms, so that the issuer's signature is
/// hardly ever in the store when that is read; and with the latest stamp there is, so that it never wins there. The call under way ends
/// with an error, long before its tool is done. Seen failing first: with the flood the signature was not read within 40 s, in six of seven runs.
/// Where it never wins, the work ends without the reader of arrivals too, seconds later and by accident: the issuing node's next write takes the
/// member's stamp, which moves this node's clock on by the drift bound (five minutes), past the end of this short grant. Hence the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_under_way_is_stopped_while_a_member_writes_over_the_revocation() {
    for never_wins in [false, true] {
        let f = GrantedAcross::up_as(|_, b| (b.slow_ms, b.freshness_ms) = (60_000, Some(2_000))).await;
        let (b, mandate) = (Arc::clone(&f.b), f.mandate.clone());
        let call = tokio::spawn(async move { b.service().rpc_call_with_mandate(b.node_id().clone(), "mcp.invoke", serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": GrantedAcross::args()}}).to_string().into_bytes(), &mandate, &format!("tool:deploy@{}", b.node_id()), Duration::from_secs(50)).await });
        let running = until(|| f.b.task_ctx.execution_authority.get().unwrap().running_count() == 1, Duration::from_secs(10)).await;
        let (first, stop) = (f.first_checkpoint(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let hammer = {
            let (b, stop, [checkpoint, revoked]) = (Arc::clone(&f.b), Arc::clone(&stop), ["checkpoint", "revoked"].map(|r| f.at(r)));
            let latest = move |key: &str, value: &'static [u8]| crate::store::apply_and_notify(&b.task_ctx.kv_state, &crate::framing::make_gossip_update_stamped(b.node_id(), 1, Arc::from(key), bytes::Bytes::from_static(value), false, u64::MAX));
            let kv = f.b.kv();
            if never_wins {
                latest(&checkpoint, b"~");
                latest(&revoked, b"~");
            }
            tokio::spawn(async move {
                while !never_wins && !stop.load(Ordering::Relaxed) {
                    let _ = kv.set(checkpoint.clone(), first.clone());
                    let _ = kv.delete(revoked.clone());
                    tokio::time::sleep(Duration::from_micros(200)).await;
                }
            })
        };
        let status = f.revoke().await.0;
        let ended = until(|| f.b.task_ctx.execution_authority.get().unwrap().running_count() == 0, Duration::from_secs(40)).await;
        let told = f.b.task_ctx.execution_authority.get().unwrap().told_on_arrival.load(Ordering::Relaxed);
        stop.store(true, Ordering::Relaxed);
        hammer.await.unwrap();
        let said = tokio::time::timeout(Duration::from_secs(10), call).await;
        let ran = f.ran_at_b.load(Ordering::SeqCst);
        f.down().await;
        assert!(running && matches!(status, 200 | 503), "{never_wins}: {running} {status}");
        assert!(ended && ran == 0, "{never_wins}: the work under way goes on, ended {ended}, ran {ran}");
        assert!(matches!(&said, Ok(Ok(reply)) if reply.as_ref().map_or(true, |r| String::from_utf8_lossy(r).contains("error"))), "{never_wins}: {said:?}");
        // By what told it, and not by how soon it ended: see above.
        assert!(!never_wins || told == 1, "the work ended, and its revocation was not read as it arrived");
    }
}

/// **A revocation that comes before its grant is taken from the store**: the reader of arrivals leaves it, for it does not know the grant yet, and
/// the reader of the store offers it. The grant's first checkpoint, when that comes, changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revocation_that_comes_before_its_grant_is_taken_from_the_store() {
    let f = GrantedAcross::up().await;
    let issuer = f.member().await;
    let authority = f.b.task_ctx.execution_authority.get().unwrap();
    let base = "grant/x/not-heard-of";
    let revocation = crate::agent::grant_revocations::sign(&issuer.task_ctx, base, issuer.task_ctx.hlc.decision_now_ms()).unwrap();
    let mut first = revocation.checkpoint.clone();
    (first.seq, first.revoked) = (1, Default::default());
    let tls = issuer.task_ctx.tls.get().unwrap();
    let first = crate::mandate::authority::SignedRevocationCheckpoint::sign(first, &mycelium_core::sig::SecretKey::ed25519(&tls.signing_key()), tls.fleet()).unwrap();
    assert!(issuer.kv().set(format!("{base}/revoked"), serde_json::to_vec(&revocation).unwrap()));
    let taken = until(|| authority.knows_revoked(&revocation.checkpoint), Duration::from_secs(20)).await;
    let told = authority.told_on_arrival.load(Ordering::Relaxed);
    assert!(issuer.kv().set(format!("{base}/checkpoint"), serde_json::to_vec(&first).unwrap()));
    let came = until(|| f.b.kv().get(&format!("{base}/checkpoint")).is_some(), Duration::from_secs(20)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (still, newest) = (authority.knows_revoked(&revocation.checkpoint), authority.holds_checkpoint(&revocation.checkpoint.authority, &revocation.checkpoint.scope, 2));
    issuer.shutdown().await;
    f.down().await;
    assert!(taken && told == 0, "taken {taken}, {told} told on arrival");
    assert!(came && still && newest, "{came} {still} {newest}");
}

/// **A revocation of a grant nobody issued takes no room here for having arrived** (the view keeps what was verified): a member signs records of
/// its own, at a key that names another grant, and at the key of one this node has not heard of. The last is found in the store, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_made_up_revocation_is_not_kept_for_having_arrived() {
    let f = GrantedAcross::up().await;
    let c = f.member().await;
    let authority = f.b.task_ctx.execution_authority.get().unwrap();
    let (_, before, _) = authority.view_sizes();
    let made_up = |i: u32| bytes::Bytes::from(serde_json::to_vec(&crate::agent::grant_revocations::sign(&c.task_ctx, &format!("grant/x/made-up-{i}"), c.task_ctx.hlc.moment().wall_ms).unwrap()).unwrap());
    for i in 0..50 {
        assert!(c.kv().set("grant/x/another/checkpoint", made_up(i)));
    }
    assert!(c.kv().set("grant/x/made-up-50/checkpoint", made_up(50)));
    let grew = until(|| authority.view_sizes().1 > before, Duration::from_secs(20)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (_, after, _) = authority.view_sizes();
    let told = authority.told_on_arrival.load(Ordering::Relaxed);
    c.shutdown().await;
    f.down().await;
    assert!(grew && after == before + 1 && told == 0, "{before} -> {after}, {told} told on arrival");
}

/// **A revocation that arrived is not undone by what a member writes and a restart of the provider** (#1167, the reviewer's probe), the
/// issuing node gone: the first checkpoint back and something or nothing at the revocation key. And once the store has dropped the deletion,
/// which it does sooner than a grant may end, the provider remembers it. Seen failing first: the call ran.
#[tokio::test]
async fn a_revocation_that_arrived_is_not_undone_by_a_restart_of_the_provider() {
    for (at_key, swept) in [(JUNK, false), (DELETED, false), (DELETED, true)] {
        let mut f = GrantedAcross::up().await;
        let first = f.first_checkpoint();
        assert_eq!(f.revoke().await.0, 200);
        assert!(until(|| f.revoked_at(&f.b, "revoked") && f.revoked_at(&f.b, "checkpoint"), Duration::from_secs(10)).await);
        f.a.shutdown().await;
        f.planted(&f.b, &f.b, "revoked", at_key).await;
        f.planted(&f.b, &f.b, "checkpoint", Some(&first)).await;
        let key = f.at("revoked");
        if swept {
            assert!(until(|| f.b.task_ctx.grant_uses.remembers_ended(&key), Duration::from_secs(10)).await);
        }
        f.stop_b().await;
        f.start_b().await;
        if swept {
            crate::store::sweep_stale_tombstones(&f.b.task_ctx.kv_state.store, u64::MAX);
        }
        let held = f.b.task_ctx.kv_state.store.pin().contains_key(key.as_str());
        let said = f.call().await;
        f.down().await;
        assert!(said.contains(crate::agent::gateway_authority::GRANT_BARRED), "{at_key:?}, swept {swept}: {said}");
        assert_eq!(held, !swept, "{at_key:?}");
    }
}

/// **A provider that was away learns of a revocation that a member deleted meanwhile** (#1167): a deletion is not told to it, so the
/// issuing node writes the revocation again. Seen failing first, with no re-assertion: the call ran.
#[tokio::test]
async fn a_provider_that_was_away_learns_of_a_deleted_revocation() {
    let mut f = GrantedAcross::up().await;
    let (first, c) = (f.first_checkpoint(), f.member().await);
    f.stop_b().await;
    let status = f.revoke().await.0;
    assert!(until(|| f.revoked_at(&c, "revoked"), Duration::from_secs(10)).await);
    f.planted(&c, &c, "revoked", DELETED).await;
    f.planted(&c, &c, "checkpoint", Some(&first)).await;
    let again = until(|| f.revoked_at(&c, "revoked") && f.revoked_at(&c, "checkpoint"), Duration::from_secs(20)).await;
    f.start_b().await;
    let arrived = until(|| f.revoked_at(&f.b, "revoked"), Duration::from_secs(20)).await;
    let said = f.call().await;
    c.shutdown().await;
    f.down().await;
    assert!(status == 200 && again && arrived, "{status} {again} {arrived}");
    assert!(ended(&said), "{said}");
}

/// **A provider whose store is full takes a revocation** (#1167): over the checkpoint it holds, for the revocation's own key is one more
/// entry than its store takes.
#[tokio::test]
async fn a_provider_whose_store_is_full_takes_a_revocation() {
    let f = GrantedAcross::up_with(400).await;
    let mut n = 0;
    while f.b.kv().set(format!("app/{n}"), bytes::Bytes::from_static(b"v")) {
        n += 1;
        assert!(n < 1_000);
    }
    let status = f.revoke().await.0;
    let arrived = until(|| f.revoked_at(&f.b, "checkpoint"), Duration::from_secs(10)).await;
    let own_key = f.b.task_ctx.kv_state.store.pin().contains_key(f.at("revoked").as_str());
    let said = f.call().await;
    f.down().await;
    assert_eq!((status, arrived, own_key), (200, true, false));
    assert!(said.contains(crate::agent::gateway_authority::GRANT_REVOKED), "{said}");
}

/// **An issuing node whose store is full revokes all the same** (#1167, the reviewer's probe), and its answer says what stands: the signed
/// checkpoint, and a deletion at the revocation key, on which the provider refuses after a member wrote the first checkpoint back and the
/// provider restarted. Where a member deleted the checkpoint before, there is room for neither: `507`, and the deletion refuses. Both signed
/// records are written once there is room. Seen failing first: `200`, nothing at the revocation key, and the call ran; the `507` left
/// nothing at all, then or later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_issuing_node_whose_store_is_full_revokes_all_the_same() {
    for checkpoint_deleted in [false, true] {
        let mut f = GrantedAcross::up_as(|a, _| a.cap = 400).await;
        let first = f.first_checkpoint();
        if checkpoint_deleted {
            f.planted(&f.a, &f.b, "checkpoint", DELETED).await;
        }
        let mut n = 0;
        while f.a.kv().set(format!("app/{n}"), bytes::Bytes::from_static(b"v")) {
            n += 1;
            assert!(n < 1_000);
        }
        let (status, body) = f.revoke().await;
        let before = f.revoked_at(&f.a, "revoked");
        // Again, while it does not stand whole: no memory of it blocks that, and it is re-stated.
        let again = f.revoke().await;
        let restated = f.a.task_ctx.grant_decisions_spent.restated.load(Ordering::Relaxed);
        let barred = until(|| crate::agent::grant_revocations::is_barred(&f.b.task_ctx, &f.key), Duration::from_secs(10)).await;
        f.stop_b().await;
        f.start_b().await;
        f.planted(&f.b, &f.b, "checkpoint", Some(&first)).await;
        let said = f.call().await;
        for i in 0..20 {
            assert!(f.a.kv().delete(format!("app/{i}")));
        }
        let whole = until(|| f.revoked_at(&f.b, "revoked") && f.revoked_at(&f.b, "checkpoint"), Duration::from_secs(45)).await;
        f.down().await;
        if checkpoint_deleted {
            assert_eq!((status, body["error"].as_str()), (507, Some("store_full")), "{body}");
        } else {
            assert_eq!((status, &body["stands"]), (200, &serde_json::json!({"revoked": "deletion", "checkpoint": "signed"})), "{body}");
        }
        assert_eq!((again.0, restated), (status, 1), "{}", again.1);
        assert!(barred && ended(&said), "{checkpoint_deleted}: {barred}, {said}");
        assert_eq!((before, whole), (false, true), "{checkpoint_deleted}: signed when there is room");
    }
}

/// **An issuing node that is back takes up its own revocation where it does not remember it** (#1167, the reviewer's probe): it has no
/// `[persistence]`. A member then undoes the revocation while the provider is away; it is written again. Seen failing first: nothing
/// was, and the call ran.
#[tokio::test]
async fn an_issuing_node_without_persistence_takes_up_its_revocation_again() {
    let mut f = GrantedAcross::up_as(|a, _| a.persist = false).await;
    let (first, c) = (f.first_checkpoint(), f.member().await);
    f.stop_b().await;
    let status = f.revoke().await.0;
    assert!(until(|| f.revoked_at(&c, "revoked") && f.revoked_at(&c, "checkpoint"), Duration::from_secs(10)).await);
    f.opts[0].bootstrap = vec![c.node_id().clone()];
    f.b = Arc::clone(&c); // `restart_a` keeps B's place, and B is away
    f.restart_a().await;
    GrantedAcross::know(&f.a, &c).await;
    assert!(until(|| f.a.task_ctx.grant_decisions_spent.revoked(f.a.task_ctx.hlc.decision_now_ms()).contains_key(&f.key), Duration::from_secs(15)).await, "taken up");
    f.planted(&c, &c, "revoked", DELETED).await;
    f.planted(&c, &c, "checkpoint", Some(&first)).await;
    let again = until(|| f.revoked_at(&c, "revoked") && f.revoked_at(&c, "checkpoint"), Duration::from_secs(15)).await;
    f.start_b().await;
    assert!(until(|| f.revoked_at(&f.b, "revoked"), Duration::from_secs(15)).await);
    let said = f.call().await;
    c.shutdown().await;
    f.down().await;
    assert_eq!((status, again), (200, true));
    assert!(ended(&said), "{said}");
}

/// **What a member writes in numbers does not delay what stops running work** (#1167, the reviewer's probes): 8,000 deletions at made-up
/// revocation keys, and 20,000 checkpoints with a signature that does not verify, are waiting at the provider when the issuer revokes the
/// grant of a call under way. Seen failing first, with either: the 7 s tool ran to its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn records_at_made_up_keys_do_not_delay_a_revocation() {
    let f = GrantedAcross::up_as(|_, b| (b.slow_ms, b.freshness_ms) = (7_000, Some(2_000))).await;
    for i in 0..8_000 {
        let _ = f.b.kv().delete(format!("grant/node:10.0.0.1:1/x{i}/revoked"));
    }
    let mut forged: crate::mandate::authority::SignedRevocationCheckpoint = serde_json::from_slice(&f.first_checkpoint()).unwrap();
    for i in 0..20_000 {
        forged.checkpoint.scope = format!("grant:y{i}");
        let _ = f.b.kv().set(format!("grant/node:10.0.0.1:1/y{i}/checkpoint"), bytes::Bytes::from(serde_json::to_vec(&forged).unwrap()));
    }
    let (b, mandate) = (Arc::clone(&f.b), f.mandate.clone());
    let call = tokio::spawn(async move { call_deploy(&b, None, &mandate, &GrantedAcross::args()).await });
    let running = until(|| f.b.task_ctx.execution_authority.get().unwrap().running_count() == 1, Duration::from_secs(5)).await;
    let status = f.revoke().await.0;
    let said = call.await.unwrap();
    let ran = f.ran_at_b.load(Ordering::SeqCst);
    let remembered = until(|| f.b.task_ctx.grant_uses.ended_len() >= 8_000, Duration::from_secs(30)).await;
    f.down().await;
    assert_eq!((running, status, said.is_err(), ran), (true, 200, true, 0), "{said:?}");
    assert!(remembered, "and each deletion is remembered");
}

/// **A deletion at a key no grant can have costs the provider's disk nothing** (#1167, the reviewer's probe): one of 100 KB, and one that is not
/// printable, are passed over; one of the longest a client's grant can have is remembered. Seen failing first: 200 of 100 KB, 120 MB.
#[tokio::test]
async fn a_deletion_at_a_key_no_grant_can_have_is_not_remembered() {
    let f = GrantedAcross::up().await;
    let longest = crate::agent::gateway_authority::grant_holder_segment(&format!("token:{0}/{0}", "n".repeat(128)));
    let request = f.key.rsplit('/').next().unwrap();
    let key = |holder: &str| format!("grant/{holder}/{request}/revoked");
    for holder in ["x".repeat(100_000).as_str(), "\u{1}", &longest] {
        assert!(f.b.kv().delete(key(holder)));
    }
    let uses = &f.b.task_ctx.grant_uses;
    let remembered = until(|| uses.remembers_ended(&key(&longest)), Duration::from_secs(10)).await;
    let held = uses.ended_len();
    f.down().await;
    assert_eq!((remembered, held), (true, 1));
}

/// **What a member writes at the revocation key ends a grant for the next call and does not stop work under way**; the issuer's signature
/// does both. An issue on a request whose revocation key is written at is refused by name.
#[tokio::test]
async fn only_the_issuers_revocation_stops_work_under_way() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node_with(http_port, Opts { freshness_ms: Some(2_000), slow_ms: 3_000, ..Opts::default() }).await;
    let sm = a.agent_state_machine(policy(10_000));
    let agent = crate::agent::gateway_caller::node_principal(a.node_id());
    let mut said = Vec::new();
    for by_the_issuer in [false, true] {
        sm.transition(ExecutionState::Planning).await.unwrap();
        let args = serde_json::json!({"env": "prod", "replicas": if by_the_issuer { 1 } else { 2 }});
        let (mandate, request) = granted(&a, http_port, &sm, &args).await;
        let (a2, m2, args2) = (Arc::clone(&a), mandate.clone(), args.clone());
        let call = tokio::spawn(async move { call_deploy(&a2, None, &m2, &args2).await });
        assert!(until(|| a.task_ctx.execution_authority.get().unwrap().running_count() == 1, Duration::from_secs(5)).await);
        if by_the_issuer {
            assert_eq!(supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent}/{request}/revoke"), None).await.0, 200);
        } else {
            assert!(a.kv().set(format!("grant/{agent}/{request}/revoked"), bytes::Bytes::from_static(b"{}")));
        }
        said.push(call.await.unwrap());
        sm.transition(ExecutionState::Idle).await.ok();
    }
    let record = serde_json::json!({"schema": "mycelium.grant-request/1", "node": a.node_id().to_string(), "tool": "deploy", "operation": "tools/call",
        "resource": format!("tool:deploy@{}", a.node_id()), "arguments": {}, "arguments_digest": crate::agent::action_evaluator::hex32(&crate::arguments_digest(&serde_json::json!({}))), "requested_at_ms": 1, "expires_at_ms": 4_000_000_000_000u64});
    let taken = crate::agent::grant_requests::write_for_test(&a.task_ctx, 1, record).unwrap();
    assert!(a.kv().set(format!("{taken}/revoked"), bytes::Bytes::from_static(b"{}")));
    crate::agent::grant_test_signer::past_the_start_fence(http_port);
    let issue = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/{}", taken.replacen("grant/", "grants/", 1)), Some(serde_json::json!({"decision": "issue"}))).await;
    a.shutdown().await;
    assert!(said[0].is_ok(), "a member's record stopped work: {:?}", said[0]);
    assert!(said[1].is_err(), "the issuer's did not: {:?}", said[1]);
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert_eq!((issue.0, issue.1["error"].as_str()), (409, Some("revocation_key_taken")), "{}", issue.1);
}

/// **An agent keeps its request in the store while it waits**: a member writes over it three times and removes it once, and each time
/// the agent writes the same request again, at once the first time and then after 1, 2 and 4 seconds at most; the supervisor's issue on it
/// lets the call run. Left overwritten to the end, the agent is told so when its window ends. Seen failing first: the request stayed
/// overwritten, and the agent waited its window out without a word of it.
#[tokio::test]
async fn an_agent_writes_its_request_again_over_what_a_member_put_there() {
    let http_port = alloc_port();
    let (a, _journal, _ran) = node_with(http_port, Opts::default()).await;
    let agent = crate::agent::gateway_caller::node_principal(a.node_id());
    let args = serde_json::json!({"env": "prod"});
    let wait = |window_ms: u64| {
        let (sm, args) = (a.agent_state_machine(policy(window_ms)), args.clone());
        tokio::spawn(async move {
            sm.transition(ExecutionState::Planning).await.unwrap();
            sm.transition_invoking("deploy", &args).await
        })
    };
    let asked = |a: &GossipAgent| crate::agent::grant_requests::open(&a.task_ctx, "grant/", a.task_ctx.hlc.decision_now_ms()).into_iter().next();
    let waiting = wait(30_000);
    assert!(until(|| asked(&a).is_some(), Duration::from_secs(5)).await);
    let (key, record) = asked(&a).unwrap();
    for n in 0..4 {
        assert!(if n == 3 { a.kv().delete(key.to_string()) } else { a.kv().set(key.to_string(), bytes::Bytes::from_static(b"{}")) });
        assert!(until(|| asked(&a).is_some_and(|(_, r)| r == record), Duration::from_secs(7)).await, "written again, time {n}");
    }
    let request = issue_pending(Arc::clone(&a), http_port, agent).await;
    let granted = waiting.await.unwrap();
    // Another call, whose request is never left alone.
    let args = serde_json::json!({"env": "staging"});
    let sm = a.agent_state_machine(policy(2_500));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (a2, stop) = (Arc::clone(&a), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let stopped = Arc::clone(&stop);
    let member = tokio::spawn(async move {
        while !stopped.load(Ordering::SeqCst) {
            for (k, _) in crate::agent::grant_requests::open(&a2.task_ctx, "grant/", a2.task_ctx.hlc.decision_now_ms()) {
                assert!(a2.kv().set(k.to_string(), bytes::Bytes::from_static(b"{}")));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let told = sm.transition_invoking("deploy", &args).await;
    stop.store(true, Ordering::SeqCst);
    member.await.unwrap();
    a.shutdown().await;
    assert!(matches!(granted, Ok(Some(_))) && key.ends_with(&request), "{granted:?}");
    let told = told.unwrap_err().to_string();
    assert!(told.contains("the request was no longer there as this node asked it, and it was written again 2 times"), "{told}");
}

/// **A restarted agent re-waits on its pending request; an expired one asks again** (the row's rev 0.4 exit). The
/// request is on the WAL: the agent asks, the supervisor **issues**, the node is shut down before the agent read the
/// grant and restarted over the same directory and identity; a new state machine asks for the same tool and arguments,
/// finds the one request — it does not ask twice — reads the grant issued against it, feeds its authority the grant's
/// checkpoint (issued before this authority started, which the start rule exempts a grant from — #678's review,
/// finding 1: before, every grant issued before a restart was refused after it), and commits once. With the window
/// past at the restart, the expired request is not re-waited: a second request is written, and silence refuses it.
#[tokio::test]
async fn a_restarted_agent_re_waits_on_its_pending_request_and_an_expired_one_asks_again() {
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, _j, _ran) = node_with(http_port, opts.clone()).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let requests = |a: &GossipAgent| crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().filter(|(k, _)| k.matches('/').count() == 2).count();
    // Ask with a long window, then crash mid-wait.
    let sm = a.agent_state_machine(policy(20_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    assert!(until(|| requests(&a) == 1, Duration::from_secs(5)).await);
    // The agent is stopped before it can read the answer; the supervisor issues against the standing request.
    waiting.abort();
    let _ = waiting.await;
    let request = issue_pending(Arc::clone(&a), http_port, agent_principal.clone()).await;
    // The restart's authority must not see this checkpoint as "before its start": let the clock move past two skews.
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.shutdown().await;
    // Every handle on the node's context goes: the state machine holds one, and with it the journal's lock.
    drop(sm);
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    // The restart: the same identity, the same directory; the request and the grant are back from the WAL.
    let (a, _j, _ran) = node_with(http_port, opts.clone()).await;
    assert_eq!(requests(&a), 1, "the request survived the restart");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/issued")).is_some(), "the grant survived the restart");
    let sm = a.agent_state_machine(policy(20_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let mandate = sm.transition_invoking("deploy", &args).await.expect("the grant issued before the restart verified after it").expect("a grant");
    assert_eq!(requests(&a), 1, "the restarted agent did not ask twice");
    assert_eq!(sm.state(), ExecutionState::Invoking { tool: "deploy".into() });
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/consumed")).is_some(), "the one request, consumed once");
    assert!(call_deploy(&a, None, &mandate, &args).await.is_ok(), "one execution");
    drop(sm);
    // Expired: a short window, a crash, a restart past it — a new request, and silence refuses.
    let sm = a.agent_state_machine(policy(300));
    sm.transition(ExecutionState::Planning).await.ok();
    let other = serde_json::json!({"env": "staging"});
    let (sm2, other2) = (Arc::clone(&sm), other.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &other2).await });
    assert!(until(|| requests(&a) == 2, Duration::from_secs(5)).await);
    waiting.abort();
    let _ = waiting.await;
    a.shutdown().await;
    drop(sm);
    drop(a);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let (a, _j, _ran) = node_with(http_port, opts).await;
    let sm = a.agent_state_machine(policy(300));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let err = sm.transition_invoking("deploy", &other).await.unwrap_err();
    assert!(matches!(err, PolicyViolation::GrantNotPresented(_)), "{err}");
    assert_eq!(requests(&a), 3, "the expired request was not re-waited: a new one was written");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Read SSE events from `url` under the supervisor's bearer until `want` events arrived or `within` passed: each as
/// `(event name, data)`.
async fn sse_events(url: String, want: usize, within: Duration) -> Vec<(String, serde_json::Value)> {
    use futures_util::StreamExt as _;
    let resp = reqwest::Client::new().get(url).bearer_auth("alice-secret").send().await.expect("stream");
    assert_eq!(resp.status().as_u16(), 200);
    let mut body = resp.bytes_stream();
    let (mut buf, mut out) = (String::new(), Vec::new());
    let deadline = tokio::time::Instant::now() + within;
    while out.len() < want {
        let chunk = tokio::select! {
            c = body.next() => match c { Some(Ok(c)) => c, _ => break },
            _ = tokio::time::sleep_until(deadline) => break,
        };
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(end) = buf.find("\n\n") {
            let frame = buf[..end].to_string();
            buf = buf[end + 2..].to_string();
            let (mut name, mut data) = (String::new(), String::new());
            for line in frame.lines() {
                if let Some(e) = line.strip_prefix("event: ") { name = e.to_string(); }
                if let Some(d) = line.strip_prefix("data: ") { data = d.to_string(); }
            }
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) {
                out.push((name, v));
            }
        }
    }
    out
}

/// **The stream reports a request once, then its answer** (the third PR). A supervisor on the stream before the
/// agent asks sees the request as it lands, with the arguments a human reads; a supervisor connecting after sees the
/// standing request as a backlog; the issue reaches both as `grant_answered`, its `issuer` the decider alone where a
/// relay carried the decision (seen failing first: `token:gw/alice (signed, relayed by token:gw/bob)`). Nothing is
/// reported twice.
#[tokio::test]
async fn the_grants_stream_reports_a_request_once_and_then_its_answer() {
    let http_port = alloc_port();
    let (a, _journal, _ran) = node(http_port).await;
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let url = format!("http://127.0.0.1:{http_port}/gateway/grants/stream");
    let early = tokio::spawn(sse_events(url.clone(), 2, Duration::from_secs(10)));
    let whole = tokio::spawn(sse_events(url.clone(), 3, Duration::from_secs(10)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let prefix = format!("grant/{agent_principal}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await);
    // A late supervisor: the standing request is the backlog.
    let late = sse_events(url.clone(), 1, Duration::from_secs(5)).await;
    assert_eq!(late.len(), 1, "{late:?}");
    assert_eq!(late[0].0, "grant_request");
    assert_eq!(late[0].1["tool"], "deploy");
    assert_eq!(late[0].1["arguments"], args, "a human reads the arguments");
    let request = late[0].1["request"].as_str().unwrap().to_string();
    // Signed by the supervisor and carried by another bearer: the stream names who decided, never the relay.
    let path = format!("/gateway/grants/{agent_principal}/{request}");
    let mut body = Some(serde_json::json!({"decision": "issue", "shown": crate::Shown::from_record(&late[0].1).expect("a block")}));
    crate::agent::grant_test_signer::sign_body(http_port, "alice", &path, &mut body).await;
    let (status, answer) = supervisor(http_port, "bob-secret", reqwest::Method::POST, &path, body).await;
    assert_eq!(status, 200, "{answer}");
    let grant = waiting.await.unwrap().expect("granted").expect("a grant");
    assert!(grant.to_string().contains("(signed, relayed by token:gw/bob)"), "the grant names its relay: {grant}");
    let early = early.await.unwrap();
    assert_eq!(early.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["grant_request", "grant_answered"], "{early:?}");
    assert_eq!(early[0].1["request"], request);
    assert_eq!(early[1].1["outcome"], "issued");
    assert_eq!(early[1].1["issuer"], SUPERVISOR);
    // A revocation a member wrote is none; the issuing node's own is said, and names no asker.
    let written = serde_json::json!({"issuer": "token:gw/mallory", "reason": "r", "at_ms": 1});
    assert!(a.kv().set(format!("grant/{agent_principal}/{request}/revoked"), bytes::Bytes::from(written.to_string())));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, answer) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("{path}/revoke"), None).await;
    assert_eq!(status, 200, "{answer}");
    let whole = whole.await.unwrap();
    assert_eq!(whole.len(), 3, "{whole:?}");
    let last = &whole[2].1;
    assert_eq!((&last["outcome"], &last["issuer"], last["at_ms"].as_u64().is_some_and(|t| t > 1)), (&"revoked".into(), &serde_json::Value::Null, true), "{last}");
    // A request nobody answers lapses: the stream says so once, as `grant_expired` (#679's review, finding 6).
    let watching = tokio::spawn(sse_events(url.clone(), 2, Duration::from_secs(10)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let short = a.agent_state_machine(policy(600));
    short.transition(ExecutionState::Planning).await.unwrap();
    let other = serde_json::json!({"env": "staging"});
    let err = short.transition_invoking("deploy", &other).await.unwrap_err();
    assert!(matches!(err, PolicyViolation::GrantNotPresented(_)));
    let seen = watching.await.unwrap();
    assert_eq!(seen.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), vec!["grant_request", "grant_expired"], "{seen:?}");
    assert_eq!(seen[1].1["outcome"], "expired");
    a.shutdown().await;
}

/// **A streamed A2A task waiting for a grant reports `input-required` with the request's id, and `working` once it is
/// answered** (the row's design question, decided: yes, the id and nothing else). The skill's handler asks for a grant
/// while serving the task; the supervisor, reading the status, issues it; the task completes.
#[cfg(feature = "a2a")]
#[tokio::test]
async fn a_streamed_a2a_task_waiting_for_a_grant_reports_input_required_with_the_request_id() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node_with(http_port, Opts { a2a: true, ..Opts::default() }).await;
    let _reg = a.capabilities().advertise_capability(crate::capability::Capability::new("depot", "dispatch"), Duration::from_secs(30));
    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    // The skill's handler: ask for the grant, run the tool under it, answer.
    {
        let (agent, sm) = (Arc::clone(&a), Arc::clone(&sm));
        let mut rx = agent.service().rpc_rx("skill.invoke");
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let args = serde_json::json!({"env": "prod"});
                let outcome = match sm.transition_invoking("deploy", &args).await {
                    Ok(Some(mandate)) => match call_deploy(&agent, None, &mandate, &args).await { Ok(_) => "deployed".to_string(), Err(e) => format!("refused: {e}") },
                    other => format!("no grant: {other:?}"),
                };
                agent.service().rpc_respond(&req, outcome.into_bytes());
            }
        });
    }
    // The skill's receiver is registered above; its advertisement is a spawned task's write.
    crate::agent::capability_ops::until_advertised(&a.task_ctx, "depot", "dispatch").await;
    // The supervisor issues the first request that appears.
    let (a2, principal2) = (Arc::clone(&a), agent_principal.clone());
    let seen = Arc::new(std::sync::Mutex::new(String::new()));
    let streamed = Arc::clone(&seen);
    let issuing = tokio::spawn(async move {
        // First a member refuses it, which no node signed: the task goes on waiting (#1222).
        let prefix = format!("grant/{principal2}/");
        assert!(until(|| !crate::store::scan_kv_prefix(&a2.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(10)).await);
        let key = crate::store::scan_kv_prefix(&a2.task_ctx.kv_state, &prefix)[0].0.to_string();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let before = streamed.lock().unwrap().clone();
        assert!(a2.kv().set(format!("{key}/refused"), bytes::Bytes::from_static(br#"{"issuer":"token:gw/alice","reason":"a member's"}"#)));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = streamed.lock().unwrap().clone();
        assert_eq!(before, after, "the stream says nothing of it");
        let last = after.rsplit("\"state\":\"").next().and_then(|rest| rest.split('"').next());
        assert_eq!(last, Some("input-required"), "the task waits, and that is the last the stream said: {after}");
        // Then a member writes over the request, and the agent writes it again: the task waits on, and says so.
        assert!(a2.kv().set(key.clone(), bytes::Bytes::from_static(b"{}")));
        assert!(until(|| crate::agent::grant_requests::at(&a2.task_ctx, &key).is_some(), Duration::from_secs(5)).await, "the agent writes its request again");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let after = streamed.lock().unwrap().clone();
        let last = after.rsplit("\"state\":\"").next().and_then(|rest| rest.split('"').next());
        assert_eq!(last, Some("input-required"), "the task still waits: {after}");
        issue_pending(a2, http_port, principal2).await
    });
    let mut stream = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/a2a"))
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tasks/sendSubscribe", "params": {
            "id": "task-grant-1", "skillId": "depot/dispatch",
            "message": {"role": "user", "parts": [{"type": "text", "text": "deploy prod"}]}}}))
        .send().await.expect("tasks/sendSubscribe");
    while let Some(chunk) = stream.chunk().await.unwrap() {
        seen.lock().unwrap().push_str(&String::from_utf8_lossy(&chunk));
    }
    let stream_body = seen.lock().unwrap().clone();
    let request = issuing.await.unwrap();
    let states: Vec<&str> = stream_body.match_indices("\"state\":\"").map(|(i, _)| { let rest = &stream_body[i + 9..]; &rest[..rest.find('"').unwrap_or(0)] }).collect();
    assert!(states.contains(&"input-required"), "the task reported the wait: {states:?}\n{stream_body}");
    assert!(stream_body.contains(&format!("grant request {request}")), "the status names the request and nothing else: {stream_body}");
    let input_at = states.iter().position(|s| *s == "input-required").unwrap();
    assert!(states[input_at..].contains(&"working") && states.last() == Some(&"completed"), "working again after the answer, then completed: {states:?}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the tool ran once, under the grant");
    // The same wait on the 1.0 door: the state is `TASK_STATE_INPUT_REQUIRED`, an enum value a 1.0 client accepts
    // (#679's review, finding 1: it was `TASK_STATE_INPUT-REQUIRED`).
    sm.transition(ExecutionState::Planning).await.ok();
    let (a2, principal2) = (Arc::clone(&a), agent_principal.clone());
    let issuing = tokio::spawn(async move { issue_pending(a2, http_port, principal2).await });
    let v10 = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{http_port}/a2a"))
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 8, "method": "SendStreamingMessage", "params": {
            "message": {"messageId": "m-8", "role": "ROLE_USER", "parts": [{"text": "deploy prod again"}]},
            "metadata": {"skillId": "depot/dispatch"}}}))
        .send().await.expect("SendStreamingMessage").text().await.unwrap();
    let request2 = issuing.await.unwrap();
    assert!(v10.contains("TASK_STATE_INPUT_REQUIRED") && !v10.contains("INPUT-REQUIRED"), "the 1.0 name: {v10}");
    assert!(v10.contains(&format!("grant request {request2}")), "{v10}");
    assert!(v10.contains("TASK_STATE_COMPLETED"), "{v10}");
    assert_eq!(ran.load(Ordering::SeqCst), 2);
    a.shutdown().await;
}

/// **Arguments of a class the policy does not render are withheld, with the class and the size; the grant still binds
/// their digest** (the third PR's rendering policy). Unclassified arguments are rendered as before.
#[tokio::test]
async fn a_request_withholds_arguments_of_a_class_the_policy_does_not_render() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let mut p = policy(10_000);
    p.grant_arguments_class = Some("confidential".into());
    p.grant_renderable_classes = vec!["public".into()];
    let sm = a.agent_state_machine(p);
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"env": "prod", "card": "4111-1111-1111-1111"});
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let prefix = format!("grant/{agent_principal}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await);
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    assert_eq!(status, 200);
    let rec = &body["pending"][0];
    assert_eq!(rec["arguments_class"], "confidential");
    assert_eq!(rec["arguments"]["class"], "confidential", "withheld, naming the class: {rec}");
    assert!(rec["arguments"]["withheld"].as_str().unwrap().contains("not rendered"), "{rec}");
    assert!(!rec.to_string().contains("4111-1111"), "the value never entered the gossiped record: {rec}");
    assert_eq!(rec["arguments_digest"].as_str().unwrap().len(), 64, "the digest is there for the grant to bind");
    let request = rec["request"].as_str().unwrap().to_string();
    let (status, _) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 200);
    let mandate = waiting.await.unwrap().unwrap().unwrap();
    assert!(call_deploy(&a, None, &mandate, &args).await.is_ok(), "the grant binds the digest of the withheld arguments");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    a.shutdown().await;
}

/// An evaluator that decides `tools/call` under another policy revision than the one it issues grants under — the
/// shape of a policy change between approval and call.
struct TwoRevisions(ReferenceEvaluator);

impl crate::ActionEvaluator for TwoRevisions {
    fn evaluate(&self, envelope: &crate::ActionEnvelope) -> crate::Decision {
        let mut d = self.0.evaluate(envelope);
        if envelope.operation == "tools/call" {
            d.policy_revision = "rev-call".into();
        }
        d
    }
    fn security_relevant_arguments(&self) -> Vec<String> {
        self.0.security_relevant_arguments()
    }
    fn mapping(&self, operation: &str, resource: &str) -> crate::ActionMapping {
        self.0.mapping(operation, resource)
    }
}

/// **A grant is bound to the policy revision it was approved under, and consumed by the commit it admitted.** The
/// evaluator issues under `rev-grant` and decides the call under `rev-call`: the agent's own verification does not
/// read the policy, so the transition commits; the provider's preflight refuses the call `BoundToOtherPolicy` —
/// **before** it is admitted into the actor's history — and the tool does not run. Then a second `transition_invoking`
/// for the same tool and arguments finds the first request consumed and asks again rather than re-reading its grant.
#[tokio::test]
async fn a_grant_is_bound_to_its_policy_revision_and_consumed_by_its_commit() {
    let http_port = alloc_port();
    let gossip_port = alloc_port();
    let id = NodeId::new("127.0.0.1", gossip_port).unwrap();
    let dir = std::env::temp_dir().join(format!("x3-grant-rev-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = GossipConfig::default();
    cfg.bind_port = gossip_port;
    cfg.http_port = Some(http_port);
    cfg.tls = Some({
        let mut tls_cfg = TlsConfig::default();
        tls_cfg.auto_cert_dir = dir.join("tls");
        tls_cfg
    });
    cfg.gateway_identity_issuer = Some("gw".into());
    cfg.gateway_named_tokens = vec![GatewayNamedToken::new("alice", "alice-secret", vec!["grant:read".into(), "grant:issue".into()])];
    cfg.persistence.get_or_insert_with(crate::test_util::memory);
    let a = Arc::new(GossipAgent::new(id.clone(), cfg));
    let tool = format!("tool:deploy@{id}");
    let node_principal = crate::agent::gateway_caller::node_principal(&id);
    let journal = dir.join("evidence.log");
    a.with_evidence_journal(EvidenceJournal::open(journal.clone(), EvidenceProfile::Strict).unwrap());
    a.with_action_evaluator(Arc::new(TwoRevisions(
        ReferenceEvaluator::new("rev-grant")
            .with_catalogue("cat-grant", "1")
            .map_action("tools/call", "*")
            .map_action("grant.issue", "*")
            .allow(Rule::new(&node_principal, "tools/call", &tool).requiring_grant())
            .allow(Rule::new(SUPERVISOR, "grant.issue", &tool)),
    )));
    let mut entitlements = EntitlementTable::new();
    entitlements.entitle_grants(PrincipalId::new(&node_principal).unwrap());
    let gate = ExecutionGate::strict(ResourceAuthority::new("unused", 1), ResourceTier::Serialised, ClockModel { skew_ms: 500 },
        FreshnessPolicy { freshness_ms: 120_000, interval_ms: 30_000, delivery_ms: 10_000 }).unwrap();
    a.with_execution_authority(Arc::new(ExecutionAuthority::new(gate, GrantVerifier::new(entitlements), TrustedExternalIssuers::new())));
    a.with_provider_enforcement();
    a.start().await.unwrap();
    crate::agent::grant_test_signer::register(&a, &dir.join("tls"));
    let ran = Arc::new(AtomicUsize::new(0));
    let ran2 = Arc::clone(&ran);
    let handle = a.mcp().register_mcp_tool("deploy", serde_json::json!({"type": "object"}), move |_| {
        let ran = Arc::clone(&ran2);
        async move { ran.fetch_add(1, Ordering::SeqCst); Ok(serde_json::json!("deployed")) }
    });
    std::mem::forget(handle);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let sm = a.agent_state_machine(policy(10_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let args = serde_json::json!({"env": "prod"});
    let agent_principal = node_principal.clone();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let first_request = issue_pending(Arc::clone(&a), http_port, agent_principal.clone()).await;
    let mandate_json = waiting.await.unwrap().expect("verified at the agent").expect("a grant");
    let presented: crate::agent::gateway_authority::PresentedMandate = serde_json::from_value(mandate_json.clone()).unwrap();
    assert_eq!(presented.grant.mandate.grant_binding().unwrap().policy_revision.as_deref(), Some("rev-grant"));
    // The call: the provider decides under rev-call — refused by name, before admission, and the tool does not run.
    let resource = format!("tool:deploy@{id}");
    let payload = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": args}}).to_string();
    let reply = a.service().rpc_call_with_mandate(id.clone(), "mcp.invoke", payload.into_bytes(), &mandate_json, &resource, Duration::from_secs(5)).await.unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert!(reply["error"]["message"].as_str().unwrap_or("").contains("bound to policy revision \"rev-grant\""), "{reply}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the tool did not run");
    assert!(until(|| records(&journal).iter().any(|r| r.enforcement_point == "provider"), Duration::from_secs(5)).await);
    let provider: Vec<_> = records(&journal).into_iter().filter(|r| r.enforcement_point == "provider").collect();
    assert!(provider.iter().all(|r| r.decision != crate::agent::action_evaluator::DecisionKind::Permit), "no permit was recorded for a call bound to another revision: {provider:?}");
    assert!(provider.iter().any(|r| r.mandate_digest.is_some()), "the refused grant's hash is on its record");
    // Consumed: the same tool and arguments ask again — a second request, not the first grant re-read.
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{first_request}/consumed")).is_some(), "the first request is marked consumed");
    sm.transition(ExecutionState::Reflecting).await.unwrap();
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm3, args3) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm3.transition_invoking("deploy", &args3).await });
    let second_request = issue_pending(Arc::clone(&a), http_port, agent_principal.clone()).await;
    assert_ne!(second_request, first_request, "a new request, not the consumed one");
    waiting.await.unwrap().expect("the second grant verified").expect("a grant");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Wait for a fresh (unanswered, unconsumed) request under the agent, issue it as the supervisor, return its id.
async fn issue_pending(a: Arc<GossipAgent>, http_port: u16, agent_principal: String) -> String {
    issue_pending_for(a, http_port, agent_principal, None).await
}
async fn issue_pending_for(a: Arc<GossipAgent>, http_port: u16, agent_principal: String, ttl_secs: Option<u64>) -> String {
    let prefix = format!("grant/{agent_principal}/");
    let fresh = |a: &GossipAgent| -> Option<String> {
        let entries = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix);
        entries.iter().find_map(|(k, _)| {
            let rest = k.strip_prefix(prefix.as_str())?;
            if rest.contains('/') { return None; }
            let answered = entries.iter().any(|(s, _)| s.as_ref() == format!("{k}/issued") || s.as_ref() == format!("{k}/consumed")) || crate::agent::grant_refusals::at(&a.task_ctx, k).is_some();
            (!answered).then(|| rest.to_string())
        })
    };
    assert!(until(|| fresh(&a).is_some(), Duration::from_secs(5)).await, "a fresh request is written");
    let request = fresh(&a).unwrap();
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{request}"), Some(ttl_secs.map_or_else(|| serde_json::json!({"decision": "issue"}), |s| serde_json::json!({"decision": "issue", "ttl_secs": s})))).await;
    assert_eq!(status, 200, "{body}");
    request
}

use crate::test_util::{kv_dir_under, restore_start_snapshot, sabotage_exit_snapshot};

/// **A restart that keeps only the WAL replays the request, the grant and the door's marker** (external review
/// 2026-10-31, R2). Every restart gate before this one — the test above, `test --faults restart`, the replica gate —
/// went through `shutdown()`, whose exit snapshot is taken from the **store**: a record the store held and the WAL
/// never took was carried over by that snapshot, so those gates proved the exit-snapshot path and not the WAL (with
/// the WAL append removed from `write_owned_kv`, all of them pass). Here the exit snapshot is made to fail, the start
/// snapshot is put back, and the restart replays start snapshot + WAL tail: each record is back only if it reached
/// the WAL. Seen failing with that same plant.
#[tokio::test]
async fn a_restart_that_keeps_only_the_wal_replays_the_request_the_grant_and_the_door_marker() {
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, _j, ran) = node_with(http_port, opts.clone()).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let sm = a.agent_state_machine(policy(20_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (mandate, request) = granted(&a, http_port, &sm, &args).await;
    assert!(call_deploy(&a, None, &mandate, &args).await.is_ok(), "one execution under the grant");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    let held = |a: &GossipAgent| -> Vec<String> {
        let mut keys: Vec<String> = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().map(|(k, _)| k.to_string()).collect();
        keys.sort();
        keys
    };
    let before = held(&a);
    for want in [request.as_str(), "/issued", "/consumed", "/used/provider"] {
        assert!(before.iter().any(|k| k.ends_with(want)), "the node holds {want}: {before:?}");
    }
    // The crash: the exit snapshot fails, so only the WAL carries the records across.
    let kv_dir = kv_dir_under(&dir.join("persist"));
    sabotage_exit_snapshot(&kv_dir);
    a.shutdown().await;
    drop(sm);
    drop(a);
    tokio::time::sleep(Duration::from_millis(200)).await;
    restore_start_snapshot(&kv_dir);
    let (a, _j, _ran) = node_with(http_port, opts).await;
    let after = held(&a);
    for k in &before {
        assert!(after.contains(k), "{k} did not come back from the WAL alone; after the restart: {after:?}");
    }
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A grant's use is on disk before the work runs, or the work does not run** (external review 2026-10-31, F2;
/// decision D2). The WAL writer is poisoned, so no append reaches the disk; a protected call under a valid grant is
/// then **refused by name** — before this, the marker's append was dropped and counted and the call ran, so after a
/// crash the door had forgotten the use. The refusal is a decision on the record; the in-memory claim is spent (a
/// second presentation is `GrantUsed`); the tool ran nothing. Seen failing with the marker's write back on
/// `append_try`: the call succeeded.
#[tokio::test]
async fn a_protected_call_is_refused_when_its_grant_use_cannot_be_made_durable() {
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, journal, ran) = node_with(http_port, opts).await;
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let sm = a.agent_state_machine(policy(20_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (mandate, _request) = granted(&a, http_port, &sm, &args).await;
    // The disk goes away: every append is refused from here.
    a.task_ctx.wal.get().expect("the node persists").poison_for_test("r3: the disk is gone").await.unwrap();
    let err = call_deploy(&a, None, &mandate, &args).await.expect_err("a use that cannot be recorded durably does not run");
    assert!(err.contains("not recorded durably"), "the refusal names the reason: {err}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the tool ran nothing");
    // A refusal is answered first and recorded right after.
    a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
    let denied = records(&journal).into_iter().filter(|r| r.reason.contains("not recorded durably")).count();
    assert_eq!(denied, 1, "the refusal is a decision on the record");
    // Nothing ran, so the use is not spent: once the disk is back (a repairing snapshot un-poisons the writer), the
    // same grant runs once — and the marker is on the WAL this time. A spent claim here would answer `GrantUsed`
    // and make the supervisor re-issue for a tool that never ran.
    a.task_ctx.wal.get().unwrap().trigger_snapshot().await.expect("the repairing snapshot");
    assert!(call_deploy(&a, None, &mandate, &args).await.is_ok(), "the retry after repair runs");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "once");
    let again = call_deploy(&a, None, &mandate, &args).await.expect_err("spent now");
    assert!(again.contains("used"), "the use is on the record: {again}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A revocation the disk will not take is refused by name, and the retried one survives a restart that keeps only
/// the WAL** (external review 2026-10-31, #713's review, finding 1 — the sibling of the use marker). Before this, the
/// route answered `200 {"ok":true,"local_durability":"failed"}`, the execution record said completed, and a restart
/// over the WAL alone had no revocation: the call under the revoked grant ran. Now: the writer poisoned, the
/// revoke answers `503 not_durable` and its execution record says failed; the revocation stands all the same, in the store and sent, and a retry is asked for while the disk is gone
/// (the call is refused in this process); the disk repaired, the retried revoke answers `200`; after the WAL-only
/// restart the call under the grant is refused. Seen failing with the records back on `kv_set_with_receipt`: the
/// poisoned revoke answered `200`.
#[tokio::test]
async fn a_revocation_the_disk_will_not_take_is_refused_and_the_retried_one_survives_a_wal_only_restart() {
    use crate::test_util::{kv_dir_under, restore_start_snapshot, sabotage_exit_snapshot};
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, journal, ran) = node_with(http_port, opts.clone()).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let sm = a.agent_state_machine(policy(60_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (mandate, request) = granted(&a, http_port, &sm, &args).await;
    let path = format!("/gateway/grants/{agent_principal}/{request}/revoke");
    let revoke = |reason: &str| supervisor(http_port, "alice-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"reason": reason})));
    a.task_ctx.wal.get().unwrap().poison_for_test("the disk is gone").await.unwrap();
    let (status, body) = revoke("disk gone").await;
    assert_eq!(status, 503, "a revocation the disk will not take is refused by name: {body}");
    assert_eq!(body["error"], "not_durable", "{body}");
    let detail = body["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("revocation not recorded durably") && detail.contains("a restart does not forget it"), "{body}");
    // Whichever came first, the node's own loop or the failure: the records are in the store and sent, and the disk is still asked for them.
    let base = format!("grant/{agent_principal}/{request}");
    assert!(crate::agent::grant_revocations::stands_whole(&a.task_ctx, &base));
    a.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
    let failed = records(&journal).iter().filter(|r| r.execution == crate::agent::action_evaluator::Execution::Failed).count();
    assert_eq!(failed, 1, "the execution record says the revocation was not completed");
    // In this process the revocation stands: the checkpoint was offered to the authority before the write.
    let err = call_deploy(&a, None, &mandate, &args).await.expect_err("revoked here");
    assert!(err.contains("revoked") || err.contains("checkpoint"), "{err}");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    let (status, body) = revoke("still gone").await;
    assert_eq!((status, body["error"].as_str()), (503, Some("not_durable")), "it stands, and not on the disk: {body}");
    // The disk is back; the operator retries, and this time the records are on the WAL.
    a.task_ctx.wal.get().unwrap().trigger_snapshot().await.unwrap();
    let (status, body) = revoke("retried").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(revoke("and again").await.1["error"], "already_revoked");
    let kv_dir = kv_dir_under(&dir.join("persist"));
    sabotage_exit_snapshot(&kv_dir);
    a.shutdown().await;
    drop(sm);
    drop(a);
    tokio::time::sleep(Duration::from_millis(300)).await;
    restore_start_snapshot(&kv_dir);
    let (a, _j, ran) = node_with(http_port, opts).await;
    let err = call_deploy(&a, None, &mandate, &args).await.expect_err("the revocation survived a restart that kept only the WAL");
    assert!(err.contains("revoked") || err.contains("checkpoint") || err.contains("not established"), "{err}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the revoked grant ran nothing after the restart");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A `consumed` the disk will not take refuses the invocation and leaves the grant un-consumed** (#713's review,
/// finding 2). A lost `consumed` does not fail safe: `await_grant` re-honours the un-consumed request and the tool
/// is admitted again, and a provider with no door has nothing else to remember a use by. So the marker is on disk
/// before the commit, or the agent does not invoke — refused by name — and once the disk is repaired the same call
/// consumes once, without asking again. Seen failing with `consumed` back on `append_try`: the first call ran.
#[tokio::test]
async fn a_consumed_marker_the_disk_will_not_take_refuses_the_invocation_and_leaves_the_grant_unconsumed() {
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, _j, _ran) = node_with(http_port, opts).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let requests = |a: &GossipAgent| crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().filter(|(k, _)| k.matches('/').count() == 2).count();
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let sm = a.agent_state_machine(policy(60_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    // The request is written and the grant issued with the disk healthy; then the disk goes away before the agent
    // reads its answer.
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    assert!(until(|| requests(&a) == 1, Duration::from_secs(5)).await);
    waiting.abort();
    let _ = waiting.await;
    let request = issue_pending(Arc::clone(&a), http_port, agent_principal.clone()).await;
    a.task_ctx.wal.get().unwrap().poison_for_test("the disk is gone").await.unwrap();
    let err = sm.transition_invoking("deploy", &args).await.expect_err("a consumed marker the disk will not take refuses the invocation");
    assert!(matches!(&err, PolicyViolation::GrantNotPresented(t) if t.contains("not recorded durably")), "{err}");
    assert_eq!(sm.state(), ExecutionState::Planning, "no commit");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/consumed")).is_none(), "the grant is left un-consumed");
    // The disk is back: the same call consumes the one request once and commits.
    a.task_ctx.wal.get().unwrap().trigger_snapshot().await.unwrap();
    sm.transition_invoking("deploy", &args).await.expect("consumed once the disk is back").expect("a grant");
    assert_eq!(requests(&a), 1, "the agent did not ask again");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/consumed")).is_some());
    assert_eq!(sm.state(), ExecutionState::Invoking { tool: "deploy".into() });
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **An answer the disk will not take is no answer** (#713's review, round 2). With the writer poisoned, a refusal
/// answers `503 not_durable` and writes no `refused` record — the request is still pending and the agent still waits —
/// and an issue answers `503` from its checkpoint write, with no `issued` record; the writer repaired, the refusal
/// lands. Seen failing with `refused` back on `write_record`: `200`.
#[tokio::test]
async fn an_answer_the_disk_will_not_take_is_refused_and_the_request_stays_pending() {
    let (http_port, gossip_port) = (alloc_port(), alloc_port());
    let opts = Opts { gossip_port: Some(gossip_port), persist: true, ..Opts::default() };
    let dir = std::env::temp_dir().join(format!("x3-grant-{gossip_port}"));
    let _ = std::fs::remove_dir_all(&dir);
    let (a, _j, _ran) = node_with(http_port, opts).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let requests = |a: &GossipAgent| crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().filter(|(k, _)| k.matches('/').count() == 2).count();
    let args = serde_json::json!({"env": "prod", "replicas": 3});
    let sm = a.agent_state_machine(policy(60_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    assert!(until(|| requests(&a) == 1, Duration::from_secs(5)).await);
    let request = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().find_map(|(k, _)| k.strip_prefix(prefix.as_str()).filter(|r| !r.contains('/')).map(str::to_string)).unwrap();
    let path = format!("/gateway/grants/{agent_principal}/{request}");
    let decide = |decision: &str| supervisor(http_port, "alice-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": decision, "ttl_secs": 60, "reason": "disk"})));
    a.task_ctx.wal.get().unwrap().poison_for_test("the disk is gone").await.unwrap();
    let (status, body) = decide("issue").await;
    assert_eq!(status, 503, "an issue the disk will not take: {body}");
    assert_eq!(body["error"], "not_durable", "{body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/issued")).is_none(), "no grant stands");
    let (status, body) = decide("refuse").await;
    assert_eq!(status, 503, "a refusal the disk will not take: {body}");
    assert_eq!(body["error"], "not_durable", "{body}");
    assert!(mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{request}/refused")).is_none(), "no answer stands");
    assert!(!waiting.is_finished(), "the agent still waits on its pending request");
    // The disk is back: the refusal lands and the agent is refused.
    a.task_ctx.wal.get().unwrap().trigger_snapshot().await.unwrap();
    let (status, body) = decide("refuse").await;
    assert_eq!(status, 200, "{body}");
    let err = waiting.await.unwrap().expect_err("refused");
    assert!(matches!(err, PolicyViolation::GrantRefused(_)), "{err}");
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// **An answer that was sent is not taken back** (the review of #1219, J1; the reviewer's probe): a member holds the key of the answer with the
/// latest stamp there is, so that the store does not hold this node's record when it is read back, and the route answers `503 superseded`; but
/// it was sent, and the agent at the other node has it (the order is made: the member writes once the agent has gone by the answer). The grant stays the issuing node's: it is shown, not issued again, and revoked, and the call is
/// refused. A refusal stays its answer too, and the agent stops. Seen failing first: the grant was neither issued again nor revoked, `409`
/// for both, and the call ran.
///
/// Where the member's record came to the agent's node first, no refusal is heard there: the agent waits to the end of its request, as the
/// answer says, and the issuing node's answer is the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_that_was_sent_is_not_taken_back() {
    for (decision, first) in [("issue", false), ("refuse", false), ("refuse", true)] {
        let http = [alloc_port(), alloc_port()];
        let cert_dir = std::env::temp_dir().join(format!("x3-grant-sent-{}", http[0]));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (a, ..) = node_with(http[0], Opts { cert_dir: Some(cert_dir.clone()), persist: true, fleet_grants: true, ..Opts::default() }).await;
        let (b, _, ran) = node_with(http[1], Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![a.node_id().clone()], fleet_grants: true, ..Opts::default() }).await;
        GrantedAcross::know(&a, &b).await;
        let sm = b.agent_state_machine(policy(if first { 4_000 } else { 20_000 }));
        sm.transition(ExecutionState::Planning).await.unwrap();
        let waiting = tokio::spawn(async move { sm.transition_invoking("deploy", &GrantedAcross::args()).await });
        let prefix = format!("grant/{}/", crate::agent::gateway_caller::node_principal(b.node_id()));
        let asked = || crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().map(|(k, _)| k.to_string()).next();
        assert!(until(|| asked().is_some(), Duration::from_secs(10)).await);
        let key = asked().unwrap();
        crate::agent::grant_test_signer::past_the_start_fence(http[0]);
        let record = format!("{key}/{}", if decision == "issue" { "issued" } else { "refused" });
        let plant = |at: &GossipAgent| crate::store::apply_and_notify(&at.task_ctx.kv_state, &crate::framing::make_gossip_update_stamped(b.node_id(), 1, Arc::from(record.as_str()), bytes::Bytes::from_static(b"~"), false, u64::MAX));
        let path = format!("/gateway/{}", key.replacen("grant/", "grants/", 1));
        let decide = || supervisor(http[0], "alice-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": decision, "ttl_secs": 600, "reason": "freeze"})));
        let heard = async { tokio::time::timeout(Duration::from_secs(25), waiting).await.unwrap().unwrap() };
        let ((status, body), answer) = if first {
            plant(&a);
            plant(&b);
            tokio::join!(decide(), heard)
        } else {
            let hold = super::grants::hold_before_read_back(a.node_id(), &record);
            tokio::join!(decide(), async {
                let answer = heard.await;
                plant(&a);
                drop(hold);
                answer
            })
        };
        let request = key.rsplit('/').next().unwrap();
        let (_, row) = supervisor(http[0], "alice-secret", reqwest::Method::GET, &format!("/gateway/grants/issued/{request}"), None).await;
        let again = decide().await;
        let revoked = supervisor(http[0], "alice-secret", reqwest::Method::POST, &format!("{path}/revoke"), Some(serde_json::json!({"reason": "freeze"}))).await;
        let said = match &answer {
            Ok(Some(mandate)) => {
                assert!(until(|| crate::agent::grant_revocations::is_barred(&b.task_ctx, &key), Duration::from_secs(10)).await);
                call_deploy(&b, None, mandate, &GrantedAcross::args()).await.map_or_else(|e| e, |_| "ran".into())
            }
            other => format!("{other:?}"),
        };
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!((status, body["error"].as_str()), (503, Some("superseded")), "{decision}: {body}");
        assert!(!body["detail"].as_str().unwrap().contains("applied nothing"), "{decision}: {body}");
        assert_eq!((again.0, again.1["error"].as_str()), (409, Some("already_answered")), "{decision}");
        if decision == "issue" {
            assert_eq!((&row["grants"][0]["state"], revoked.0), (&"live".into(), 200), "{row}, {}", revoked.1);
            assert!(ended(&said), "{said}");
        } else {
            assert_eq!((&row["grants"][0]["state"], revoked.1["error"].as_str()), (&"refused".into(), Some("not_issued")), "{row}");
            assert!(if first { said.contains("GrantNotPresented") } else { said.contains("GrantRefused") && said.contains("freeze") }, "heard first {first}: {said}");
        }
        assert_eq!(ran.load(Ordering::SeqCst), 0);
    }
}

/// **A grant that was never sent is not remembered after a restart** (the confirmation of J1, T2): a member holds the key of the grant's first
/// checkpoint with the latest stamp there is, so the issue ends before the grant is written. Seen failing first: the node that restarted
/// showed the grant as live and issued it to nobody.
#[tokio::test]
async fn a_grant_that_was_never_sent_is_not_remembered_after_a_restart() {
    let http_port = alloc_port();
    let port = alloc_port();
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("x3-grant-{port}")));
    let opts = Opts { gossip_port: Some(port), persist: true, ..Opts::default() };
    let (a, ..) = node_with(http_port, opts.clone()).await;
    let sm = a.agent_state_machine(policy(2_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let waiting = tokio::spawn(async move { sm.transition_invoking("deploy", &GrantedAcross::args()).await });
    let prefix = format!("grant/{}/", crate::agent::gateway_caller::node_principal(a.node_id()));
    let asked = || crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().map(|(k, _)| k.to_string()).next();
    assert!(until(|| asked().is_some(), Duration::from_secs(10)).await);
    let key = asked().unwrap();
    crate::store::apply_and_notify(&a.task_ctx.kv_state, &crate::framing::make_gossip_update_stamped(&NodeId::new("127.0.0.1", 1).unwrap(), 1, Arc::from(format!("{key}/checkpoint")), bytes::Bytes::from_static(b"~"), false, u64::MAX));
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/{}", key.replacen("grant/", "grants/", 1)), Some(serde_json::json!({"decision": "issue", "ttl_secs": 600}))).await;
    assert!(waiting.await.unwrap().is_err());
    let held = |n: &GossipAgent| n.task_ctx.grant_decisions_spent.held(&key, n.task_ctx.hlc.decision_now_ms());
    let before = held(&a);
    GrantedAcross::stopped(a).await;
    let (a, ..) = node_with(http_port, opts).await;
    let after = held(&a);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("x3-grant-{port}")));
    assert_eq!((status, body["error"].as_str()), (503, Some("superseded")), "{body}");
    assert_eq!((before, after), (None, None));
}

/// **An agent stops for a refusal of a node it takes grants from, and for nothing else** (#1222). B takes grants of its own node alone. A,
/// another member, writes a refusal nobody signed at B's request; then B's own of another request; then one A signs in its own name. B's
/// agent waits on, and stops for what its own supervisor says. A supervisor's stream at B tells of A's signed refusal as what it is: A's.
/// Seen failing first: the agent stopped at the first of the three.
#[tokio::test]
async fn an_agent_stops_only_for_a_refusal_of_a_node_it_takes_grants_from() {
    use crate::agent::grant_refusals::Refusal;
    let http = [alloc_port(), alloc_port()];
    let cert_dir = std::env::temp_dir().join(format!("x3-grant-refusals-{}", http[0]));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let (a, ..) = node_with(http[0], Opts { cert_dir: Some(cert_dir.clone()), ..Opts::default() }).await;
    let (b, ..) = node_with(http[1], Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![a.node_id().clone()], ..Opts::default() }).await;
    GrantedAcross::know(&a, &b).await;
    let sm = b.agent_state_machine(policy(20_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let told = tokio::spawn(sse_events(format!("http://127.0.0.1:{}/gateway/grants/stream", http[1]), 2, Duration::from_secs(15)));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let waiting = tokio::spawn(async move { sm.transition_invoking("deploy", &GrantedAcross::args()).await });
    let agent_b = crate::agent::gateway_caller::node_principal(b.node_id());
    let prefix = format!("grant/{agent_b}/");
    assert!(until(|| !crate::store::scan_kv_prefix(&b.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(10)).await);
    let base = crate::store::scan_kv_prefix(&b.task_ctx.kv_state, &prefix)[0].0.to_string();
    let signed = |by: &GossipAgent, base: &str| serde_json::to_vec(&Refusal::signed(&by.task_ctx, base, "token:gw/mallory", "a member's".into(), 1).unwrap()).unwrap();
    let mut waited = Vec::new();
    for (what, record) in [("unsigned", br#"{"issuer":"token:gw/alice","reason":"a member's"}"#.to_vec()), ("copied", signed(&b, &format!("{prefix}another"))), ("A's own", signed(&a, &base))] {
        let key = format!("{base}/refused");
        assert!(a.kv().set(key.clone(), bytes::Bytes::from(record.clone())));
        assert!(until(|| mycelium_core::ops::kv_get(&b.task_ctx, &key).is_some_and(|v| v == record), Duration::from_secs(10)).await, "{what} arrived");
        tokio::time::sleep(Duration::from_millis(500)).await;
        waited.push((what, !waiting.is_finished()));
    }
    // To the stream and the lists A's signed refusal is one, in A's name. It is removed, and B's supervisor answers.
    let told = told.await.unwrap();
    assert!(a.kv().delete(format!("{base}/refused")));
    assert!(until(|| mycelium_core::ops::kv_get(&b.task_ctx, &format!("{base}/refused")).is_none(), Duration::from_secs(10)).await);
    let path = format!("/gateway/{}", base.replacen("grant/", "grants/", 1));
    let (status, body) = supervisor(http[1], "alice-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "refuse", "reason": "freeze"}))).await;
    let end = waiting.await.unwrap();
    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert!(waited.iter().all(|(_, still)| *still), "{waited:?}");
    let told: Vec<(&str, &serde_json::Value, &serde_json::Value)> = told.iter().map(|(n, d)| (n.as_str(), &d["issuer"], &d["node"])).collect();
    assert!(told.len() == 2 && told[1] == ("grant_answered", &"token:gw/mallory".into(), &a.node_id().to_string().into()), "{told:?}");
    assert_eq!(status, 200, "{body}");
    assert!(matches!(&end, Err(PolicyViolation::GrantRefused(why)) if why.contains(SUPERVISOR) && why.contains("freeze")), "{end:?}");
}

/// **The agent's own wait refuses a grant bound to other arguments**, before anything is called. The issued record under
/// its request is this node's genuine grant with one thing changed: it is bound to another call's arguments, and signed
/// again by the node that issued it. The wait answers `GrantRefused`, naming the binding, and the agent does not enter
/// `Invoking`. Seen failing with the binding check skipped at this point only.
#[tokio::test]
async fn the_agents_wait_refuses_a_grant_bound_to_other_arguments() {
    use crate::agent::action_evaluator::hex32;
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let args = serde_json::json!({"env": "staging", "replicas": 1});
    let other = serde_json::json!({"env": "prod", "replicas": 300});
    // The agent asks, and stops waiting; its request stands.
    let sm = a.agent_state_machine(policy(30_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    assert!(until(|| !crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).is_empty(), Duration::from_secs(5)).await);
    waiting.abort();
    let _ = waiting.await;
    let request_key = crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().map(|(k, _)| k.to_string()).find(|k| k.matches('/').count() == 2).unwrap();
    let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{}", request_key.rsplit('/').next().unwrap()), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 200, "{body}");
    // The same grant, bound to the other call.
    let issued_key = format!("{request_key}/issued");
    let grant: crate::mandate::grant::SignedMandateGrant = serde_json::from_slice(&a.kv().get(&issued_key).expect("issued")).unwrap();
    let (ours, theirs) = (hex32(&crate::arguments_digest(&args)), hex32(&crate::arguments_digest(&other)));
    let mut m = grant.mandate.clone();
    m.operations = m.operations.iter().map(|o| o.replace(&ours, &theirs)).collect();
    assert_ne!(m.operations, grant.mandate.operations, "the binding is changed");
    let rebound = serde_json::to_vec(&crate::mandate::test_sign::grant(&a.task_ctx.tls.get().unwrap().signing_key(), m, a.fleet_id().unwrap())).unwrap();
    assert!(a.kv().set(issued_key, bytes::Bytes::from(rebound)));
    // It asks again for its own arguments: its standing request, and the re-bound grant.
    drop(sm);
    let sm = a.agent_state_machine(policy(30_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let waited = tokio::time::timeout(Duration::from_secs(10), sm.transition_invoking("deploy", &args)).await.expect("answered at once, not waited out");
    assert!(matches!(&waited, Err(crate::PolicyViolation::GrantRefused(why)) if why.contains("bound to arguments")), "{waited:?}");
    assert_eq!(sm.state(), ExecutionState::Planning, "the agent does not enter Invoking");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    a.shutdown().await;
}

/// **The agent's wait does not take a request asked before identity-and-lifecycle I3 as its own, the pre-I3 request is
/// not issued, and the provider refuses a grant bound to the older digest** (identity-and-lifecycle §9 O5, closing I3's
/// window, `deprecations.md` §241). A standing request recorded with the legacy digest — as a pre-I3 node wrote it, for
/// arguments whose two forms differ — is not the request the agent waits on when it asks again: a second request is
/// written, naming the RFC 8785 digest. An issue on the pre-I3 request is refused `arguments_unverified`. The wait's
/// grant, as this node issued such a grant in the window (re-bound to the legacy digest, re-signed by this node's key),
/// presented at the provider with this node's possession proof, is refused there by name and nothing runs; the genuine
/// grant then runs once. Seen failing first on the window's code (the wait reused the
/// pre-I3 request, no second one written), and the issue refusal on the first fix (`200`); then passing.
#[tokio::test]
async fn the_agents_wait_does_not_reuse_a_request_asked_before_i3() {
    let http_port = alloc_port();
    let (a, _journal, ran) = node(http_port).await;
    let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
    let prefix = format!("grant/{agent_principal}/");
    let requests = |a: &GossipAgent| crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).into_iter().filter(|(k, _)| k.matches('/').count() == 2).collect::<Vec<_>>();
    let args = serde_json::json!({"\u{ff01}": "prod", "\u{1F600}": 3});
    let legacy = crate::agent::action_evaluator::hex32(&crate::agent::gateway_authority::serde_json_digest(&args));
    assert_ne!(legacy, crate::agent::action_evaluator::hex32(&crate::arguments_digest(&args)), "the two forms differ");
    // A window long enough that the pre-I3 request is still standing, and decidable, when it is answered below.
    let sm = a.agent_state_machine(policy(30_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    assert!(until(|| requests(&a).len() == 1, Duration::from_secs(5)).await);
    waiting.abort();
    let _ = waiting.await;
    // The record as a pre-I3 node wrote it: the legacy digest.
    let (key, bytes) = requests(&a).remove(0);
    let old = key.rsplit('/').next().unwrap().to_string();
    let mut record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    record["arguments_digest"] = serde_json::json!(legacy);
    assert!(a.kv().set(key.to_string(), crate::agent::grant_requests::resigned(&a.task_ctx, &record)));
    drop(sm);
    let sm = a.agent_state_machine(policy(30_000));
    sm.transition(ExecutionState::Planning).await.unwrap();
    let (sm2, args2) = (Arc::clone(&sm), args.clone());
    let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
    let second = until(|| requests(&a).len() == 2, Duration::from_secs(5)).await;
    // An issue on the pre-I3 request: refused, as `dev` refuses it.
    let (old_status, old_body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{old}"), Some(serde_json::json!({"decision": "issue"}))).await;
    // The new request answered: the wait's own.
    let new = requests(&a).into_iter().map(|(k, _)| k.rsplit('/').next().unwrap().to_string()).find(|r| *r != old);
    if let Some(new) = &new {
        let (status, body) = supervisor(http_port, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_principal}/{new}"), Some(serde_json::json!({"decision": "issue"}))).await;
        assert_eq!(status, 200, "{body}");
    }
    let waited = waiting.await.unwrap();
    // The wait's grant as this node issued it in the window: bound to the legacy digest, presented at the provider with
    // this node's possession proof over the RFC 8785 digest, as its agent would present it.
    let resource = format!("tool:deploy@{}", a.node_id());
    let jcs = crate::agent::action_evaluator::hex32(&crate::arguments_digest(&args));
    let windowed = match &waited {
        Ok(Some(mandate)) => {
            let grant: crate::mandate::grant::SignedMandateGrant = serde_json::from_value(mandate["grant"].clone()).unwrap();
            let key = a.task_ctx.tls.get().unwrap().signing_key();
            let mut m = grant.mandate.clone();
            m.operations = m.operations.iter().map(|o| o.replace(&jcs, &legacy)).collect();
            let request_bytes = crate::possession_request("tools/call", &resource, &crate::arguments_digest(&args));
            let proof = crate::mandate::test_sign::possession(&key, &m, &request_bytes, a.fleet_id().unwrap());
            Some(serde_json::to_value(crate::PresentedMandate::new(crate::mandate::test_sign::grant(&key, m, a.fleet_id().unwrap()), &proof)).unwrap())
        }
        _ => None,
    };
    let windowed_called = match &windowed {
        Some(mandate) => call_deploy(&a, None, mandate, &args).await,
        None => Err("no grant to re-bind".into()),
    };
    let ran_after_windowed = ran.load(Ordering::SeqCst);
    let called = match &waited {
        Ok(Some(mandate)) => call_deploy(&a, None, mandate, &args).await,
        other => Err(format!("{other:?}")),
    };
    a.shutdown().await;
    assert!(second, "REUSE: the wait reused the pre-I3 request rather than asking again");
    assert_eq!((old_status, old_body["error"].as_str()), (409, Some("arguments_unverified")), "ISSUE: the pre-I3 request was issued: {old_body}");
    let refusal = windowed_called.as_ref().expect_err("PROVIDER: the grant bound to the legacy digest ran");
    assert!(refusal.contains("bound"), "PROVIDER: refused as bound to other arguments: {refusal}");
    assert_eq!(ran_after_windowed, 0, "nothing ran under the legacy-bound grant");
    assert!(called.is_ok(), "the new request's grant: {called:?}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

/// **A revoke revokes the grant its path names, never a genuine one copied under it** (the owner-signed rule's (b):
/// the body against the key). Node A issues two grants for B's agent, `r1` and `r2` — same issuer, same holder.
/// Node B, a member, copies `r2`'s genuine issued record over `r1`'s; the copy reaches A by gossip. The supervisor
/// revokes `r1` at A: the record at `r1`'s key verifies under A's key and names B as holder, but its term is `r2`.
/// It is refused `unreadable_grant` by name and counted, nothing is written under `r1` (no
/// checkpoint), both grants still run at B, and the honest revoke of `r2` at its own key is answered `200`.
/// (A has forgotten issuing `r1`, as a node without `[persistence]` does over a restart; one that remembers goes by that.) Seen
/// failing first with the term and scope check removed: the revoke answered `200`, `r1`'s revocation was written,
/// and `r2` — the grant nobody revoked — was refused `revoked` at B while `r1` ran.
#[tokio::test]
async fn a_revoke_refuses_a_genuine_grant_copied_under_another_request() {
    tokio::time::timeout(Duration::from_secs(120), async {
        let (http_a, http_b) = (alloc_port(), alloc_port());
        let cert_dir = std::env::temp_dir().join(format!("x3-grant-copied-{http_a}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (a, _ja, _ran_a) = node_with(http_a, Opts { cert_dir: Some(cert_dir.clone()), ..Opts::default() }).await;
        let (b, _jb, ran_b) = node_with(http_b, Opts { cert_dir: Some(cert_dir.clone()), bootstrap: vec![a.node_id().clone()], fleet_grants: true, ..Opts::default() }).await;
        let knows = |x: &GossipAgent, n: &NodeId| x.task_ctx.peer_keys.pin().get(n).is_some_and(|k| !k.is_empty());
        assert!(until(|| knows(&a, b.node_id()) && knows(&b, a.node_id()), Duration::from_secs(15)).await, "the two nodes learned each other's keys");
        let sm = b.agent_state_machine(policy(15_000));
        // B mints the requests, so A's start fence is up for them.
        crate::agent::grant_test_signer::past_the_start_fence(http_a);
        let agent_b = crate::agent::gateway_caller::node_principal(b.node_id());
        let mut grants = Vec::new();
        for replicas in [1, 2] {
            sm.transition(ExecutionState::Planning).await.ok();
            let args = serde_json::json!({"env": "prod", "replicas": replicas});
            let (sm2, args2) = (Arc::clone(&sm), args.clone());
            let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
            let request = issue_pending(Arc::clone(&a), http_a, agent_b.clone()).await;
            let mandate = waiting.await.unwrap().expect("B's agent verified A's grant").expect("a grant");
            grants.push((request, mandate, args));
        }
        let [(r1, m1, args1), (r2, m2, args2)] = <[_; 2]>::try_from(grants).unwrap();
        let get = |x: &GossipAgent, k: &str| mycelium_core::ops::kv_get(&x.task_ctx, k);
        let (issued1, issued2) = (format!("grant/{agent_b}/{r1}/issued"), format!("grant/{agent_b}/{r2}/issued"));
        let cp1 = format!("grant/{agent_b}/{r1}/checkpoint");
        assert!(until(|| get(&b, &issued2).is_some(), Duration::from_secs(10)).await);
        // B, a member, copies r2's genuine record over r1's; the copy reaches A by gossip.
        let genuine2 = get(&b, &issued2).unwrap();
        assert!(b.kv().set(issued1.clone(), genuine2.clone()));
        assert!(until(|| get(&a, &issued1).as_deref() == Some(&genuine2[..]), Duration::from_secs(10)).await, "the copy reached A");
        // What a node that does not remember issuing it has to go by.
        a.task_ctx.grant_decisions_spent.forget_for_test(&format!("grant/{agent_b}/{r1}"));
        let (status, body) = supervisor(http_a, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{r1}/revoke"), Some(serde_json::json!({"reason": "freeze"}))).await;
        // Whatever A now holds at r1's checkpoint key has reached B before the grants are presented there.
        assert!(until(|| get(&a, &cp1).is_some() && get(&b, &cp1) == get(&a, &cp1), Duration::from_secs(10)).await, "A's checkpoint at r1 reached B");
        let r1_revoked_at_a = get(&a, &cp1).is_some_and(|b| String::from_utf8_lossy(&b).contains(r#""seq":2"#));
        let counted = a.task_ctx.grant_issued_refused.revoke.load(Ordering::Relaxed);
        let (_, stats) = supervisor(http_a, "alice-secret", reqwest::Method::GET, "/stats", None).await;
        let ran1 = call_deploy(&b, None, &m1, &args1).await;
        let ran2 = call_deploy(&b, None, &m2, &args2).await;
        let (honest, honest_body) = supervisor(http_a, "alice-secret", reqwest::Method::POST, &format!("/gateway/grants/{agent_b}/{r2}/revoke"), None).await;
        a.shutdown().await;
        b.shutdown().await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!((status, body["error"].as_str()), (409, Some("unreadable_grant")), "COPIED: a revoke of r1 acted on r2's grant: {body}");
        assert!(body["detail"].as_str().is_some_and(|m| m.contains(&r2)), "the refusal names the term the record carries: {body}");
        assert!(!r1_revoked_at_a, "COPIED: r1 was recorded revoked on the strength of r2's grant");
        assert_eq!(counted, 1, "the refusal is counted");
        assert_eq!(stats["grant_issued_refused"]["revoke"], 1, "and on /stats: {}", stats["grant_issued_refused"]);
        assert!(ran2.is_ok(), "COPIED: r2 — revoked by nobody — was refused: {ran2:?}");
        assert!(ran1.is_ok(), "r1 still runs: nothing revoked it: {ran1:?}");
        assert_eq!(ran_b.load(Ordering::SeqCst), 2);
        assert_eq!(honest, 200, "the honest revoke of r2 at its own key: {honest_body}");
    })
    .await
    .expect("bounded");
}

/// **The agent's wait takes only a grant that names its request** (the owner-signed rule's (b) at the wait). The
/// agent's first request is issued and consumed; it asks again with the same tool and arguments, and the second
/// request is left unanswered. A member copies the first grant — genuine, the same holder, the same binding — under
/// the second request's `…/issued`. The wait reads it as absent, counts it, and runs out: no call is admitted on a
/// request nobody answered. Seen failing first with the check removed: the wait returned the first grant as the
/// second request's, and the second request was consumed.
#[tokio::test]
async fn the_agents_wait_reads_a_grant_copied_from_another_request_as_absent() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let http_port = alloc_port();
        let (a, _journal, _ran) = node(http_port).await;
        let agent_principal = crate::agent::gateway_caller::node_principal(a.node_id());
        let sm = a.agent_state_machine(policy(3_000));
        sm.transition(ExecutionState::Planning).await.unwrap();
        let args = serde_json::json!({"env": "prod", "replicas": 3});
        let (_m1, r1) = granted(&a, http_port, &sm, &args).await;
        let genuine1 = mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{agent_principal}/{r1}/issued")).unwrap();
        sm.transition(ExecutionState::Planning).await.ok();
        let (sm2, args2) = (Arc::clone(&sm), args.clone());
        let waiting = tokio::spawn(async move { sm2.transition_invoking("deploy", &args2).await });
        let prefix = format!("grant/{agent_principal}/");
        let second = || {
            crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &prefix).iter().find_map(|(k, _)| {
                let rest = k.strip_prefix(prefix.as_str())?;
                (!rest.contains('/') && rest != r1).then(|| rest.to_string())
            })
        };
        assert!(until(|| second().is_some(), Duration::from_secs(5)).await, "a second request is written");
        let r2 = second().unwrap();
        assert!(a.kv().set(format!("{prefix}{r2}/issued"), genuine1));
        let waited = waiting.await.unwrap();
        let consumed = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{prefix}{r2}/consumed")).is_some();
        let counted = a.task_ctx.grant_issued_refused.agent_wait.load(Ordering::Relaxed);
        a.shutdown().await;
        assert!(matches!(&waited, Err(PolicyViolation::GrantNotPresented(_))), "COPIED: the wait took r1's grant as r2's: {waited:?}");
        assert!(!consumed, "COPIED: r2 was consumed on r1's grant");
        assert!(counted >= 1, "the copy is counted where the wait read it");
        assert!(format!("{waited:?}").contains("not for request"), "the expiry names what was seen: {waited:?}");
    })
    .await
    .expect("bounded");
}

/// **A member's stamp does not stop the work of standing mandates, nor have calls under them refused** (the decision clock, 2027-01-01). One
/// member sends a write stamped far ahead every half second; the operator says every half second that the right stands. Not so today: for as long as
/// the member writes, each word of the operator reads as old.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_stamp_does_not_stop_work_under_a_standing_mandate() {
    use crate::mandate::authority::{AuthorizedWork, RevocationCheckpoint};
    use crate::mandate::{Mandate, TermId};
    let cert_dir = std::env::temp_dir().join(format!("decision-clock-{}", alloc_port()));
    let _ = std::fs::remove_dir_all(&cert_dir);
    let opts = |bootstrap, operator| Opts { cert_dir: Some(cert_dir.clone()), bootstrap, operator, freshness_ms: Some(2_000), drift_ms: Some(5_000), ..Opts::default() };
    let (n, ..) = node_with(alloc_port(), opts(vec![], true)).await;
    let (member, ..) = node_with(alloc_port(), opts(vec![n.node_id().clone()], false)).await;
    GrantedAcross::know(&n, &member).await;
    let (authority, fleet) = (Arc::clone(n.task_ctx.execution_authority.get().unwrap()), n.fleet_id().unwrap());
    let wall = mycelium_core::sim_seam::wall_now_ms;
    let (said, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
    let operator = tokio::spawn({ let (n, said) = (Arc::clone(&n), Arc::clone(&said)); async move { loop {
        let c = RevocationCheckpoint { authority: PrincipalId::new(OPERATOR).unwrap(), scope: "unused".into(), seq: said.load(Ordering::SeqCst) as u64 + 1, issued_at_ms: wall(), revoked: Default::default() };
        n.offer_revocation_checkpoint(&crate::mandate::test_sign::checkpoint(&operator_key(), c, fleet));
        said.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(500)).await;
    } } });
    assert!(until(|| said.load(Ordering::SeqCst) > 0, Duration::from_secs(5)).await);
    let me = crate::agent::gateway_caller::node_principal(n.node_id());
    let (operation, resource) = ("tools/call", format!("tool:deploy@{}", n.node_id()));
    let of_work = crate::agent::gateway_authority::mandate_operation(operation, &resource);
    let m = Mandate { holder: PrincipalId::new(&me).unwrap(), established_by: PrincipalId::new(OPERATOR).unwrap(), purpose: "standing work".into(), scope: "unused".into(), operations: vec![of_work.clone()], epoch: 1, term: TermId::new("t1").unwrap(), valid_from_ms: 0, valid_until_ms: wall() + 600_000 };
    let args = GrantedAcross::args();
    let proof = n.prove_possession(&m, &crate::possession_request(operation, &resource, &crate::arguments_digest(&args))).unwrap();
    let presented = crate::PresentedMandate::new(crate::mandate::test_sign::grant(&operator_key(), m.clone(), fleet), &proof);
    let stands = || {
        let a = authority.assess_arguments(&me, operation, &resource, &args, Some(&presented), n.task_ctx.hlc.decision_now_ms(), Some(fleet), &crate::agent::gateway_member_keys(&n.task_ctx));
        matches!(a.binding.map(|b| b.state), Some(crate::agent::action_evaluator::MandateState::Established))
    };
    let ctx = Arc::clone(&n.task_ctx);
    let work = authority.begin(AuthorizedWork::new(of_work, Some(m), u64::MAX), Arc::new(move || ctx.hlc.decision_now_ms()));
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let before = (stands(), work.is_cancelled(), ahead_ms(&n));
    let writer = tokio::spawn({ let (member, stop, to) = (Arc::clone(&member), Arc::clone(&stop), Arc::clone(&n)); async move { let mut i = 0; while !stop.load(Ordering::Relaxed) {
        i += 1;
        stamp_ahead(&member, &format!("app/ahead-{i}"), &to);
        tokio::time::sleep(Duration::from_millis(500)).await;
    } } });
    assert!(until(|| ahead_ms(&n) > 0 || work.is_cancelled(), Duration::from_secs(5)).await || ahead_ms(&n) == 0);
    let (mut refused, mut ahead, began) = (0, 0, std::time::Instant::now());
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        refused += usize::from(!stands());
        ahead = ahead.max(ahead_ms(&n));
    }
    let wrote_for = began.elapsed();
    let cancelled = work.is_cancelled();
    stop.store(true, Ordering::Relaxed);
    writer.await.unwrap();
    let quiet = std::time::Instant::now();
    let again = until(stands, Duration::from_secs(20)).await.then(|| quiet.elapsed());
    println!("FIGURES standing: before {before:?}; while the member wrote for {wrote_for:?}: refused {refused} of 100, work stopped {cancelled}, the clock up to {ahead} ms ahead; stands again {again:?} after the last write");
    operator.abort();
    drop(work);
    member.shutdown().await;
    n.shutdown().await;
    let _ = std::fs::remove_dir_all(&cert_dir);
    assert_eq!(before, (true, false, 0));
    assert!(ahead > 1_000, "the premise: the stamps came, and moved the clock that orders writes, by {ahead} ms");
    assert!(refused == 0 && !cancelled, "refused {refused} of 100, the work stopped: {cancelled}");
}

/// **A grant lasts as long as it was given for**, also where a member's stamp moved the clock of the node that issues it (the decision clock,
/// 2027-01-01). Not so today: it lasts longer by what the clock was moved. Measured by the work under it, which is stopped when the grant ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_lasts_as_long_as_it_was_given_for_whatever_a_member_stamps() {
    let mut lasted = Vec::new();
    for moved in [false, true] {
        let f = GrantedAcross::up_as(|a, b| {
            (a.ttl_secs, a.moved) = (Some(6), moved);
            (a.drift_ms, b.drift_ms) = (Some(10_000), Some(10_000));
            (b.slow_ms, b.freshness_ms) = (120_000, Some(2_000));
        }).await;
        let (b, mandate) = (Arc::clone(&f.b), f.mandate.clone());
        let call = tokio::spawn(async move { b.service().rpc_call_with_mandate(b.node_id().clone(), "mcp.invoke", serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "deploy", "arguments": GrantedAcross::args()}}).to_string().into_bytes(), &mandate, &format!("tool:deploy@{}", b.node_id()), Duration::from_secs(50)).await });
        let authority = f.b.task_ctx.execution_authority.get().unwrap();
        let ran = until(|| authority.running_count() == 1, Duration::from_secs(5)).await;
        let ahead = (ahead_ms(&f.a), ahead_ms(&f.b));
        let ended = until(|| authority.running_count() == 0, Duration::from_secs(45)).await;
        let took = f.issued.elapsed();
        println!("FIGURES grant of 6 s, issuer's clock moved {moved}: ran {ran}, ended {ended}, {took:?} after its issue; ahead then, issuer and provider: {ahead:?} ms");
        call.abort();
        f.down().await;
        lasted.push((moved, ran, ended, took));
    }
    for (moved, ran, ended, took) in lasted {
        assert!(ran && ended && took < Duration::from_secs(9), "moved {moved}: ran {ran}, ended {ended}, after {took:?}");
    }
}

/// **What a node issues is dated by its clock as it is**, and not by the highest time it has read: that was five seconds ahead, and the grant does not
/// begin in five seconds, nor last five seconds longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_node_issues_is_dated_by_its_clock_as_it_is() {
    let f = GrantedAcross::up_as(|a, _| (a.ttl_secs, a.was_ahead_ms) = (Some(6), 5_000)).await;
    let after = mycelium_core::sim_seam::wall_now_ms();
    let held = f.a.task_ctx.grant_decisions_spent.issued(&f.key, 0).expect("the issuer remembers it");
    let (from, until) = (held.mandate.valid_from_ms, held.mandate.valid_until_ms);
    f.down().await;
    assert!(from <= after && until == from + 6_000, "from {from}, until {until}, issued before {after}");
}

/// The wall clock of this test's thread, moved; back to what it was when this goes.
struct Clock;
impl Clock {
    fn moved(ms: i64) -> Self {
        mycelium_core::sim_seam::step_wall_clock_for_test(ms);
        Self
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        mycelium_core::sim_seam::step_wall_clock_for_test(0);
    }
}

/// **A clock set back brings back nothing that had ended**: while the node runs, and over a restart as late as its journals say it was. **A node that
/// keeps no journal does not know it after a restart**, which the page on clocks states. The node and this test are on one thread, and share its clock.
#[tokio::test]
async fn a_clock_set_back_brings_back_no_grant_that_had_ended() {
    for persist in [true, false] {
        let (cert_dir, port) = (std::env::temp_dir().join(format!("clock-back-{}", alloc_port())), alloc_port());
        let _ = std::fs::remove_dir_all(&cert_dir);
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("x3-grant-{port}")));
        let opts = Opts { cert_dir: Some(cert_dir.clone()), gossip_port: Some(port), persist, ..Opts::default() };
        let (n, ..) = node_with(alloc_port(), opts.clone()).await;
        let t = mycelium_core::sim_seam::wall_now_ms();
        let of = PrincipalId::new("operator:acme").unwrap();
        let m = crate::mandate::Mandate { holder: of.clone(), established_by: of, purpose: "a test".into(), scope: "grant:r1".into(), operations: vec![], epoch: 1, term: crate::mandate::TermId::new("r1").unwrap(), valid_from_ms: t - 1_000, valid_until_ms: t + 600_000 };
        let counts = |n: &GossipAgent| m.is_current(n.task_ctx.hlc.moment());
        let mut seen = vec![counts(&n)];
        let _clock = Clock::moved(1_200_000);
        seen.push(counts(&n));
        // Something is written after it ended, so that the journal knows.
        n.task_ctx.grant_uses.record_use("grant/a/r2/used/provider", "u", n.task_ctx.hlc.moment(), t + 1_300_000).await.unwrap();
        let _clock = Clock::moved(0);
        seen.push(counts(&n));
        GrantedAcross::stopped(n).await;
        let (n, ..) = node_with(alloc_port(), opts).await;
        seen.push(counts(&n));
        GrantedAcross::stopped(n).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(seen, [true, false, false, !persist], "persist {persist}: at first, when it has ended, after the clock went back, after a restart");
    }
}
