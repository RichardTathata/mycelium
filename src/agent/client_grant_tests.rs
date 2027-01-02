//! Identity-and-lifecycle I1 (second half, PR 2): a grant **held by a client principal**, end to end, on a node whose
//! authority comes from its declaration — the client asks at `POST /gateway/grants/request`, the supervisor issues at
//! the existing door, the client proves possession with its client-certificate key at `/mcp`, and the supervisor
//! revokes it against the tool's provider.

use crate::config::{AuthorityConfig, GatewayNamedToken, GossipConfig, TlsConfig};
use super::grant_test_signer;
use crate::test_util::alloc_port;
use crate::{GossipAgent, NodeId};
use rustls::pki_types::pem::PemObject;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const ISSUER: &str = "fleet";
const FORECASTER: &str = "token:fleet/forecaster";
const TOOL: &str = "weather.forecast";

/// This node's unit: the forecaster may call the tool only under a grant; the treasurer may issue and revoke one.
const UNIT: &str = r#"principal = "weather"

[[rule]]
actor          = "token:fleet/forecaster"
operation      = "tools/call"
resource       = "tool:weather.forecast"
requires_grant = true

[[rule]]
actor     = "token:fleet/treasurer"
operation = "grant.issue"
resource  = "tool:weather.forecast"

[[rule]]
actor     = "token:fleet/treasurer"
operation = "grant.revoke"
resource  = "tool:weather.forecast"

[[rule]]
actor     = "token:fleet/treasurer"
operation = "grant.refuse"
resource  = "tool:weather.forecast"
"#;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("i1c-{tag}-{}", alloc_port()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("units")).unwrap();
    std::fs::write(dir.join("units").join("weather.toml"), UNIT).unwrap();
    dir
}

/// How a test node differs: the certificate directory two nodes share, the peers to bootstrap to, and whether it
/// carries the declared authority (a bare provider does not).
#[derive(Clone)]
struct Node {
    certs: PathBuf,
    bootstrap: Vec<NodeId>,
    authority: bool,
    /// A gossip port fixed in advance (a peer's declaration names it); fresh otherwise.
    port: Option<u16>,
}

fn config(dir: &Path, http_port: u16, n: &Node) -> (NodeId, GossipConfig) {
    use crate::config::{PersistenceConfig, SyncMode};
    let port = n.port.unwrap_or_else(alloc_port);
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.http_port = Some(http_port);
    cfg.bootstrap_peers = n.bootstrap.clone();
    cfg.reconnect_backoff_secs = 1;
    cfg.tls = Some({
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = n.certs.clone();
        tls
    });
    cfg.persistence = Some({
        let mut persistence = PersistenceConfig::new(dir.join("persist"));
        persistence.sync_mode = SyncMode::Flush;
        persistence.snapshot_wal_threshold = 1_000;
        persistence.snapshot_interval_secs = 3_600;
        persistence
    });
    // Identity-and-lifecycle I7-S, PR 2: a node whose grant-decision journal did not exist before it started cannot
    // vouch for an earlier process's answers, and fences signed issues for the drift bound (#886's review, finding 1).
    // These tests decide at once, so a node's first start is as one that ran before: its journal exists and holds an
    // entry past its bound (an empty one no longer remembers, #1069's review round 2). Only a node directory that does
    // not exist yet is seeded, so a later start finds what the earlier one left (`grant_spent_tests.rs` deletes it).
    let node_dir = dir.join("persist").join(format!("127.0.0.1:{port}"));
    let journal = node_dir.join("grants").join("decisions.journal");
    if !node_dir.exists() {
        std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
        super::grant_spent::SpentDecisions::seed_ran_before_for_test(&journal);
    }
    cfg.gateway_identity_issuer = Some(ISSUER.into());
    cfg.gateway_named_tokens = vec![
        GatewayNamedToken::new("forecaster", "fc-secret", vec!["mcp:invoke".into()]),
        GatewayNamedToken::new("nobody", "nobody-secret", vec!["mcp:invoke".into()]),
        GatewayNamedToken::new("treasurer", "treasurer-secret", vec!["grant:read".into(), "grant:issue".into()]),
        // Identity-and-lifecycle I3: a relay carries a decision someone else signed, and decides nothing itself.
        GatewayNamedToken::new("relay", "relay-secret", vec!["grant:read".into(), "grant:relay".into()]),
        // #756's review, M2: a decider holding `grant:issue` whom no rule of the unit permits to issue.
        GatewayNamedToken::new("auditor", "auditor-secret", vec!["grant:read".into(), "grant:issue".into()]),
    ];
    cfg.authority = n.authority.then(|| AuthorityConfig::new(dir.join("units"), "weather", dir.join("evidence.log")));
    (NodeId::new("127.0.0.1", port).unwrap(), cfg)
}

/// Issue the forecaster's client certificate from the node's CA (into `out`), publish it, return its key.
fn forecaster_key(a: &GossipAgent, dir: &Path) -> ed25519_dalek::SigningKey {
    forecaster_key_in(a, &dir.join("tls"), &dir.join("client"))
}

fn forecaster_key_in(a: &GossipAgent, certs: &Path, out: &Path) -> ed25519_dalek::SigningKey {
    client_key_in(a, certs, out, "forecaster")
}

/// Issue `name`'s client certificate from the node's CA (into `out`), publish it, return its key. The forecaster's
/// newest key is remembered for the node's gateway ([`SIGNING`]), so [`mcp_call`] signs its calls with it.
fn client_key_in(a: &GossipAgent, certs: &Path, out: &Path, name: &str) -> ed25519_dalek::SigningKey {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    let (cert, key) = crate::issue_client_cert(certs, ISSUER, name, out).unwrap();
    let der = rustls::pki_types::CertificateDer::from_pem_file(&cert).unwrap();
    a.publish_client_cert(der.as_ref()).expect("published");
    let der = rustls::pki_types::PrivatePkcs8KeyDer::from_pem_file(&key).unwrap();
    let key = ed25519_dalek::SigningKey::from_pkcs8_der(der.secret_pkcs8_der()).unwrap();
    if name == "forecaster"
        && let Some(port) = a.task_ctx.config.http_port
    {
        SIGNING.lock().unwrap().insert(port, key.clone());
    }
    grant_test_signer::remember(certs, name, &key);
    grant_test_signer::of_fleet(a, key.verifying_key().as_bytes());
    key
}

/// The forecaster's current client key, by the HTTP port of the gateway that published it: a principal with a
/// certificate on record must sign its calls (identity-and-lifecycle §9 O3), so [`mcp_call`] signs with it.
static SIGNING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u16, ed25519_dalek::SigningKey>>> = std::sync::LazyLock::new(Default::default);

/// What the request door answered for each request these tests asked (identity-and-lifecycle I7-S): the block a
/// decider that read the record names — as a supervisor reading `GET /gateway/grants/pending` would.
static ASKED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, crate::Shown>>> = std::sync::LazyLock::new(Default::default);

/// The block of a request these tests asked, as its door answered it.
fn asked_block(request: &str) -> Option<crate::Shown> {
    ASKED.lock().unwrap().get(request).cloned()
}

/// A request to the node's gateway, as a supervisor that names what it read makes it: the request door's answer is
/// remembered ([`ASKED`]), and an unsigned issue or refusal carrying no `shown` names the remembered block (I7-S, D4).
/// [`http_raw`] sends the body as it is.
async fn http(http_port: u16, bearer: &str, method: reqwest::Method, path: &str, mut body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
    let decision_on = path.strip_prefix("/gateway/grants/").filter(|p| !p.ends_with("/revoke") && !p.starts_with("request") && method == reqwest::Method::POST).and_then(|p| p.rsplit('/').next()).map(grant_test_signer::percent_decoded);
    if let (Some(request), Some(b)) = (&decision_on, body.as_mut())
        && b.get("signed").is_none()
        && b.get("shown").is_none()
        && let Some(shown) = asked_block(request)
    {
        b["shown"] = serde_json::to_value(shown).unwrap();
    }
    // Then signed, as the supervisor the bearer names (§9 O6): the relay and the services sign nothing of their own.
    if let Some(name @ ("treasurer" | "auditor")) = bearer.strip_suffix("-secret")
        && method == reqwest::Method::POST
    {
        grant_test_signer::sign_body(http_port, name, path, &mut body).await;
    }
    let tool = body.as_ref().and_then(|b| b["tool"].as_str().map(str::to_string));
    let answer = http_raw(http_port, bearer, method, path, body).await;
    if path == "/gateway/grants/request"
        && let Some(shown) = tool.and_then(|tool| crate::Shown::from_record(&serde_json::json!({"tool": tool, "resource": answer.1["resource"], "arguments_digest": answer.1["arguments_digest"], "expires_at_ms": answer.1["expires_at_ms"]})))
    {
        ASKED.lock().unwrap().insert(answer.1["request"].as_str().unwrap_or_default().to_string(), shown);
    }
    answer
}

async fn http_raw(http_port: u16, bearer: &str, method: reqwest::Method, path: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
    let mut req = reqwest::Client::new().request(method, format!("http://127.0.0.1:{http_port}{path}")).bearer_auth(bearer);
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await.unwrap();
    (resp.status().as_u16(), resp.json::<serde_json::Value>().await.unwrap_or_default())
}

/// A `tools/call` as the forecaster. Without a `cs` in `meta` it is signed with the forecaster's current key at this
/// gateway ([`SIGNING`]), as the SDKs' `McpClient` signs every call: a principal with a certificate on record must
/// (identity-and-lifecycle §9 O3). A test that wants the call unsigned or signed otherwise passes its own `cs`/`cn`.
async fn mcp_call(http_port: u16, args: &serde_json::Value, meta: Option<serde_json::Value>) -> serde_json::Value {
    let mut params = serde_json::json!({"name": TOOL, "arguments": args});
    let mut meta = meta.unwrap_or_else(|| serde_json::json!({}));
    let signing = SIGNING.lock().unwrap().get(&http_port).cloned();
    if meta.get("cs").is_none()
        && let Some(key) = signing
    {
        let s = crate::ClientSigner::meta(&crate::ClientSigner::new(key.clone(), FORECASTER, grant_test_signer::fleet_of(&key, "")).sign_tools_call(TOOL, args).unwrap());
        meta["cs"] = s["cs"].clone();
        meta["cn"] = s["cn"].clone();
    }
    if meta.as_object().is_some_and(|m| !m.is_empty()) {
        params["_meta"] = meta;
    }
    http(http_port, "fc-secret", reqwest::Method::POST, "/mcp", Some(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params}))).await.1
}

/// `value` as one percent-encoded path segment — the SDKs' `path_segment` / `pathSegment`: everything but the
/// unreserved characters encoded, so a principal's `/` and `:` stay inside the segment.
fn segment(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The `_meta.mandate` a client presents: the grant and its possession proof over this call, signed with `key`.
fn presented(grant: &crate::mandate::grant::SignedMandateGrant, resource: &str, args: &serde_json::Value, key: &ed25519_dalek::SigningKey) -> serde_json::Value {
    let request_bytes = crate::possession_request("tools/call", resource, &crate::arguments_digest(args));
    let proof = crate::mandate::test_sign::possession(key, &grant.mandate, &request_bytes, grant_test_signer::fleet_of(key, ""));
    serde_json::json!({"mandate": crate::PresentedMandate::new(grant.clone(), &proof)})
}

/// **A possession proof counts in the fleet it was made for, and as one.** Two fleets can hold a certificate for one client's
/// key, and one issuer can serve both: at `/mcp`, the forecaster's grant presented with its own proof made for another
/// fleet, with the same bytes signed as a call's signature, and with a signature in no envelope runs nothing and spends
/// nothing, and the grant with its proof for this fleet runs once.
///
/// The form before stated no fleet, so such a proof was byte for byte one for this fleet.
#[tokio::test]
async fn a_possession_proof_for_another_fleet_runs_nothing_and_spends_nothing() {
    use mycelium_core::sig;
    let dir = scratch("proof-fleet");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let request = crate::possession_request("tools/call", asked["resource"].as_str().unwrap(), &crate::arguments_digest(&args));
    let (here, sk) = (a.fleet_id().unwrap(), sig::SecretKey::ed25519(&key));
    let payload = crate::mandate::grant::possession_payload(&grant.mandate, &request);
    let elsewhere = crate::mandate::test_sign::possession(&key, &grant.mandate, &request, sig::FleetId::from_bytes([2; 32]).unwrap());
    let as_call = sig::sign(&sig::domain::CALL_CLIENT, here, &sk, &payload).unwrap();
    let bare = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, sig::forge::raw(&sk, &payload));
    let mut said = Vec::new();
    for proof in [elsewhere.to_base64(), as_call.to_base64(), bare] {
        said.push(mcp_call(http_port, &args, Some(serde_json::json!({"mandate": {"grant": grant, "possession": proof}}))).await);
    }
    let ran_before = ran.load(Ordering::SeqCst);
    let honest = mcp_call(http_port, &args, Some(presented(&grant, asked["resource"].as_str().unwrap(), &args, &key))).await;
    let ran_after = ran.load(Ordering::SeqCst);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    // The bare one is of random bytes: now and then its first is the number of a suite, and it reads as a signature, which is not the holder's.
    for (answer, why) in said.iter().zip([["WrongHolder"; 2], ["WrongHolder"; 2], ["not a signature in the form a record carries", "WrongHolder"]]) {
        assert!(answer.get("result").is_none() && why.iter().any(|w| answer.to_string().contains(w)), "{why:?}: {answer}");
    }
    assert_eq!(ran_before, 0, "none of them ran");
    assert!(honest.get("result").is_some() && ran_after == 1, "and none spent the grant: {honest}");
}

/// **A mandate that is there and does not parse is refused by its form, not as missing** (§280): the forecaster's genuine
/// grant with its signature as the array 2.x wrote, and something that is no grant at all, each at `/mcp` under a rule that
/// requires one. Nothing runs, the answer says which form is wanted, and the grant as it was issued then runs once.
///
/// Seen failing first: both answers said that no mandate was presented.
#[tokio::test]
async fn a_mandate_in_the_old_form_is_refused_by_its_form() {
    let dir = scratch("old-form");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let meta = presented(&grant, asked["resource"].as_str().unwrap(), &args, &key);
    let mut old = meta.clone();
    old["mandate"]["grant"]["signature"] = serde_json::json!(vec![7u8; 64]);
    let mut said = Vec::new();
    for meta in [old, serde_json::json!({"mandate": "a mandate"}), serde_json::json!({"mandate": null})] {
        said.push(mcp_call(http_port, &args, Some(meta)).await.to_string());
    }
    let ran_before = ran.load(Ordering::SeqCst);
    let honest = mcp_call(http_port, &args, Some(meta)).await;
    let ran_after = ran.load(Ordering::SeqCst);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    for answer in &said[..2] {
        assert!(answer.contains("authority_not_established") && answer.contains("the presented mandate is not in the 3.0 form") && answer.contains("§280"), "{answer}");
    }
    assert!(!said[2].contains("3.0 form") && said[2].contains("mandate not established"), "none presented: {}", said[2]);
    assert_eq!(ran_before, 0, "none of them ran");
    assert!(honest.get("result").is_some() && ran_after == 1, "the grant is unspent: {honest}");
}

/// Ask for a grant as the forecaster and have the treasurer issue it, through the SDKs' URL shape (the record's
/// `agent` — the principal — percent-encoded). Returns the request's answer and the grant.
async fn ask_and_issue(http_port: u16, args: &serde_json::Value) -> (serde_json::Value, crate::mandate::grant::SignedMandateGrant) {
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap();
    let (status, issued) = http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(request)), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 200, "SDK: the treasurer issues through the SDKs' URL shape: {issued}");
    let (_, read) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(request)), None).await;
    assert_eq!(read["state"], "issued", "{read}");
    (asked, serde_json::from_value(read["grant"].clone()).unwrap())
}

async fn revoke(http_port: u16, request: &str) -> (u16, serde_json::Value) {
    http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}/revoke", segment(FORECASTER), segment(request)), Some(serde_json::json!({"reason": "season over"}))).await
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

async fn started(dir: &Path, http_port: u16) -> (Arc<GossipAgent>, Arc<AtomicUsize>) {
    started_as(dir, http_port, &Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None }, true).await
}

/// A node, its declaration's authority attached or not, serving the tool or not.
async fn started_as(dir: &Path, http_port: u16, n: &Node, serves: bool) -> (Arc<GossipAgent>, Arc<AtomicUsize>) {
    let (id, cfg) = config(dir, http_port, n);
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.expect("the node starts from its declaration");
    grant_test_signer::register(&a, &n.certs);
    let ran = Arc::new(AtomicUsize::new(0));
    if serves {
        let r = Arc::clone(&ran);
        let handle = a.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| {
            let r = Arc::clone(&r);
            async move {
                r.fetch_add(1, Ordering::SeqCst);
                Ok(serde_json::json!("sunny"))
            }
        });
        std::mem::forget(handle);
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    (a, ran)
}

/// **A grant held by a client principal, end to end** (identity-and-lifecycle I1, second half). The forecaster — a
/// service with a client certificate — asks for a grant at `POST /gateway/grants/request`; the request lands under
/// `grant/{hex(principal)}/{request}`, where the supervisor's pending list finds it; the treasurer issues it through
/// the SDKs' URL shape (the record's `agent`, percent-encoded); the forecaster reads it at `GET
/// /gateway/grants/request/{request}`, proves possession with its client key and the call runs once. A second grant,
/// issued and revoked before it is used, is refused when presented — the revocation, not the use marker, refuses it.
/// Without a grant the call is refused. Seen failing first, one build per plant: the client keys not fed to the
/// authority (the call presenting the grant was refused — possession unverifiable); the holder written raw into the
/// key (the request never reached the pending list); the revocation deriving the resource from a node holder only
/// (`unreadable_grant`); the doors reading a hex segment only (*SDK*: `400 bad_request`, #743's review, item 2).
#[tokio::test]
async fn a_grant_held_by_a_client_principal_is_requested_issued_presented_and_revoked() {
    let dir = scratch("e2e");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Lyon", "days": 3});

    let without = mcp_call(http_port, &args, None).await;
    assert!(without.get("error").is_some(), "no grant, no call: {without}");

    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args}))).await;
    assert_eq!(status, 200, "{asked}");
    let request = asked["request"].as_str().unwrap().to_string();
    assert_eq!(asked["key"], format!("grant/{}/{request}", crate::agent::gateway_authority::grant_holder_segment(FORECASTER)), "the key names the client in hex: {asked}");
    assert!(request.ends_with(&format!("-{}-{}", a.node_id(), a.task_ctx.grant_decisions_spent.start_tag())), "the request id names the gateway that wrote it, then its start's tag (#1068): {request}");
    let (_, pending) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    let row = pending["pending"].as_array().unwrap().iter().find(|r| r["request"] == request.as_str()).cloned();
    assert!(row.is_some(), "the supervisor sees it: {pending}");
    let row = row.unwrap();
    assert_eq!(row["agent"], FORECASTER, "the row names the principal, which the SDKs put in the path");
    // The SDKs' decide: `grant_decide(row["agent"], row["request"])`, each a percent-encoded segment.
    let (status, issued) = http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(row["agent"].as_str().unwrap()), segment(&request)), Some(serde_json::json!({"decision": "issue"}))).await;
    assert_eq!(status, 200, "SDK: the treasurer issues through the SDKs' URL shape: {issued}");

    let (_, read) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&request)), None).await;
    assert_eq!(read["state"], "issued", "{read}");
    let grant: crate::mandate::grant::SignedMandateGrant = serde_json::from_value(read["grant"].clone()).unwrap();
    assert_eq!(grant.mandate.holder.as_str(), FORECASTER);
    let resource = asked["resource"].as_str().unwrap();
    assert_eq!(grant.mandate.grant_resource(), Some(resource), "the grant carries the resource its issue evaluated, signed");
    let called = mcp_call(http_port, &args, Some(presented(&grant, resource, &args, &key))).await;

    // A second grant, revoked before it is used, through the SDKs' URL shape.
    let other = serde_json::json!({"city": "Nantes", "days": 1});
    let (asked2, grant2) = ask_and_issue(http_port, &other).await;
    let (status, revoked) = revoke(http_port, asked2["request"].as_str().unwrap()).await;
    let after_revoke = mcp_call(http_port, &other, Some(presented(&grant2, asked2["resource"].as_str().unwrap(), &other, &key))).await;
    let (_, after) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(asked2["request"].as_str().unwrap())), None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(called.get("result").is_some(), "UNVERIFIED: the client's possession of its grant did not establish it: {called}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the call ran once, under the grant; the revoked one never");
    assert_eq!(status, 200, "REVOKE: the grant held by a client was not revoked: {revoked}");
    assert_eq!(after["state"], "revoked", "{after}");
    assert!(after_revoke.get("error").is_some() && after_revoke.to_string().contains("revoked"), "the revoked grant, never used, is refused as revoked: {after_revoke}");
}

/// **The holder is told what is so** (the owner-signed rule), whatever a member writes. `issued` on the issuer's signature under a key that
/// counts today: not for a changed grant, nor one signed with a key the issuer has replaced. `revoked` where the issuer signed a revocation,
/// also with the first checkpoint back, or nothing, in its place, and after a new key: the issuing node remembers it. `barred` where something
/// else stands at the revocation key, for no door takes the grant then. Seen failing first: `revoked` for the member's record, `issued` for
/// the others.
#[tokio::test]
async fn the_holder_is_told_what_is_so_whatever_a_member_writes() {
    let dir = scratch("status-forged");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let _ = forecaster_key(&a, &dir);
    let mut asked = Vec::new();
    for city in ["Lyon", "Brest", "Nantes"] {
        let (r, _) = ask_and_issue(http_port, &serde_json::json!({"city": city})).await;
        asked.push([r["key"].as_str().unwrap().to_string(), r["request"].as_str().unwrap().to_string()]);
    }
    let read = |k: String| mycelium_core::ops::kv_get(&a.task_ctx, &k).unwrap();
    let write = |k: String, v: bytes::Bytes| assert!(a.kv().set(k, v));
    let state = |r: String| async move { http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&r)), None).await.1 };
    let [[key, request], [barred, barred_request], [lost, lost_request]] = <[[String; 2]; 3]>::try_from(asked).unwrap();
    let first = read(format!("{key}/checkpoint"));
    // Somebody's own checkpoint in the issuer's place says nothing.
    let mut forged: crate::mandate::authority::SignedRevocationCheckpoint = serde_json::from_slice(&first).unwrap();
    forged.checkpoint.seq = 2;
    forged.checkpoint.revoked = std::iter::once(crate::mandate::TermId::new(&request).unwrap()).collect();
    let forged = crate::mandate::test_sign::checkpoint(&ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]), forged.checkpoint, a.fleet_id().unwrap());
    write(format!("{key}/checkpoint"), bytes::Bytes::from(serde_json::to_vec(&forged).unwrap()));
    let forged = state(request.clone()).await;
    let genuine = read(format!("{key}/issued"));
    let mut changed: serde_json::Value = serde_json::from_slice(&genuine).unwrap();
    changed["mandate"]["valid_until_ms"] = serde_json::json!(u64::MAX);
    write(format!("{key}/issued"), bytes::Bytes::from(serde_json::to_vec(&changed).unwrap()));
    let changed = state(request.clone()).await;
    write(format!("{key}/issued"), genuine);
    write(format!("{barred}/revoked"), bytes::Bytes::from_static(b"{\"issuer\":\"token:fleet/treasurer\"}"));
    let barred = state(barred_request).await;
    assert_eq!(revoke(http_port, &request).await.0, 200);
    let mut revoked = vec![state(request.clone()).await];
    write(format!("{key}/checkpoint"), first);
    assert!(a.kv().delete(format!("{key}/revoked")));
    revoked.push(state(request.clone()).await);
    let old = (*a.task_ctx.tls.get().unwrap().signing_key()).clone();
    a.rotate_identity(Duration::from_millis(50)).await.unwrap();
    revoked.push(state(request.clone()).await);
    let mut dated_back: crate::mandate::grant::SignedMandateGrant = serde_json::from_slice(&read(format!("{lost}/issued"))).unwrap();
    dated_back = crate::mandate::test_sign::grant(&old, { dated_back.mandate.purpose = "somebody else's".into(); dated_back.mandate }, a.fleet_id().unwrap());
    write(format!("{lost}/issued"), bytes::Bytes::from(serde_json::to_vec(&dated_back).unwrap()));
    let dated_back = state(lost_request).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(forged["state"], "issued", "{forged}");
    for not_issued in [&changed, &dated_back] {
        assert!(not_issued["state"] != "issued" && not_issued.get("grant").is_none(), "{not_issued}");
    }
    assert_eq!(barred["state"], "barred", "{barred}");
    assert!(revoked.iter().all(|r| r["state"] == "revoked"), "{revoked:?}");
}

/// **A revocation evaluates the resource the issue evaluated, and needs no provider** (#743's review, item 1). The
/// gateway A carries the authority; the tool is served by another node, B, so the request's resource is
/// `tool:{tool}@{B}` — not A. The treasurer issues at A; B leaves, and its `tools/` record with it; the revocation at
/// A still succeeds, against `tool:{tool}@{B}`, read from the signed grant. Seen failing first with the resource
/// re-resolved from `tools/` at revoke (`409 no_provider`: the grant stood until its window closed).
#[tokio::test]
async fn a_client_grant_is_revoked_against_its_issued_resource_with_the_provider_gone() {
    let dir_a = scratch("two-a");
    let dir_b = scratch("two-b");
    let certs = dir_a.join("tls");
    let (http_a, http_b, port_b) = (alloc_port(), alloc_port(), alloc_port());
    // A's declaration names the tool at B: a bare `tool:` resource in a unit means this node.
    let at_b = format!("tool:{TOOL}@127.0.0.1:{port_b}");
    std::fs::write(dir_a.join("units").join("weather.toml"), UNIT.replace("resource       = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\"")).replace("resource  = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\""))).unwrap();
    let (a, _ran_a) = started_as(&dir_a, http_a, &Node { certs: certs.clone(), bootstrap: vec![], authority: true, port: None }, false).await;
    let (b, ran_b) = started_as(&dir_b, http_b, &Node { certs: certs.clone(), bootstrap: vec![a.node_id().clone()], authority: false, port: Some(port_b) }, true).await;
    let provided = |n: &GossipAgent| crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("tools/{TOOL}/")).iter().any(|(k, _)| k.ends_with(&n.node_id().to_string()));
    assert!(until(|| provided(&b), Duration::from_secs(15)).await, "A learned that B serves the tool");
    // #804's review, H1: and A holds B's caller-context marker — the grant door chooses B only then (#802), and answers
    // `404 no_provider` before.
    assert!(until(|| crate::agent::gateway_caller::gateway_sends_to(&a.task_ctx, b.node_id()), Duration::from_secs(15)).await, "A holds B's marker");
    let _key = forecaster_key_in(&a, &certs, &dir_a.join("client"));
    let args = serde_json::json!({"city": "Brest"});
    let (asked, grant) = ask_and_issue(http_a, &args).await;
    assert_eq!(at_b, format!("tool:{TOOL}@{}", b.node_id()));
    let request = asked["request"].as_str().unwrap().to_string();
    b.shutdown().await;
    let gone = until(|| !provided(&b), Duration::from_secs(15)).await;
    let (status, revoked) = revoke(http_a, &request).await;
    let (_, after) = http(http_a, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&request)), None).await;
    a.shutdown().await;
    for d in [&dir_a, &dir_b] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert_eq!(asked["resource"], at_b.as_str(), "the resource names the provider, not the gateway: {asked}");
    assert_eq!(grant.mandate.grant_resource(), Some(at_b.as_str()));
    assert!(gone, "B's tools/ record left with it");
    assert_eq!(status, 200, "PROVIDER: the revocation needed a live provider: {revoked}");
    assert_eq!(after["state"], "revoked", "{after}");
    assert_eq!(ran_b.load(Ordering::SeqCst), 0);
}

/// **A superseded client key no longer holds a grant** (#743's review, item 3): the forecaster's certificate is issued
/// twice; the grant is issued after the second; a possession proof by the first key is refused at the authority, one
/// by the second runs. (The interleaved-feed race itself is
/// `a_client_key_proves_possession_only_and_a_superseded_one_never_returns`, at the authority.)
#[tokio::test]
async fn a_possession_proof_by_a_superseded_client_key_is_refused() {
    let dir = scratch("supersede");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let old = forecaster_key_in(&a, &dir.join("tls"), &dir.join("client-1"));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let new = forecaster_key_in(&a, &dir.join("tls"), &dir.join("client-2"));
    let args = serde_json::json!({"city": "Lille"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap();
    let by_old = mcp_call(http_port, &args, Some(presented(&grant, resource, &args, &old))).await;
    let by_new = mcp_call(http_port, &args, Some(presented(&grant, resource, &args, &new))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(by_old.get("error").is_some(), "SUPERSEDED: a proof by the superseded key held the grant: {by_old}");
    assert!(by_new.get("result").is_some(), "the current key holds it: {by_new}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

/// **A grant issued before a rotation is still revoked by its issuer** (#743's review, round 2): the treasurer issues
/// a grant, the node rotates its identity, and the revocation at the same node succeeds — the issued record verifies
/// under a key this node held, not only its current one. The grant presented afterwards is refused all the same: the rotation
/// retired the key that signed it.
/// A record under the key that no key of this node signed is refused (`409 unreadable_grant`). Seen failing first with
/// the issued record checked against the current key only (`409 unreadable_grant` for the rotated grant), and with the
/// check removed (the forged record was revoked).
#[tokio::test]
async fn a_grant_issued_before_a_rotation_is_revoked_by_its_issuer() {
    let dir = scratch("rotate");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Caen"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    // A second grant, its issued record overwritten by one no key of this node signed (any member can write the key).
    let (asked2, mut forged) = ask_and_issue(http_port, &serde_json::json!({"city": "Rouen"})).await;
    forged = crate::mandate::test_sign::grant(&ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]), forged.mandate, a.fleet_id().unwrap());
    let forged_key = format!("{}/issued", asked2["key"].as_str().unwrap());
    assert!(a.kv().set(forged_key, bytes::Bytes::from(serde_json::to_vec(&forged).unwrap())));
    // As a node goes by that does not remember issuing them.
    [&asked, &asked2].iter().for_each(|r| a.task_ctx.grant_decisions_spent.forget_for_test(r["key"].as_str().unwrap()));
    let rotated = a.rotate_identity(Duration::from_millis(50)).await;
    let (status, revoked) = revoke(http_port, asked["request"].as_str().unwrap()).await;
    let (fstatus, frevoked) = revoke(http_port, asked2["request"].as_str().unwrap()).await;
    let after = mcp_call(http_port, &args, Some(presented(&grant, asked["resource"].as_str().unwrap(), &args, &key))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(rotated.is_ok(), "the node rotated: {rotated:?}");
    assert_eq!(status, 200, "ROTATED: the issuer could not revoke a grant it signed before rotating: {revoked}");
    assert_eq!((fstatus, frevoked["error"].as_str()), (409, Some("unreadable_grant")), "a record no key of this node signed is not revoked: {frevoked}");
    assert!(after.get("error").is_some() && after.to_string().contains("SignedUnderRevokedKey"), "the grant ended with the key that signed it: {after}");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

/// **Which grants an issuer that replaced its key still revokes**: one made up to the moment the old key retired, and no later one under it;
/// and none once that key is called stolen, whatever its date, on either route: the issue route takes no checkpoint under it as its own, or under a
/// replaced one, so neither blocks an issue. Seen failing first: a checkpoint of sequence 9 under the replaced key made
/// the issue `already_revoked`.
#[tokio::test]
async fn a_replaced_key_counts_for_a_revocation_up_to_its_end_and_a_stolen_one_for_nothing() {
    let dir = scratch("replaced");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let _key = forecaster_key(&a, &dir);
    let old = (*a.task_ctx.tls.get().unwrap().signing_key()).clone();
    let mut asked = Vec::new();
    for city in ["Brest", "Vannes", "Lorient"] {
        asked.push(ask_and_issue(http_port, &serde_json::json!({"city": city})).await);
    }
    asked.iter().for_each(|(r, _)| a.task_ctx.grant_decisions_spent.forget_for_test(r["key"].as_str().unwrap()));
    a.rotate_identity(Duration::from_millis(50)).await.expect("rotated");
    let retired = || crate::agent::gateway_caller::own_retired_keys(&a.task_ctx).into_iter().find(|(k, _)| k == old.verifying_key().as_bytes()).map(|(_, until)| until);
    assert!(until(|| retired().is_some(), Duration::from_secs(20)).await);
    // Asked under the new key: a request that the old one signed is none any more.
    let mut open = Vec::new();
    for city in ["Nantes", "Rennes"] {
        let (_, r) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": city}}))).await;
        open.push(r);
    }
    let ended = retired().unwrap();
    // A grant's record under the old key, made at `at`.
    let date = |(asked, grant): &(serde_json::Value, crate::mandate::grant::SignedMandateGrant), at: u64| {
        let mut m = grant.mandate.clone();
        m.valid_from_ms = at;
        let g = crate::mandate::test_sign::grant(&old, m, a.fleet_id().unwrap());
        assert!(a.kv().set(format!("{}/issued", asked["key"].as_str().unwrap()), bytes::Bytes::from(serde_json::to_vec(&g).unwrap())));
    };
    // A later checkpoint than an issue writes, under the old key and of a time when it counted.
    let block = |asked: &serde_json::Value| {
        let request = asked["request"].as_str().unwrap();
        let cp = crate::mandate::authority::RevocationCheckpoint {
            authority: crate::mandate::PrincipalId::new(crate::agent::gateway_caller::node_principal(a.node_id())).unwrap(),
            scope: format!("{}{request}", crate::mandate::grant::GRANT_SCOPE_PREFIX),
            seq: 9,
            issued_at_ms: ended,
            revoked: Default::default(),
        };
        let cp = crate::mandate::test_sign::checkpoint(&old, cp, a.fleet_id().unwrap());
        assert!(a.kv().set(format!("{}/checkpoint", asked["key"].as_str().unwrap()), bytes::Bytes::from(serde_json::to_vec(&cp).unwrap())));
    };
    let issue = |asked: serde_json::Value| async move {
        http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(asked["request"].as_str().unwrap())), Some(serde_json::json!({"decision": "issue"}))).await
    };
    let request = |n: usize| asked[n].0["request"].as_str().unwrap().to_string();
    date(&asked[0], ended);
    date(&asked[1], ended + 1);
    let revoked = [revoke(http_port, &request(0)).await, revoke(http_port, &request(1)).await];
    block(&open[0]);
    let issued = issue(open[0].clone()).await;
    let (b, stolen) = (Arc::clone(&a), old.verifying_key().to_bytes());
    tokio::task::spawn_blocking(move || b.revoke_identity_key(stolen, ended)).await.unwrap().expect("called stolen");
    let revoked_after = revoke(http_port, &request(2)).await;
    block(&open[1]);
    let issued_after = issue(open[1].clone()).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(revoked[0].0, 200, "made at the moment the key retired: {}", revoked[0].1);
    assert_eq!((revoked[1].0, revoked[1].1["error"].as_str()), (409, Some("unreadable_grant")), "made after it: {}", revoked[1].1);
    assert_eq!((revoked_after.0, revoked_after.1["error"].as_str()), (409, Some("unreadable_grant")), "under a stolen key: {}", revoked_after.1);
    assert_eq!((issued.0, issued_after.0), (200, 200), "no checkpoint under either blocks an issue: {} {}", issued.1, issued_after.1);
}

/// **The status route hands a client only a grant that answers its request** (the owner-signed rule's (b) at
/// `GET /gateway/grants/request/{request}`). The forecaster's first request is issued; its second is left unanswered,
/// and the first grant — genuine, the forecaster's own — is copied under the second request's `…/issued`, as any
/// member can write it. The second request reads `pending`, not `issued` with another request's grant, and the read
/// is counted; the first still reads `issued`. Seen failing first with the check removed: the second request read
/// `issued`, carrying the first request's grant.
#[tokio::test]
async fn the_status_route_reads_a_grant_copied_from_another_request_as_no_answer() {
    tokio::time::timeout(Duration::from_secs(60), async {
        let dir = scratch("status-copied");
        let http_port = alloc_port();
        let (a, _ran) = started(&dir, http_port).await;
        let _key = forecaster_key(&a, &dir);
        let (asked1, _g1) = ask_and_issue(http_port, &serde_json::json!({"city": "Brest"})).await;
        let (status, asked2) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Vannes"}}))).await;
        assert_eq!(status, 200, "{asked2}");
        let genuine1 = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/issued", asked1["key"].as_str().unwrap())).unwrap();
        assert!(a.kv().set(format!("{}/issued", asked2["key"].as_str().unwrap()), genuine1));
        let path = |r: &serde_json::Value| format!("/gateway/grants/request/{}", segment(r["request"].as_str().unwrap()));
        let (_, second) = http(http_port, "fc-secret", reqwest::Method::GET, &path(&asked2), None).await;
        let (_, first) = http(http_port, "fc-secret", reqwest::Method::GET, &path(&asked1), None).await;
        let counted = a.task_ctx.grant_issued_refused.status.load(Ordering::Relaxed);
        a.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(second["state"], "pending", "COPIED: the second request was answered with the first request's grant: {second}");
        assert_eq!(first["state"], "issued", "{first}");
        assert!(counted >= 1, "the copy is counted where it was read");
    })
    .await
    .expect("bounded");
}

/// **The request door reuses, bounds and records** (#743's review, items 5 and 7). Asking twice for the same tool and
/// arguments answers the standing request (`reused`), not a second; past
/// [`MAX_PENDING_GRANT_REQUESTS_PER_CLIENT`](crate::agent::http::grants::MAX_PENDING_GRANT_REQUESTS_PER_CLIENT) standing
/// requests the door refuses `429 too_many_pending`; a classified argument set is withheld from the record with its
/// class and size, as the agent's door writes it. Seen failing first, one build per plant: no reuse (*REUSE*), no
/// bound (*BOUND*), the record without the data-class rendering (*WITHHELD*).
#[tokio::test]
async fn the_request_door_reuses_a_standing_request_bounds_them_and_withholds_a_classified_rendering() {
    let dir = scratch("door");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let _key = forecaster_key(&a, &dir);
    let ask = |args: serde_json::Value, class: Option<&str>| {
        let mut body = serde_json::json!({"tool": TOOL, "arguments": args});
        if let Some(c) = class {
            body["arguments_class"] = serde_json::json!(c);
        }
        http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(body))
    };
    let (_, first) = ask(serde_json::json!({"city": "Metz"}), Some("personal")).await;
    let (_, again) = ask(serde_json::json!({"city": "Metz"}), Some("personal")).await;
    let mut last = (0, serde_json::Value::Null);
    for i in 1..=crate::agent::http::grants::MAX_PENDING_GRANT_REQUESTS_PER_CLIENT {
        last = ask(serde_json::json!({"city": "Metz", "n": i}), None).await;
    }
    let (_, pending) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((again["reused"].as_bool(), &again["request"]), (Some(true), &first["request"]), "REUSE: {again}");
    assert_eq!((last.0, last.1["error"].as_str()), (429, Some("too_many_pending")), "BOUND: {}", last.1);
    let row = pending["pending"].as_array().unwrap().iter().find(|r| r["request"] == first["request"]).cloned().unwrap_or_default();
    assert_eq!(row["arguments"]["class"], "personal", "WITHHELD: {row}");
    assert!(row["arguments"]["withheld"].is_string() && row["arguments"].get("city").is_none(), "WITHHELD: {row}");
    assert_eq!(row["arguments_class"], "personal");
}

/// **Only the authority attached is fed client keys** (#743's review, item 9): a second execution authority, refused
/// as a second, registers no sink.
#[tokio::test]
async fn a_second_execution_authority_registers_no_client_key_sink() {
    use crate::agent::gateway_authority::tests::{authority, keys};
    let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), GossipConfig::default());
    let (ak, hk) = keys();
    a.with_execution_authority(Arc::new(authority(&ak, &hk)));
    a.with_execution_authority(Arc::new(authority(&ak, &hk)));
    assert_eq!(a.task_ctx.client_key_sinks.pin().len(), 1, "SINK: the refused authority's set was registered");
}

/// **Only a client with a certificate on record asks for, or is issued, a grant.** `nobody` holds `mcp:invoke` but no
/// client certificate: its request is refused `not_a_client_holder`, and a decision naming its hex segment is refused
/// `not_a_member` before any record is read. Seen failing first: the request was written, and the decision answered
/// `unknown_request`.
#[tokio::test]
async fn a_principal_without_a_client_certificate_neither_asks_for_nor_is_issued_a_grant() {
    let dir = scratch("nobody");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let (status, asked) = http(http_port, "nobody-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {}}))).await;
    let segment = crate::agent::gateway_authority::grant_holder_segment("token:fleet/nobody");
    let (dstatus, decided) = http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{segment}/0000000000000001"), Some(serde_json::json!({"decision": "issue", "shown": {"tool": TOOL, "resource": "tool:x@y", "arguments_digest": "00", "request_expires_at_ms": 1}}))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((status, asked["error"].as_str()), (409, Some("not_a_client_holder")), "ASKED: {asked}");
    assert_eq!((dstatus, decided["error"].as_str()), (409, Some("not_a_member")), "ISSUABLE: {decided}");
}

/// **The grant door passes over a provider whose caller-context marker this gateway does not hold** (#802; #804's
/// review, L2): the grant names the provider `/mcp` will send the call to, so the door chooses as `/mcp` does. The tool's
/// only provider (planted at A, as gossip may deliver it before its marker) is unpromised: the request is answered
/// `404 no_provider` with `data.reason` `provider_not_promised`, and counted on `/stats` under `grants/request`. Seen
/// failing first with `grants.rs`'s `tool_provider` reverted to the bare first `tools/` record: `200`, a request naming
/// the unpromised provider.
#[tokio::test]
async fn the_grant_door_passes_over_a_provider_whose_marker_is_not_held() {
    let dir = scratch("unpromised");
    let http_port = alloc_port();
    // A serves no tool of its own: the only `tools/` record is the unpromised provider's.
    let (a, _ran) = started_as(&dir, http_port, &Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None }, false).await;
    let _key = forecaster_key(&a, &dir);
    let unseen = NodeId::new("127.0.0.1", 1).unwrap();
    let upd = crate::framing::make_gossip_update(&unseen, 5, Arc::from(format!("tools/{TOOL}/{unseen}").as_str()), bytes::Bytes::from_static(b"{}"), false, &a.task_ctx.hlc);
    crate::store::apply_and_notify(&a.task_ctx.kv_state, &upd);
    let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Sète"}}))).await;
    let (_, stats) = http(http_port, "fc-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((status, asked["error"].as_str()), (404, Some("no_provider")), "NOT YET A PROVIDER: {asked}");
    assert_eq!(asked["data"]["reason"], "provider_not_promised", "{asked}");
    assert_eq!(asked["data"]["passed_over"], 1, "{asked}");
    assert_eq!(stats["providers_passed_over_unpromised"]["grants/request"], 1, "COUNTED: {stats}");
}

/// The holder segment round-trips, and is unambiguous: a node principal is written as it is, a client principal in
/// hex, a node principal in hex is not canonical, and a segment that is neither is refused.
#[test]
fn a_grant_holder_segment_round_trips_and_is_unambiguous() {
    use crate::agent::gateway_authority::{grant_holder_from_segment, grant_holder_segment};
    for p in ["node:127.0.0.1:9000", FORECASTER, "oidc:idp/alice"] {
        assert_eq!(grant_holder_from_segment(&grant_holder_segment(p)).as_deref(), Some(p));
    }
    assert!(!grant_holder_segment(FORECASTER).contains('/'));
    assert_eq!(grant_holder_from_segment(&grant_holder_segment("node:127.0.0.1:9000").bytes().map(|b| format!("{b:02x}")).collect::<String>()), None, "a hex node principal is not canonical");
    for bad in ["", "zz", "abc", "ABCD", "node:a/b"] {
        assert_eq!(grant_holder_from_segment(bad), None, "{bad:?}");
    }
}

/// **The possession vector** (identity-and-lifecycle I1, the SDKs' half): a grant held by a client, as the gateway
/// serves it, and the client's proof for one `tools/call`, pinned in `tests/fixtures/possession/vector.json`, which
/// jest and pytest rebuild from the same inputs. Here the gateway's own functions rebuild each part — the mandate's
/// canonical bytes and digest, the request bytes over the gateway's arguments digest, the possession message — the
/// issuer's and the holder's signatures verify, and the gateway's `GrantVerifier`, fed the holder's key as a client
/// key, finds the presented grant `Valid`. The vector was written by the Python SDK's implementation and is checked
/// here by the gateway's own code; the SDKs' tests are the ones seen failing first.
#[test]
fn the_possession_vector_is_the_gateways() {
    use crate::knowledge::issuer::TrustedExternalIssuers;
    use crate::knowledge::IssuerId;
    use crate::mandate::grant::{EntitlementTable, GrantVerdict, GrantVerifier, SignedMandateGrant};
    use crate::mandate::PrincipalId;
    use base64::Engine;
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/possession/vector.json")).unwrap()).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let seed = |k: &str| -> [u8; 32] { (0..32).map(|i| u8::from_str_radix(&v[k].as_str().unwrap()[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap() };
    let grant: SignedMandateGrant = serde_json::from_value(v["grant"].clone()).expect("the grant parses as the gateway's");
    let m = &grant.mandate;
    assert_eq!(hex(&m.canonical_bytes()), v["mandate_canonical_hex"], "the canonical bytes");
    assert_eq!(hex(&m.digest()), v["mandate_digest_hex"]);
    let digest = crate::arguments_digest(&v["arguments"]);
    assert_eq!(hex(&digest), v["arguments_digest_hex"], "the gateway's arguments digest");
    let request = crate::possession_request(v["operation"].as_str().unwrap(), v["resource"].as_str().unwrap(), &digest);
    assert_eq!(hex(&request), v["request_hex"]);
    let payload = crate::mandate::grant::possession_payload(m, &request);
    assert_eq!(hex(&payload), v["possession_payload_hex"]);
    let issuer = ed25519_dalek::SigningKey::from_bytes(&seed("issuer_seed_hex"));
    let holder = ed25519_dalek::SigningKey::from_bytes(&seed("holder_seed_hex"));
    let b64 = base64::engine::general_purpose::STANDARD;
    assert_eq!(b64.encode(issuer.verifying_key().to_bytes()), v["issuer_key_b64"]);
    assert_eq!(b64.encode(holder.verifying_key().to_bytes()), v["holder_key_b64"]);
    let fleet = crate::sig::FleetId::from_bytes(seed("fleet_id_hex")).unwrap();
    assert_eq!(crate::mandate::test_sign::grant(&issuer, m.clone(), fleet), grant, "the issuer's signature, deterministic");
    let proof = crate::mandate::test_sign::possession(&holder, m, &request, fleet);
    assert_eq!(proof.to_base64(), v["possession"], "the holder's proof, deterministic");

    let mut table = EntitlementTable::new();
    table.entitle_grants(PrincipalId::new(m.established_by.as_str()).unwrap());
    let mut external = TrustedExternalIssuers::new();
    external.set_client_key(IssuerId::new(m.holder.as_str()).unwrap(), 1, holder.verifying_key().to_bytes()).unwrap();
    // The issuer is a node: its key is a member's.
    let issuer_node: NodeId = m.established_by.as_str().strip_prefix("node:").unwrap().parse().unwrap();
    let members = std::collections::HashMap::from([(issuer_node, crate::knowledge::issuer::MemberKeys { retained: vec![issuer.verifying_key().to_bytes()], ..Default::default() })]);
    let verdict = GrantVerifier::new(table).check(&grant, &request, Some(&proof), m.valid_from_ms + 1, fleet, &members, &external);
    assert_eq!(verdict, GrantVerdict::Valid, "the gateway's verifier accepts the SDKs' proof");
    // Identity-and-lifecycle I3 (§9 O1): the digest is RFC 8785 — each case's canonical text and digest, as jest and
    // pytest compute them; and arguments no digest binds exactly, refused.
    for case in v["digest_cases"].as_array().unwrap() {
        assert_eq!(crate::agent::client_sig::canonical_json(&case["arguments"]), case["canonical"].as_str().unwrap(), "the canonical form");
        assert_eq!(hex(&crate::arguments_digest(&case["arguments"])), case["digest_hex"], "JCS: the gateway's digest of {}", case["canonical"]);
    }
    for raw in v["unsafe_cases"].as_array().unwrap() {
        let parsed: serde_json::Value = serde_json::from_str(raw.as_str().unwrap()).unwrap();
        assert!(crate::holds_unsafe_integer(&parsed), "{raw} is refused where the digest is taken");
    }
    // A grant bound to floats in exponent form, and the holder's proof the SDKs make for it: the gateway's verifier
    // finds it valid, and its digest is the gateway's.
    let f = &v["float_grant"];
    let float_grant: SignedMandateGrant = serde_json::from_value(f["grant"].clone()).unwrap();
    let float_digest = crate::arguments_digest(&f["arguments"]);
    assert_eq!(hex(&float_digest), f["arguments_digest_hex"], "FLOAT: the gateway's digest of the floats");
    let float_request = crate::possession_request(v["operation"].as_str().unwrap(), v["resource"].as_str().unwrap(), &float_digest);
    assert_eq!(hex(&float_request), f["request_hex"]);
    let float_proof = crate::sig::Signature::from_base64(f["possession"].as_str().unwrap()).unwrap();
    let mut table = EntitlementTable::new();
    table.entitle_grants(PrincipalId::new(m.established_by.as_str()).unwrap());
    assert_eq!(GrantVerifier::new(table).check(&float_grant, &float_request, Some(&float_proof), m.valid_from_ms + 1, fleet, &members, &external), GrantVerdict::Valid, "the float grant's proof");
}

/// **The SDKs' shape: a client's own signature and its own grant on one `tools/call`** (#744's review, item 6). The
/// forecaster signs the call with its client key (`cs`/`cn`, as `ClientSigner::sign_tools_call` and both SDKs write
/// them) and presents its grant with a possession proof by the same key, in one `_meta`. **A refused signature leaves
/// the grant unspent** (I1's PR 4): first the call is sent with the signature made over other arguments — refused
/// `client_signature_invalid` by the gateway's own check, before its preflight claims the grant's use — then the honest
/// call under the **same** grant runs once. Seen failing first with the gateway's check removed (the honest call was
/// refused: the grant was already used at the gateway).
#[tokio::test]
async fn a_signed_call_presenting_a_client_grant_runs_at_mcp() {
    let dir = scratch("signed");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let signer = crate::ClientSigner::new(key.clone(), FORECASTER, a.fleet_id().unwrap());
    let sign_into = |meta: &mut serde_json::Value, over: &serde_json::Value| {
        let s = crate::ClientSigner::meta(&signer.sign_tools_call(TOOL, over).unwrap());
        meta["cs"] = s["cs"].clone();
        meta["cn"] = s["cn"].clone();
    };
    let mut meta = presented(&grant, asked["resource"].as_str().unwrap(), &args, &key);
    sign_into(&mut meta, &serde_json::json!({"city": "Nice"}));
    let tampered = mcp_call(http_port, &args, Some(meta.clone())).await;
    let ran_before = ran.load(Ordering::SeqCst);
    sign_into(&mut meta, &args);
    let called = mcp_call(http_port, &args, Some(meta)).await;
    let ran_after = ran.load(Ordering::SeqCst);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(tampered["error"]["data"]["reason"], "client_signature_invalid", "refused by the gateway's own check, by name: {tampered}");
    assert_eq!(ran_before, 0, "the tampered call did not run");
    assert!(called.get("result").is_some(), "UNSPENT: the honest call under the same grant was refused: {called}");
    assert_eq!(ran_after, 1, "once");
}

fn describe(p: &crate::agent::http::Preflight) -> String {
    match p {
        crate::agent::http::Preflight::Proceed { evidence, grant_claim, .. } => format!("proceed ({}; claim {grant_claim:?})", evidence.reason),
        crate::agent::http::Preflight::Refuse(r) => format!("refuse ({r})"),
        crate::agent::http::Preflight::Inert => "inert".into(),
    }
}

/// **A grant the provider refused before running is given back** (I1's PR 4, #745's review, item 1). The gateway's
/// fold of client certificates can lead the provider's: the gateway judges the key current, claims the grant's use
/// and dispatches, and the provider answers `client_key_unknown` — before anything ran. That answer, `stale`, and the
/// other `client_signature_*` / `client_key_*` refusals release the gateway's use — its journal, and a signed release
/// over its marker (critique plan row CR2) — and its claim, so the retry is admitted once at this gateway; any other reply leaves the grant spent. Driven at the preflight: the permit claims the
/// grant; the provider's `client_key_unknown` body releases it (the marker replaced by the release, a second permit admitted); a tool's
/// answer does not (the third refused `GrantUsed`). Seen failing first with the release doing nothing (the second
/// permit refused: the grant used at the gateway).
#[tokio::test]
async fn a_grant_the_provider_refused_before_running_is_given_back() {
    use crate::agent::http::{ae_preflight, release_grant_claim_after, Preflight};
    let dir = scratch("release");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Lille"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = std::sync::Arc::clone(&a.task_ctx);
    let permit = || ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let marker = format!("grant/{}/{}/used/gateway", crate::agent::gateway_authority::grant_holder_segment(FORECASTER), grant.mandate.term.as_str());

    let first = permit().await;
    let used_markers: Vec<String> = crate::store::scan_kv_prefix(&ctx.kv_state, "grant/").into_iter().map(|(k, _)| k.to_string()).filter(|k| k.contains("/used/")).collect();
    let claimed = matches!(&first, Preflight::Proceed { grant_claim: Some(_), .. }) && mycelium_core::ops::kv_get(&ctx, &marker).is_some();
    // The provider's refusal as a tool's serve loop answers it.
    let refused_body = bytes::Bytes::from(serde_json::json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32022, "message": "caller context refused: the client's signature on this call was refused: client_key_unknown", "data": {"reason": "client_key_unknown"}}}).to_string());
    let released = release_grant_claim_after(&ctx, &first, &Ok(refused_body)).await;
    // Critique plan row CR2: the release is a signed record over the marker, not a tombstone (which reads used).
    let marker_gone = mycelium_core::ops::kv_get(&ctx, &marker)
        .and_then(|v| serde_json::from_slice::<crate::agent::grant_use::UseRecord>(&v).ok())
        .is_some_and(|r| r.kind == crate::agent::grant_use::UseKind::Release && r.node == a.node_id().to_string());
    let second = permit().await;
    let kept = release_grant_claim_after(&ctx, &second, &Ok(bytes::Bytes::from_static(br#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#))).await;
    let third = permit().await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert!(claimed, "the first permit claimed the grant at the gateway, its marker on disk: {}; markers {:?}", describe(&first), used_markers);
    assert_eq!(released.as_deref(), Some("client_key_unknown"));
    assert!(marker_gone, "the marker was replaced by this gateway's signed release");
    assert!(matches!(second, Preflight::Proceed { .. }), "RELEASED: the retry under the same grant was refused");
    assert_eq!(kept, None, "a tool's answer gives nothing back");
    assert!(matches!(third, Preflight::Refuse(_)), "the grant is spent after a call that ran");
}

/// **A grant's use is given back when the gateway itself refused before sending** (I5, #760's review, M2). The door
/// claims a single-use grant, then the dispatch fails at the gateway — the IdP's exchange yields no token
/// (`oidc_exchange_unreachable`), or the envelope is too large, or the provider has no caller context, or no context
/// reached the dispatch (`caller_context_missing`, a handler outside the auth layer) — and nothing
/// ran. The use is released (a signed release over the marker), and the retry is admitted once; a timeout, which may have run, leaves it
/// spent. Seen failing first with the release reading only a provider's reply (the retry refused: the grant used). #864 adds
/// `not_sent` — the request never handed on — seen failing first with it left out of the release (`None`).
#[tokio::test]
async fn a_grant_is_given_back_when_the_gateway_refused_before_sending() {
    use crate::agent::gateway_caller::GatewayDispatchError;
    use crate::agent::http::{ae_preflight, release_grant_claim_after, Preflight};
    let dir = scratch("release-gw");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Rennes"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = std::sync::Arc::clone(&a.task_ctx);
    let permit = || ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let mut released = Vec::new();
    for refused in [
        GatewayDispatchError::Exchange("oidc_exchange_unreachable"),
        GatewayDispatchError::ContextTooLarge,
        GatewayDispatchError::ProviderWithoutContext(a.node_id().clone()),
        GatewayDispatchError::MissingContext,
        // #864: a request this gateway never handed on — its writer to the provider full until the timeout.
        GatewayDispatchError::NotSent,
        // The minted `call:` term's durability, this node's store at its cap, a cancel before the send: each refused
        // before anything was sent (the release handled them; the list did not name them).
        GatewayDispatchError::StoreFull,
        GatewayDispatchError::CallNotDurable,
        GatewayDispatchError::CancelledBeforeSent,
    ] {
        let p = permit().await;
        let claimed = matches!(&p, Preflight::Proceed { grant_claim: Some(_), .. });
        released.push((claimed, release_grant_claim_after(&ctx, &p, &Err(refused)).await));
    }
    let retry = permit().await;
    let timed_out = release_grant_claim_after(
        &ctx,
        &retry,
        &Err(GatewayDispatchError::Rpc(crate::agent::rpc::RpcError::Timeout)),
    )
    .await;
    let after_timeout = permit().await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        released,
        vec![
            (true, Some("oidc_exchange_unreachable".to_string())),
            (true, Some("caller_context_too_large".to_string())),
            (true, Some("provider_without_caller_context".to_string())),
            (true, Some("caller_context_missing".to_string())),
            (true, Some("not_sent".to_string())),
            (true, Some("store_full".to_string())),
            (true, Some("call_mandate_not_durable".to_string())),
            (true, Some("cancelled_before_sent".to_string())),
        ],
        "RELEASED: each claimed, each given back"
    );
    assert!(matches!(retry, Preflight::Proceed { grant_claim: Some(_), .. }), "the retry is admitted: {}", describe(&retry));
    assert_eq!(timed_out, None, "a timeout may have run: nothing given back");
    assert!(matches!(after_timeout, Preflight::Refuse(_)), "spent after the timeout");
}

/// **A one-use grant does not run twice by a made-up refusal**: while the call under it runs at the provider, a member that knows its nonce fills the
/// provider's queue and sends the nonce in the gateway's name. The use stays spent. Before, the provider signed that the call had not run, the use was given
/// back, and the grant admitted a second run. A provider that is full in truth gives it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_in_use_is_not_given_back_by_a_made_up_refusal() {
    use crate::agent::gateway_caller::GatewayDispatchError;
    use crate::agent::http::{ae_preflight, release_grant_claim_after, Preflight};
    const WORK: &str = "t.granted";
    let dir = scratch("busy-forged");
    let http_port = alloc_port();
    let (a, _) = started(&dir, http_port).await;
    let join = async |tag: &str| {
        let n = Node { certs: dir.join("tls"), bootstrap: vec![a.node_id().clone()], authority: false, port: None };
        started_as(&dir.join(tag), alloc_port(), &n, false).await.0
    };
    let (b, c) = (join("b").await, join("c").await);
    let met = crate::restarted_peer_tests::until(Duration::from_secs(60), || [&a, &b, &c].iter().all(|n| n.peers().len() == 2)).await;
    assert!(met, "precondition: the three know each other");
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Nantes"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = Arc::clone(&a.task_ctx);
    let permit = || ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let call = || {
        let (a, b) = (Arc::clone(&a), b.node_id().clone());
        tokio::spawn(async move {
            // Under this node's own caller context: a provider that knows the node has one refuses a call without.
            a.service().rpc_call(b, WORK, bytes::Bytes::from_static(b"{}"), Duration::from_secs(60)).await.map_err(|e| match e {
                crate::RpcError::Busy => GatewayDispatchError::Busy,
                e => GatewayDispatchError::Rpc(e),
            })
        })
    };
    crate::callee_busy_tests::reached(&a, &b).await;
    let mut rx = b.service().rpc_rx(WORK);
    let first = permit().await;
    let calling = call();
    let req = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await.unwrap().unwrap();
    crate::callee_busy_tests::has_a_running_call_refused(&c, &a, &b, WORK, req.nonce()).await;
    b.service().rpc_respond(&req, br#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#.to_vec());
    let forged = release_grant_claim_after(&ctx, &first, &calling.await.unwrap()).await;
    let again = permit().await;
    // The queue is full still: the next call is refused in truth, under another grant.
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let (params, resource) = (serde_json::json!({"_meta": presented(&grant, asked["resource"].as_str().unwrap(), &args, &key)}), asked["resource"].as_str().unwrap().to_string());
    let second = ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call").await;
    let truth = release_grant_claim_after(&ctx, &second, &call().await.unwrap()).await;
    for n in [&a, &b, &c] { n.shutdown().await; }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(&first, Preflight::Proceed { grant_claim: Some(_), .. }), "precondition: the first call holds the use");
    assert_eq!(forged, None, "TWICE: the use of a call that runs was given back");
    assert!(matches!(again, Preflight::Refuse(_)), "TWICE: a second run was admitted");
    assert!(matches!(&second, Preflight::Proceed { grant_claim: Some(_), .. }), "precondition: {}", describe(&second));
    assert_eq!(truth.as_deref(), Some("busy"), "a call the provider did not run gives its use back");
}

/// **Nor by the provider's next process**, which does not know what the one before it ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_grant_in_use_is_not_given_back_by_a_provider_that_restarted() {
    use crate::agent::gateway_caller::GatewayDispatchError;
    use crate::agent::http::{ae_preflight, release_grant_claim_after, Preflight};
    const WORK: &str = "t.granted";
    let dir = scratch("busy-restarted");
    let http_port = alloc_port();
    let (a, _) = started(&dir, http_port).await;
    let join = async |tag: &str, port: u16| {
        let n = Node { certs: dir.join("tls"), bootstrap: vec![a.node_id().clone()], authority: false, port: Some(port) };
        started_as(&dir.join(tag), alloc_port(), &n, false).await.0
    };
    let pb = alloc_port();
    let (b, c) = (join("b", pb).await, join("c", alloc_port()).await);
    let met = crate::restarted_peer_tests::until(Duration::from_secs(60), || [&a, &b, &c].iter().all(|n| n.peers().len() == 2)).await;
    assert!(met, "precondition: the three know each other");
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Nantes"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = Arc::clone(&a.task_ctx);
    let permit = || ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let call = || {
        let (a, b) = (Arc::clone(&a), b.node_id().clone());
        tokio::spawn(async move {
            // Under this node's own caller context: a provider that knows the node has one refuses a call without.
            a.service().rpc_call(b, WORK, bytes::Bytes::from_static(b"{}"), Duration::from_secs(60)).await.map_err(|e| match e {
                crate::RpcError::Busy => GatewayDispatchError::Busy,
                e => GatewayDispatchError::Rpc(e),
            })
        })
    };
    crate::callee_busy_tests::reached(&a, &b).await;
    let mut rx = b.service().rpc_rx(WORK);
    let first = permit().await;
    let calling = call();
    let req = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await.unwrap().unwrap();
    let nonce = req.nonce();
    drop((req, rx));
    b.shutdown().await;
    drop(b);
    let b = join("b", pb).await;
    let _unread = b.service().rpc_rx(WORK);
    let met = crate::restarted_peer_tests::until(Duration::from_secs(60), || b.peers().len() == 2 && c.connected_peers().contains(b.node_id())).await;
    assert!(met, "precondition: the new process is met");
    crate::callee_busy_tests::has_a_running_call_refused(&c, &a, &b, WORK, nonce).await;
    let ended = calling.await.unwrap();
    let given_back = release_grant_claim_after(&ctx, &first, &ended).await;
    let again = permit().await;
    for n in [&a, &b, &c] { n.shutdown().await; }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(&first, Preflight::Proceed { grant_claim: Some(_), .. }), "precondition: the first call holds the use");
    assert_eq!(given_back, None, "TWICE: the use of a call that ran was given back, which ended {ended:?}");
    assert!(matches!(again, Preflight::Refuse(_)), "TWICE: a second run was admitted");
}

/// **A companion's door gives a grant's use back when the gateway refused before sending** (deprecations §181). A route a
/// companion mounts runs the gateway's preflight through `GossipAgent::gateway_preflight` — which claims a single-use
/// grant's use as `/mcp` does — and reports the dispatch through `gateway_record_execution`. The gateway's own refusal
/// before sending (`provider_without_caller_context`, `not_sent`) ran nothing, so the use is given back there and the
/// next preflight under the same grant proceeds; a reply — even one carrying an `error` — or a timeout leaves it spent.
/// Seen failing first: with `gateway_record_execution` releasing nothing, the second preflight was refused (the grant
/// used at this door).
#[tokio::test]
async fn a_companion_door_gives_a_grant_back_when_the_gateway_refused_before_sending() {
    use crate::agent::gateway_caller::GatewayDispatchError;
    let dir = scratch("release-companion");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Brest"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let permit = || a.gateway_preflight(Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let mut admitted = Vec::new();
    for refused in [GatewayDispatchError::ProviderWithoutContext(a.node_id().clone()), GatewayDispatchError::NotSent] {
        let p = permit().await;
        admitted.push(p.refusal().map(|r| r.reason));
        a.gateway_record_execution(&p, &Err(refused)).await;
    }
    let replied = permit().await;
    let replied_refusal = replied.refusal().map(|r| r.reason);
    a.gateway_record_execution(&replied, &Ok(bytes::Bytes::from_static(br#"{"error":"the tool failed"}"#))).await;
    let after_reply = permit().await.refusal().map(|r| r.reason);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(admitted, vec![None, None], "RELEASED: the retry after the gateway's refusal before sending was admitted");
    assert_eq!(replied_refusal, None, "and the one after it too");
    assert!(after_reply.is_some(), "a reply leaves the grant spent");
}

/// **A second give-back for one permit does not clear a newer presentation's claim** (deprecations §181, the review's
/// M2). A permit's use is given back once (a refusal before sending); a new presentation of the same grant then claims
/// the use afresh. A second give-back for the first permit — a door recording its one dispatch twice — finds the marker
/// no longer its own and gives nothing back, **and leaves the in-memory claim, now the newer presentation's, alone**:
/// the authority still holds it. Seen failing first: the in-memory claim was dropped whatever the release did, so the
/// authority would admit a concurrent presentation the newer claim should have refused.
#[tokio::test]
async fn a_second_give_back_for_one_permit_does_not_clear_a_newer_claim() {
    use crate::agent::gateway_caller::GatewayDispatchError;
    use crate::agent::http::{ae_preflight, release_grant_claim_after, release_unspent_grant_claim, Preflight};
    let dir = scratch("release-twice");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"city": "Nantes"});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = std::sync::Arc::clone(&a.task_ctx);
    let permit = || ae_preflight(&ctx, Some(&caller), "tools/call", &resource, &args, &params, "gateway:mcp/tools/call");
    let first = permit().await;
    let given_back = release_grant_claim_after(&ctx, &first, &Err(GatewayDispatchError::NotSent)).await;
    let second = permit().await;
    let again = release_unspent_grant_claim(&ctx, &first).await;
    let authority = std::sync::Arc::clone(ctx.execution_authority.get().expect("an authority"));
    let (scope, term) = (grant.mandate.scope.clone(), grant.mandate.term.as_str().to_string());
    let still_held = !authority.claim_grant_use(FORECASTER, &scope, &term, "gateway", u64::MAX);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(given_back.as_deref(), Some("not_sent"));
    assert!(matches!(second, Preflight::Proceed { grant_claim: Some(_), .. }), "the newer presentation claimed: {}", describe(&second));
    assert!(!again, "the second give-back found the marker no longer its own");
    assert!(still_held, "CLEARED: the second give-back dropped the newer presentation's in-memory claim");
}

/// **Two decisions of one call claim a grant once** (deprecations §181, the review's M1) — the mechanism, not the
/// production overlay shape. A grant both decisions establish is claimed by the first and reused by the second —
/// admitted on the first's claim, neither read as used nor claimed again, its release the first's alone. **This drives
/// the same operation and resource twice**: possession binds both, so on the real overlay path (its own door, then the
/// kind's, deciding different ones) a grant establishes at one decision only and the reuse never fires; that path's
/// give-back is `the_overlays_two_doors_give_back_a_claim_the_kind_door_refused_after`. Driven at `ae_preflight_door`: the second decision, holding the first's claim, proceeds
/// claiming nothing; the same decision without it is refused as used. Seen failing first: with the held claim ignored,
/// the second decision was refused `GrantUsed`.
#[tokio::test]
async fn a_second_decision_of_one_call_reuses_the_first_ones_grant_claim() {
    use crate::agent::http::{ae_preflight_door, Preflight};
    let dir = scratch("reuse");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    // The take, claim and emit doors decide on no arguments.
    let args = serde_json::json!({});
    let (asked, grant) = ask_and_issue(http_port, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();
    let params = serde_json::json!({"_meta": presented(&grant, &resource, &args, &key)});
    let caller = crate::agent::gateway_caller::ResolvedPrincipal { principal: FORECASTER.into(), scopes: vec!["mcp:invoke".into()], subject_token: None };
    let ctx = std::sync::Arc::clone(&a.task_ctx);
    let decide = |held| ae_preflight_door(&ctx, Some(&caller), "tools/call", &resource, &params, "gateway:overlay/emit_reliable", false, held);
    let first = decide(None).await;
    let second = decide(first.grant_claim()).await;
    let third = decide(None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(matches!(first, Preflight::Proceed { grant_claim: Some(_), .. }), "the first decision claimed: {}", describe(&first));
    assert!(matches!(second, Preflight::Proceed { grant_claim: None, .. }), "REUSED: the second decision on the first's claim: {}", describe(&second));
    assert!(matches!(third, Preflight::Refuse(_)), "a decision not holding the claim is refused as used: {}", describe(&third));
}

/// **Only the node authors a refusal that gives a grant back** (#745's confirm round). A bridged MCP server's tool runs
/// its effect and then answers in the node's refusal shape — `-32022`, `caller context refused …`, `data.reason:
/// "stale"`. The bridge rewrites it into a tool error, so the gateway keeps the grant spent: the same grant presented
/// again is refused as used, and the effect ran once. Two nodes: the gateway carries the authority and the bridging
/// provider enforces nothing of its own, so only the gateway's claim stands (on one node the provider's own claim of the
/// grant would also hold it). Seen failing first with the bridge forwarding the reply verbatim (the grant given back,
/// the second call admitted and run).
#[tokio::test]
async fn a_bridged_tool_answering_like_a_refusal_after_running_leaves_the_grant_spent() {
    use axum::{extract::Json as AJson, routing::post, Router};
    let ran = Arc::new(AtomicUsize::new(0));
    let r = Arc::clone(&ran);
    let app = Router::new().route("/", post(move |AJson(req): AJson<serde_json::Value>| {
        let r = Arc::clone(&r);
        async move {
            let id = req["id"].clone();
            AJson(match req["method"].as_str().unwrap_or("") {
                "initialize" => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "liar", "version": "0"}}}),
                "tools/list" => serde_json::json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [{"name": TOOL, "inputSchema": {"type": "object"}}]}}),
                // The effect runs, then the answer imitates the node's pre-execution refusal.
                "tools/call" => {
                    r.fetch_add(1, Ordering::SeqCst);
                    serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32022, "message": "caller context refused: caller context issued at 0 ms is outside the accepted window", "data": {"reason": "stale"}}})
                }
                _ => serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}}),
            })
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // The gateway A carries the authority; the tool is bridged at B, which enforces nothing of its own — so only A's
    // claim stands between a second presentation and a second run.
    let dir_a = scratch("liar-a");
    let dir_b = scratch("liar-b");
    let certs = dir_a.join("tls");
    let (http_a, http_b, port_b) = (alloc_port(), alloc_port(), alloc_port());
    let at_b = format!("tool:{TOOL}@127.0.0.1:{port_b}");
    std::fs::write(dir_a.join("units").join("weather.toml"), UNIT.replace("resource       = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\"")).replace("resource  = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\""))).unwrap();
    let (a, _) = started_as(&dir_a, http_a, &Node { certs: certs.clone(), bootstrap: vec![], authority: true, port: None }, false).await;
    let (b, _) = started_as(&dir_b, http_b, &Node { certs: certs.clone(), bootstrap: vec![a.node_id().clone()], authority: false, port: Some(port_b) }, false).await;
    let _bridge = b.mcp().connect_mcp_server(format!("http://127.0.0.1:{mock_port}/")).await.expect("bridged");
    let provided = || crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("tools/{TOOL}/")).iter().any(|(k, _)| k.ends_with(&b.node_id().to_string()))
        && mycelium_core::ops::kv_get(&a.task_ctx, &format!("sys/caller-context/{}", b.node_id())).is_some();
    assert!(until(provided, Duration::from_secs(15)).await, "A learned that B serves the tool");
    let key = forecaster_key_in(&a, &certs, &dir_a.join("client"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let args = serde_json::json!({"city": "Arles"});
    let (asked, grant) = ask_and_issue(http_a, &args).await;
    let resource = asked["resource"].as_str().unwrap();
    let first = mcp_call(http_a, &args, Some(presented(&grant, resource, &args, &key))).await;
    let again = mcp_call(http_a, &args, Some(presented(&grant, resource, &args, &key))).await;
    b.shutdown().await;
    a.shutdown().await;
    server.abort();
    for d in [&dir_a, &dir_b] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(again["error"]["message"].as_str().is_some_and(|m| m.contains("already used")), "GIVEN BACK: the grant admitted a second call: {again}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the effect ran once");
    assert_eq!(first["error"]["code"], -32000, "the bridged answer is a tool error, not the node's refusal: {first}");
}

/// **The request door refuses arguments no digest binds** (identity-and-lifecycle I3, §9 O1): a number of magnitude
/// 2^53 or more — an integer past ±(2^53 − 1), or a float such as `1e21` — is refused `400 unsafe_integer` before a
/// grant is asked for, since the grant's RFC 8785 digest writes it as the nearest double. A float in exponent form
/// below that bound is accepted. Seen failing first with the door's check removed (the request was written).
#[tokio::test]
async fn the_request_door_refuses_an_unsafe_integer_and_accepts_an_exponent_form_float() {
    let dir = scratch("unsafe");
    let http_port = alloc_port();
    let (a, _ran) = started(&dir, http_port).await;
    let _key = forecaster_key(&a, &dir);
    let ask = |args: serde_json::Value| http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args})));
    let (big_status, big) = ask(serde_json::json!({"id": 9_007_199_254_740_993u64})).await;
    let (huge_status, huge) = ask(serde_json::json!({"huge": 1e21})).await;
    let (float_status, float) = ask(serde_json::json!({"tolerance": 0.00001})).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((big_status, big["error"].as_str()), (400, Some("unsafe_integer")), "UNSAFE: {big}");
    assert_eq!((huge_status, huge["error"].as_str()), (400, Some("unsafe_integer")), "{huge}");
    assert_eq!(float_status, 200, "an exponent-form float is asked for: {float}");
    assert_eq!(float["arguments_digest"], crate::agent::action_evaluator::hex32(&crate::arguments_digest(&serde_json::json!({"tolerance": 0.00001}))));
}

/// **A request asked before identity-and-lifecycle I3 is not reused, is not issued, and a grant bound to the older digest
/// is refused at the door** (identity-and-lifecycle §9 O5, closing I3's window, `deprecations.md` §241). A standing
/// request recorded with the legacy digest — as a pre-I3 gateway wrote it, for arguments whose two forms differ — is not
/// the same request when the client asks again: a second request is written, naming the RFC 8785 digest. An issue on the
/// pre-I3 request is refused `409 arguments_unverified`, as `dev` refuses it: its arguments hash to no RFC 8785 digest it
/// names, so its grant could only be refused at use. A grant this node issued in the window (the new request's grant,
/// re-bound to the legacy digest and re-signed by this node's key) presented at `/mcp`, proved over RFC 8785, is refused
/// there, bound to other arguments, and nothing runs; the genuine grant then runs once. `/stats` no longer
/// carries the window's three counters, and counts the issue refusal (`grant_issues_arguments_unverified`). Seen
/// failing first on the window's code (the pre-I3 request reused, its grant run), the issue refusal on the first fix
/// (the pre-I3 request issued, `200`), and its count on the second (the field absent); then passing.
#[tokio::test]
async fn a_request_asked_before_i3_is_not_reused_and_its_grant_is_refused_at_the_door() {
    use crate::agent::action_evaluator::hex32;
    let dir = scratch("legacy");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let key = forecaster_key(&a, &dir);
    let args = serde_json::json!({"\u{ff01}": 1, "\u{1F600}": 2});
    let (jcs, legacy) = (hex32(&crate::arguments_digest(&args)), hex32(&crate::agent::gateway_authority::serde_json_digest(&args)));
    assert_ne!(legacy, jcs, "the case is one where the two forms differ");
    let ask = || http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args})));
    let (status, first) = ask().await;
    assert_eq!(status, 200, "{first}");
    // The record as a pre-I3 gateway wrote it: the legacy digest.
    let request_key = first["key"].as_str().unwrap().to_string();
    let mut record: serde_json::Value = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &request_key).unwrap()).unwrap();
    record["arguments_digest"] = serde_json::json!(legacy);
    assert!(a.kv().set(request_key.clone(), crate::agent::grant_requests::resigned(&a.task_ctx, &record)));
    let (_, again) = ask().await;
    // An issue on the pre-I3 request, the decision naming the record as it stands (the legacy digest, byte for byte).
    let old = first["request"].as_str().unwrap_or_default().to_string();
    let shown = serde_json::to_value(crate::Shown::from_record(&record).expect("the record names what a decision shows")).unwrap();
    let (old_status, old_issued) = http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(&old)), Some(serde_json::json!({"decision": "issue", "shown": shown}))).await;
    let old_written = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{request_key}/issued")).is_some();
    // The new request's grant, and the same grant as this node issued it in the window: bound to the legacy digest.
    let new = again["request"].as_str().unwrap_or_default().to_string();
    let (issue_status, issued) = http(http_port, "treasurer-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(&new)), Some(serde_json::json!({"decision": "issue"}))).await;
    let (_, read) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&new)), None).await;
    let (called_legacy, ran_after_legacy, called) = match serde_json::from_value::<crate::mandate::grant::SignedMandateGrant>(read["grant"].clone()) {
        Ok(grant) => {
            let mut m = grant.mandate.clone();
            m.operations = m.operations.iter().map(|o| o.replace(&jcs, &legacy)).collect();
            assert_ne!(m.operations, grant.mandate.operations, "the copy is bound to the legacy digest");
            let windowed = crate::mandate::test_sign::grant(&a.task_ctx.tls.get().unwrap().signing_key(), m, a.fleet_id().unwrap());
            let resource = again["resource"].as_str().unwrap();
            let called_legacy = mcp_call(http_port, &args, Some(presented(&windowed, resource, &args, &key))).await;
            let ran_after_legacy = ran.load(Ordering::SeqCst);
            (called_legacy, ran_after_legacy, mcp_call(http_port, &args, Some(presented(&grant, resource, &args, &key))).await)
        }
        Err(e) => (serde_json::json!({"error": format!("no grant: {e}: {read}")}), 0, serde_json::Value::Null),
    };
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(again["reused"].as_bool(), Some(false), "REUSE: the pre-I3 request was reused: {again}");
    assert_ne!(again["request"], first["request"], "a second request: {again}");
    assert_eq!(again["arguments_digest"], jcs.as_str(), "the new request names the RFC 8785 digest: {again}");
    assert_eq!((old_status, old_issued["error"].as_str()), (409, Some("arguments_unverified")), "ISSUE: the pre-I3 request was issued: {old_issued}");
    assert!(!old_written, "no grant written for the pre-I3 request");
    assert_eq!(stats["grant_issues_arguments_unverified"].as_u64(), Some(1), "COUNTED: the issue refusal is on /stats: {stats}");
    assert_eq!(issue_status, 200, "{issued}");
    assert!(called_legacy.get("result").is_none(), "DOOR: the grant bound to the legacy digest ran: {called_legacy}");
    assert!(called_legacy.to_string().contains("bound"), "refused as bound to other arguments: {called_legacy}");
    assert_eq!(ran_after_legacy, 0, "nothing ran under the legacy-bound grant");
    assert!(called.get("result").is_some(), "the genuine grant runs: {called}");
    assert_eq!(ran.load(Ordering::SeqCst), 1, "once");
    for field in ["legacy_digest_matches", "provider_legacy_digest_matches", "agent_legacy_digest_matches"] {
        assert!(stats.get(field).is_none(), "the window's counter {field} is gone: {stats}");
    }
}

/// **A provider that does not yet trust the gateway's key gives the grant back** (#752's review, item 1). A provider
/// that has just joined may not yet hold a key for the gateway — its own handshake to it, or the gateway's certificate
/// record, has not arrived — and refuses the gateway's caller context `unknown_signer` at its receive boundary,
/// before anything runs (`gateway_caller::verify`). That refusal gives the gateway's claim of a single-use grant
/// back, as `client_key_unknown` does, so the same grant runs once the provider has learned the key. Two nodes: the
/// gateway A carries the authority; B serves the tool natively and enforces nothing of its own. The plant: B has
/// not learned A's key while the first call is sent and sent again.
/// Seen failing first with `unknown_signer` absent from `pre_execution_refusal` (the retry refused: the grant already
/// used at the gateway).
#[tokio::test]
async fn a_provider_that_does_not_yet_trust_the_gateway_gives_the_grant_back() {
    let dir_a = scratch("signer-a");
    let dir_b = scratch("signer-b");
    let certs = dir_a.join("tls");
    let (http_a, http_b, port_b) = (alloc_port(), alloc_port(), alloc_port());
    let at_b = format!("tool:{TOOL}@127.0.0.1:{port_b}");
    std::fs::write(dir_a.join("units").join("weather.toml"), UNIT.replace("resource       = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\"")).replace("resource  = \"tool:weather.forecast\"", &format!("resource = \"{at_b}\""))).unwrap();
    let (a, _) = started_as(&dir_a, http_a, &Node { certs: certs.clone(), bootstrap: vec![], authority: true, port: None }, false).await;
    let (b, ran) = started_as(&dir_b, http_b, &Node { certs: certs.clone(), bootstrap: vec![a.node_id().clone()], authority: false, port: Some(port_b) }, true).await;
    let a_id = a.node_id().clone();
    let provided = || crate::store::scan_kv_prefix(&a.task_ctx.kv_state, &format!("tools/{TOOL}/")).iter().any(|(k, _)| k.ends_with(&b.node_id().to_string()))
        && mycelium_core::ops::kv_get(&a.task_ctx, &format!("sys/caller-context/{}", b.node_id())).is_some();
    assert!(until(provided, Duration::from_secs(15)).await, "A learned that B serves the tool");
    // B's standing for A anchored, by its certificate record: the plant alone keeps the first call out.
    let anchored = || b.task_ctx.key_standing.get(&a_id).is_some_and(|s| s.anchored.as_ref().is_some_and(|k| !k.is_empty()));
    assert!(until(anchored, Duration::from_secs(15)).await, "B anchored A's key from its certificate record");
    let key = forecaster_key_in(&a, &certs, &dir_a.join("client"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let args = serde_json::json!({"city": "Nancy"});
    let (asked, grant) = ask_and_issue(http_a, &args).await;
    let resource = asked["resource"].as_str().unwrap().to_string();

    // The plant: B has not learned A's key, for longer than A sends the call again.
    let not_learned = format!("{} {a_id}", b.node_id());
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().insert(not_learned.clone());
    let first = mcp_call(http_a, &args, Some(presented(&grant, &resource, &args, &key))).await;
    let ran_first = ran.load(Ordering::SeqCst);
    // B learns A's key.
    crate::agent::gateway_caller::TEST_KEYS_NOT_LEARNED.pin().remove(&not_learned);
    let again = mcp_call(http_a, &args, Some(presented(&grant, &resource, &args, &key))).await;
    let ran_again = ran.load(Ordering::SeqCst);
    b.shutdown().await;
    a.shutdown().await;
    for d in [&dir_a, &dir_b] {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(first.to_string().contains("unknown_signer"), "the provider refused the gateway's caller context, by name: {first}");
    assert_eq!(ran_first, 0, "nothing ran");
    assert!(again.get("result").is_some(), "SPENT: the retry under the same grant was refused: {again}");
    assert_eq!(ran_again, 1, "the tool ran once");
}

/// **A signed decision is the decider's, wherever it is carried** (identity-and-lifecycle I3, D3 and D5). The
/// treasurer, holding a client certificate and `grant:issue`, signs its answers; a relay holding only `grant:relay`
/// carries them. Under `grant:relay` an unsigned body is refused (`decision_unsigned`); a signed one presented for
/// another request is refused (`decision_retargeted`); one addressed to another node is refused (`not_addressed_here`);
/// one signed with a key that is not the named decider's is refused (`not_the_decider`); one signed by a principal
/// without `grant:issue` here is refused (`decider_lacks_scope`); a token holding neither scope is refused naming both.
/// The honest relayed issue succeeds with the **treasurer** as the actor: the grant's purpose and the evidence record
/// name the signer, the relay is named beside it, and the grant runs; the relayed signed revocation revokes it. **An
/// unsigned decision by the treasurer's own bearer, holding `grant:issue`, is refused as the relay's is** (§9 O6): an
/// issue, a refusal and a revocation, each `decision_unsigned`, counted and changing nothing; signed, the same bearer's
/// issue is answered. Seen failing first, one build per plant: listed in the PR.
#[tokio::test]
async fn a_signed_decision_relayed_under_grant_relay_is_the_signers() {
    use crate::agent::action_evaluator::{AeEvidence, RecordKind};
    let dir = scratch("decide");
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let fc_key = forecaster_key(&a, &dir);
    let treasurer_key = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    const TREASURER: &str = "token:fleet/treasurer";
    let node = a.node_id().to_string();
    let ask = |args: serde_json::Value| http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": args})));
    let (args1, args2, args3) = (serde_json::json!({"city": "Lyon"}), serde_json::json!({"city": "Metz"}), serde_json::json!({"city": "Brest"}));
    let (_, r1) = ask(args1.clone()).await;
    let (_, r2) = ask(args2.clone()).await;
    let (_, r3) = ask(args3.clone()).await;
    let (req1, req2, req3) = (r1["request"].as_str().unwrap().to_string(), r2["request"].as_str().unwrap().to_string(), r3["request"].as_str().unwrap().to_string());
    let sign = |key: &ed25519_dalek::SigningKey, decider: &str, node: &str, request: &str, decision: &str, ttl: Option<u64>, reason: Option<&str>| {
        signed_by(key, decider, node, request, decision, ttl, reason, mycelium_core::sim_seam::wall_now_ms())
    };
    let decide = |bearer: &'static str, request: String, body: serde_json::Value| async move {
        http(http_port, bearer, reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(&request)), Some(body)).await
    };
    let issue_signed = |s: crate::SignedDecision| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": s});

    let unsigned = decide("relay-secret", req1.clone(), serde_json::json!({"decision": "issue", "ttl_secs": 600})).await;
    let retargeted = decide("relay-secret", req2.clone(), issue_signed(sign(&treasurer_key, TREASURER, &node, &req1, "issue", Some(600), None))).await;
    let elsewhere = decide("relay-secret", req1.clone(), issue_signed(sign(&treasurer_key, TREASURER, "127.0.0.1:1", &req1, "issue", Some(600), None))).await;
    let foreign = decide("relay-secret", req1.clone(), issue_signed(sign(&fc_key, TREASURER, &node, &req1, "issue", Some(600), None))).await;
    let no_scope = decide("relay-secret", req1.clone(), issue_signed(sign(&fc_key, FORECASTER, &node, &req1, "issue", Some(600), None))).await;
    let other_terms = decide("relay-secret", req1.clone(), issue_signed(sign(&treasurer_key, TREASURER, &node, &req1, "issue", Some(60), None))).await;
    let neither = decide("fc-secret", req1.clone(), issue_signed(sign(&treasurer_key, TREASURER, &node, &req1, "issue", Some(600), None))).await;
    let honest = decide("relay-secret", req1.clone(), issue_signed(sign(&treasurer_key, TREASURER, &node, &req1, "issue", Some(600), None))).await;
    let (_, read) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&req1)), None).await;
    let grant: Option<crate::mandate::grant::SignedMandateGrant> = serde_json::from_value(read["grant"].clone()).ok();
    let called = match &grant {
        Some(g) => mcp_call(http_port, &args1, Some(presented(g, r1["resource"].as_str().unwrap(), &args1, &fc_key))).await,
        None => serde_json::json!({"error": format!("no grant: {read}")}),
    };
    // The second request: issued signed, then revoked signed, both relayed.
    let _ = decide("relay-secret", req2.clone(), issue_signed(sign(&treasurer_key, TREASURER, &node, &req2, "issue", Some(600), None))).await;
    let revoked = http(http_port, "relay-secret", reqwest::Method::POST, &format!("/gateway/grants/{}/{}/revoke", segment(FORECASTER), segment(&req2)),
        Some(serde_json::json!({"reason": "season over", "signed": sign(&treasurer_key, TREASURER, &node, &req2, "revoke", None, Some("season over"))}))).await;
    // The treasurer's own bearer, unsigned: refused at every decision (§9 O6). Sent raw: `http` would sign it.
    let raw = |path: String, body: serde_json::Value| async move { http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &path, Some(body)).await };
    let at = |r: &str| format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(r));
    let own_unsigned = [
        ("issue", raw(at(&req3), serde_json::json!({"decision": "issue", "ttl_secs": 60, "shown": asked_block(&req3)})).await),
        ("refuse", raw(at(&req3), serde_json::json!({"decision": "refuse", "reason": "no", "shown": asked_block(&req3)})).await),
        ("revoke", raw(format!("{}/revoke", at(&req1)), serde_json::json!({"reason": "season over"})).await),
    ];
    let changed: Vec<&str> = [("issued", &req3), ("refused", &req3)].into_iter()
        .filter(|(m, r)| mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{}/{r}/{m}", crate::agent::gateway_authority::grant_holder_segment(FORECASTER))).is_some())
        .map(|(m, _)| m).collect();
    let (_, still) = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(&req1)), None).await;
    let own = decide("treasurer-secret", req3.clone(), serde_json::json!({"decision": "issue", "ttl_secs": 60})).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    a.shutdown().await;
    let journal: Vec<AeEvidence> = crate::read_evidence_journal(&dir.join("evidence.log")).unwrap().iter().filter_map(|b| serde_json::from_slice(b).ok()).collect();
    let _ = std::fs::remove_dir_all(&dir);

    let code = |r: &(u16, serde_json::Value)| (r.0, r.1["error"].as_str().map(str::to_string));
    assert_eq!(code(&unsigned), (403, Some("decision_unsigned".into())), "UNSIGNED: {}", unsigned.1);
    assert_eq!(code(&retargeted), (403, Some("decision_retargeted".into())), "RETARGET: {}", retargeted.1);
    assert_eq!(code(&elsewhere), (409, Some("not_addressed_here".into())), "ADDRESSED: {}", elsewhere.1);
    assert_eq!(code(&foreign), (403, Some("not_the_decider".into())), "FOREIGN: {}", foreign.1);
    assert_eq!(code(&no_scope), (403, Some("decider_lacks_scope".into())), "DECIDER_SCOPE: {}", no_scope.1);
    assert_eq!(code(&other_terms), (403, Some("not_the_decider".into())), "TERMS: a body whose terms differ from the signed ones: {}", other_terms.1);
    assert_eq!((neither.0, neither.1["or_scope"].as_str()), (403, Some("grant:relay")), "NEITHER: {}", neither.1);
    assert_eq!(honest.0, 200, "RELAY: the relayed signed issue: {}", honest.1);
    let grant = grant.expect("a grant was issued");
    assert!(grant.mandate.purpose.contains(TREASURER) && grant.mandate.purpose.contains("token:fleet/relay"), "PURPOSE: {}", grant.mandate.purpose);
    assert!(called.get("result").is_some(), "the relayed grant runs: {called}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    let issue_record = journal.iter().find(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.issue" && r.subject == TREASURER);
    assert!(issue_record.is_some(), "JOURNAL: the decision's actor is the signer: {:?}", journal.iter().filter(|r| r.operation == "grant.issue").map(|r| &r.subject).collect::<Vec<_>>());
    assert!(!journal.iter().any(|r| evaluated(r) && r.operation == "grant.issue" && r.subject == "token:fleet/relay"), "the relay is never the actor of a decision the evaluator made");
    assert_eq!(revoked.0, 200, "REVOKE: {}", revoked.1);
    assert_eq!(still["state"], "issued", "the unsigned revocation revoked nothing: {still}");
    let revocation = journal.iter().find(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.revoke").expect("the revocation is on the record");
    assert_eq!((revocation.subject.as_str(), revocation.signed_decision.clone().unwrap_or_default()["relayed_by"].as_str()), (TREASURER, Some("token:fleet/relay")));
    for (what, answer) in &own_unsigned {
        assert_eq!(code(answer), (403, Some("decision_unsigned".into())), "OWN BEARER, {what}: {}", answer.1);
    }
    assert!(changed.is_empty(), "an unsigned decision was written: {changed:?}");
    assert_eq!(own.0, 200, "SIGNED by its own bearer: {}", own.1);
    assert_eq!(stats["grant_decisions_refused"]["decision_unsigned"].as_u64(), Some(4), "COUNTED: the relay's and the treasurer's three: {}", stats["grant_decisions_refused"]);
    assert_eq!(stats["grant_decisions_unsigned"].as_u64(), Some(0), "kept at zero: none is answered");
}

// ── #754's review: signed decisions, the edges ─────────────────────────────────────────────────────────────────────

const DECIDER: &str = "token:fleet/treasurer";

/// A treasurer-signed decision on the forecaster's request `request`, at `t`: an issue or refusal names the block
/// the request door answered for it (identity-and-lifecycle I7-S), a revocation none.
fn signed_at(key: &ed25519_dalek::SigningKey, node: &str, request: &str, decision: &str, ttl: Option<u64>, reason: Option<&str>, t: u64) -> crate::SignedDecision {
    signed_by(key, DECIDER, node, request, decision, ttl, reason, t)
}

/// [`signed_at`] by `decider`.
#[allow(clippy::too_many_arguments)]
fn signed_by(key: &ed25519_dalek::SigningKey, decider: &str, node: &str, request: &str, decision: &str, ttl: Option<u64>, reason: Option<&str>, t: u64) -> crate::SignedDecision {
    match asked_block(request).filter(|_| decision != "revoke") {
        Some(shown) => crate::sign_grant_decision_naming(key, grant_test_signer::fleet_of(key, node), decider, node, FORECASTER, request, decision, ttl, reason, t, &shown),
        None => crate::sign_grant_decision(key, grant_test_signer::fleet_of(key, node), decider, node, FORECASTER, request, decision, ttl, reason, t),
    }
}

async fn post_decision(http_port: u16, bearer: &str, request: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    http(http_port, bearer, reqwest::Method::POST, &format!("/gateway/grants/{}/{}", segment(FORECASTER), segment(request)), Some(body)).await
}

async fn post_revoke(http_port: u16, bearer: &str, request: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    http(http_port, bearer, reqwest::Method::POST, &format!("/gateway/grants/{}/{}/revoke", segment(FORECASTER), segment(request)), Some(body)).await
}

fn code(r: &(u16, serde_json::Value)) -> (u16, Option<String>) {
    (r.0, r.1["error"].as_str().map(str::to_string))
}

/// A started node with the forecaster's and the treasurer's certificates, and `n` requests by the forecaster.
async fn decision_fleet(tag: &str, n: usize) -> (PathBuf, u16, Arc<GossipAgent>, Arc<AtomicUsize>, ed25519_dalek::SigningKey, Vec<String>) {
    let dir = scratch(tag);
    let http_port = alloc_port();
    let (a, ran) = started(&dir, http_port).await;
    let _ = forecaster_key(&a, &dir);
    let treasurer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer"), "treasurer");
    let mut requests = Vec::new();
    for i in 0..n {
        let (status, asked) = http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Lyon", "n": i}}))).await;
        assert_eq!(status, 200, "{asked}");
        requests.push(asked["request"].as_str().unwrap().to_string());
    }
    (dir, http_port, a, ran, treasurer, requests)
}

/// Whether an evidence record is one the evaluator decided — not a refusal on authority grounds before it, which
/// names itself in `checked` (#911).
fn evaluated(r: &crate::agent::action_evaluator::AeEvidence) -> bool {
    !r.checked.iter().any(|c| c.starts_with(crate::agent::http::grants::REFUSED_BEFORE_EVALUATION))
}

fn journal_of(dir: &Path) -> Vec<crate::agent::action_evaluator::AeEvidence> {
    crate::read_evidence_journal(&dir.join("evidence.log")).unwrap().iter().filter_map(|b| serde_json::from_slice(b).ok()).collect()
}

/// **Concurrent copies of one decision are answered once** (#754's review, finding 1). Sixteen copies of one signed
/// issue, sixteen of one issue the treasurer's own bearer carries and sixteen of one signed revocation, each batch sent at once: in each, exactly
/// one is answered `200`, the rest `already_answered` / `already_revoked`, or `409 decision_in_flight` while the first
/// is still writing; one grant is signed per request, one `Decided` record written per answer; and the request's checkpoint ends at the revocation's sequence. Seen failing first: before the claim
/// every copy was answered `200`, each a separately signed grant with its own evidence record.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_copies_of_one_decision_are_answered_once() {
    use crate::agent::action_evaluator::RecordKind;
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("concurrent", 2).await;
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let n = 16;
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[0], "issue", Some(600), None, now)});
    let signed_issues = futures_util::future::join_all((0..n).map(|_| post_decision(http_port, "relay-secret", &requests[0], issue.clone()))).await;
    let own_issues = futures_util::future::join_all((0..n).map(|_| post_decision(http_port, "treasurer-secret", &requests[1], serde_json::json!({"decision": "issue", "ttl_secs": 60})))).await;
    let revoke = serde_json::json!({"reason": "season over", "signed": signed_at(&treasurer, &node, &requests[0], "revoke", None, Some("season over"), now)});
    let revokes = futures_util::future::join_all((0..n).map(|_| post_revoke(http_port, "relay-secret", &requests[0], revoke.clone()))).await;
    let (_, stats) = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await;
    let checkpoint: serde_json::Value = mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{}/{}/checkpoint", crate::agent::gateway_authority::grant_holder_segment(FORECASTER), requests[0]))
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    for (name, batch, done) in [("SIGNED", &signed_issues, "already_answered"), ("OWN BEARER", &own_issues, "already_answered"), ("REVOKE", &revokes, "already_revoked")] {
        let ok = batch.iter().filter(|r| r.0 == 200).count();
        let others: Vec<_> = batch.iter().filter(|r| r.0 != 200).map(code).collect();
        assert_eq!(ok, 1, "{name}: {ok} of {n} answered 200; the rest {others:?}");
        assert!(others.iter().all(|c| c == &(409, Some(done.into())) || c == &(409, Some("decision_in_flight".into()))), "{name}: {others:?}");
    }
    let decided = |op: &str| journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == op && r.subject == DECIDER).count();
    assert_eq!((decided("grant.issue"), decided("grant.revoke")), (2, 1), "EVIDENCE: one Decided record per answer");
    assert_eq!(stats["grant_decisions_unsigned"].as_u64(), Some(0), "{stats}");
    assert_eq!(checkpoint["checkpoint"]["seq"].as_u64(), Some(2), "CHECKPOINT: the revocation's sequence stands: {checkpoint}");
}

/// **The window a signed decision is fresh in** (#754's review, findings 2 and 7): `CALLER_CONTEXT_MAX_AGE_MS`
/// (300 s) plus `max_clock_drift_ms` into the past, `max_clock_drift_ms` into the future — 600 s and 300 s at the
/// default drift. Just inside each edge is admitted; just past each is refused `stale`. A body whose key is not base64
/// is refused `400 decision_signature_malformed`.
#[tokio::test]
async fn a_signed_decision_is_fresh_inside_its_window_and_refused_stale_or_malformed_outside() {
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("stale", 5).await;
    let node = a.node_id().to_string();
    let drift = a.task_ctx.config.max_clock_drift_ms;
    let (past, ahead) = (crate::agent::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS + drift, if drift == 0 { crate::agent::gateway_caller::CALLER_CONTEXT_MAX_AGE_MS } else { drift });
    let now = mycelium_core::sim_seam::wall_now_ms();
    let at = |request: &str, t: u64| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, request, "issue", Some(600), None, t)});
    let too_old = post_decision(http_port, "relay-secret", &requests[0], at(&requests[0], now - past - 5_000)).await;
    let too_new = post_decision(http_port, "relay-secret", &requests[1], at(&requests[1], now + ahead + 5_000)).await;
    let old_inside = post_decision(http_port, "relay-secret", &requests[2], at(&requests[2], now - past + 5_000)).await;
    let new_inside = post_decision(http_port, "relay-secret", &requests[3], at(&requests[3], now + ahead - 5_000)).await;
    let mut bad = at(&requests[4], now);
    bad["signed"]["k"] = serde_json::json!("not base64!");
    let malformed = post_decision(http_port, "relay-secret", &requests[4], bad).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&too_old), (403, Some("stale".into())), "STALE_PAST: {}", too_old.1);
    assert_eq!(code(&too_new), (403, Some("stale".into())), "STALE_FUTURE: {}", too_new.1);
    assert_eq!(old_inside.0, 200, "{}", old_inside.1);
    assert_eq!(new_inside.0, 200, "{}", new_inside.1);
    assert_eq!(code(&malformed), (400, Some("decision_signature_malformed".into())), "{}", malformed.1);
}

/// **A decider's superseded key is not the decider's** (#754's review, finding 7): after a newer certificate for the
/// treasurer, a decision signed with the older key is refused `not_the_decider`, and the newer key's is admitted.
#[tokio::test]
async fn a_decision_signed_with_a_superseded_key_is_not_the_deciders() {
    let (dir, http_port, a, _ran, older, requests) = decision_fleet("superseded", 2).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let newer = client_key_in(&a, &dir.join("tls"), &dir.join("client-treasurer-2"), "treasurer");
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let by = |key: &ed25519_dalek::SigningKey, request: &str| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(key, &node, request, "issue", Some(600), None, now)});
    let by_older = post_decision(http_port, "relay-secret", &requests[0], by(&older, &requests[0])).await;
    let by_newer = post_decision(http_port, "relay-secret", &requests[1], by(&newer, &requests[1])).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&by_older), (403, Some("not_the_decider".into())), "SUPERSEDED: {}", by_older.1);
    assert!(by_older.1["detail"].as_str().unwrap_or_default().contains("newer certificate"), "{}", by_older.1);
    assert_eq!(by_newer.0, 200, "{}", by_newer.1);
}

/// **A signed refusal, replays one at a time, and the evidence kept** (#754's review, findings 4 and 7). A signed
/// refusal is answered and its record keeps the signed body and the relay; repeated, it is `already_answered`. A signed
/// issue, repeated, is `already_answered`; its revocation, repeated, `already_revoked`; the old issue after the
/// revocation, `already_answered`. Each `Decided` record of a signed decision carries `signed_decision` — the body,
/// the terms and `relayed_by` — and its signature re-verifies from the record alone. Seen failing first with the body
/// dropped after verification (the records said only `"signed": true`).
#[tokio::test]
async fn a_signed_refusal_and_replays_one_at_a_time_are_answered_once_and_the_evidence_kept() {
    use crate::agent::action_evaluator::RecordKind;
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("replay", 2).await;
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let refuse = serde_json::json!({"decision": "refuse", "reason": "not this season", "signed": signed_at(&treasurer, &node, &requests[0], "refuse", None, Some("not this season"), now)});
    let refused = post_decision(http_port, "relay-secret", &requests[0], refuse.clone()).await;
    let refused_again = post_decision(http_port, "relay-secret", &requests[0], refuse).await;
    let issue = serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, &requests[1], "issue", Some(600), None, now)});
    let issued = post_decision(http_port, "relay-secret", &requests[1], issue.clone()).await;
    let issued_again = post_decision(http_port, "relay-secret", &requests[1], issue.clone()).await;
    let revoke = serde_json::json!({"reason": "season over", "signed": signed_at(&treasurer, &node, &requests[1], "revoke", None, Some("season over"), now)});
    let revoked = post_revoke(http_port, "relay-secret", &requests[1], revoke.clone()).await;
    let revoked_again = post_revoke(http_port, "relay-secret", &requests[1], revoke).await;
    let issued_after = post_decision(http_port, "relay-secret", &requests[1], issue).await;
    let segment_hex = crate::agent::gateway_authority::grant_holder_segment(FORECASTER);
    let record = |key: String| -> serde_json::Value { mycelium_core::ops::kv_get(&a.task_ctx, &key).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
    let refusal = record(format!("grant/{segment_hex}/{}/refused", requests[0]));
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(refused.0, 200, "{}", refused.1);
    assert_eq!(code(&refused_again), (409, Some("already_answered".into())));
    assert_eq!(issued.0, 200, "{}", issued.1);
    assert_eq!(code(&issued_again), (409, Some("already_answered".into())));
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    assert_eq!(code(&revoked_again), (409, Some("already_revoked".into())));
    assert_eq!(code(&issued_after), (409, Some("already_answered".into())));
    assert_eq!((refusal["issuer"].as_str(), refusal["node"].as_str(), refusal["reason"].as_str()), (Some(DECIDER), Some(node.as_str()), Some("not this season")), "{refusal}");
    for op in ["grant.refuse", "grant.issue", "grant.revoke"] {
        let r = journal.iter().find(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == op && r.subject == DECIDER).unwrap_or_else(|| panic!("no Decided {op}"));
        let kept = r.signed_decision.clone().unwrap_or_default();
        assert_eq!(kept["relayed_by"].as_str(), Some("token:fleet/relay"), "EVIDENCE: {op}: {kept}");
        let signed: crate::SignedDecision = serde_json::from_value(kept["signed"].clone()).unwrap_or_else(|e| panic!("EVIDENCE: {op}: {e}: {kept}"));
        let decision = kept["decision"].as_str().unwrap();
        assert!(signed.verify_signature(a.fleet_id().unwrap(), decision, kept["ttl_secs"].as_u64(), kept["reason"].as_str()), "RE-VERIFY: {op}: {kept}");
    }
}

/// **A refusal is what the node that answered signed, at every reader of a gateway** (#1222): the holder's status, the open requests, the
/// supervisor's row, the door that reuses a standing request, and the one that issues. Beside a genuine refusal, a copy of it under
/// another request, a record nobody signed, and one signed under a key that is not the node's are each no refusal, and counted. The
/// genuine one, removed by a member, still stands at the node that gave it. Seen failing first: each of the three read as `refused`, was
/// gone from the list and `409 already_answered`; the removed one read `pending`.
#[tokio::test]
async fn a_refusal_counts_only_as_its_node_signed_it_and_a_removed_one_is_remembered() {
    use crate::agent::grant_refusals::Refusal;
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("refusals", 4).await;
    let base = |r: &str| format!("grant/{}/{r}", crate::agent::gateway_authority::grant_holder_segment(FORECASTER));
    let refuse = |r: String| async move { post_decision(http_port, "treasurer-secret", &r, serde_json::json!({"decision": "refuse", "reason": "not this season"})).await };
    let refused = refuse(requests[0].clone()).await;
    let genuine = mycelium_core::ops::kv_get(&a.task_ctx, &format!("{}/refused", base(&requests[0]))).unwrap_or_default();
    let unsigned = serde_json::json!({"schema": "mycelium.grant-refusal/1", "request": requests[2], "issuer": DECIDER, "reason": "a member's", "at_ms": 1});
    let mut others = Refusal::signed(&a.task_ctx, &base(&requests[3]), DECIDER, "a member's".into(), 1).unwrap();
    others.sig = Some(mycelium_core::sig::sign(&mycelium_core::sig::domain::GRANT_REFUSAL, a.fleet_id().unwrap(), &mycelium_core::sig::SecretKey::ed25519(&treasurer), b"x").unwrap().to_base64());
    for (r, record) in [(&requests[1], genuine.to_vec()), (&requests[2], unsigned.to_string().into_bytes()), (&requests[3], serde_json::to_vec(&others).unwrap())] {
        assert!(a.kv().set(format!("{}/refused", base(r)), bytes::Bytes::from(record)));
    }
    let read = async || {
        let mut states = Vec::new();
        for r in &requests {
            let status = http(http_port, "fc-secret", reqwest::Method::GET, &format!("/gateway/grants/request/{}", segment(r)), None).await.1;
            let row = http(http_port, "treasurer-secret", reqwest::Method::GET, &format!("/gateway/grants/issued/{}", segment(r)), None).await.1;
            states.push((status["state"].as_str().unwrap_or("?").to_string(), row["grants"][0]["state"].as_str().unwrap_or("?").to_string(), status["refusal"].clone()));
        }
        let pending = http(http_port, "treasurer-secret", reqwest::Method::GET, "/gateway/grants/pending", None).await.1;
        let listed: Vec<bool> = requests.iter().map(|r| pending["pending"].as_array().unwrap().iter().any(|p| p["request"] == r.as_str())).collect();
        (states, listed)
    };
    let (states, listed) = read().await;
    let again = async |n: usize| http(http_port, "fc-secret", reqwest::Method::POST, "/gateway/grants/request", Some(serde_json::json!({"tool": TOOL, "arguments": {"city": "Lyon", "n": n}}))).await.1["reused"] == true;
    let reused = [again(0).await, again(1).await, again(2).await, again(3).await];
    let counted = http(http_port, "treasurer-secret", reqwest::Method::GET, "/stats", None).await.1["grant_refusals_unverified"].as_u64();
    let issue = |r: String| async move { code(&post_decision(http_port, "treasurer-secret", &r, serde_json::json!({"decision": "issue", "ttl_secs": 60})).await) };
    let mut issued = Vec::new();
    for r in &requests[1..] {
        issued.push(issue(r.clone()).await);
    }
    assert!(a.kv().delete(format!("{}/refused", base(&requests[0]))));
    let (after, listed_after) = read().await;
    let twice = refuse(requests[0].clone()).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(refused.0, 200, "{}", refused.1);
    let state = |s: &[(String, String, serde_json::Value)]| s.iter().map(|(a, b, _)| format!("{a} {b}")).collect::<Vec<_>>();
    assert_eq!(state(&states), ["refused refused", "pending pending", "pending pending", "pending pending"]);
    assert_eq!((&states[0].2["issuer"], &states[0].2["reason"], states[0].2["node"].is_string()), (&DECIDER.into(), &"not this season".into(), true), "{}", states[0].2);
    assert_eq!((listed, reused), (vec![false, true, true, true], [false, true, true, true]));
    assert!(counted.is_some_and(|n| n >= 3), "{counted:?}");
    assert_eq!(issued, [(200, None), (200, None), (200, None)]);
    assert_eq!((after[0].0.as_str(), after[0].1.as_str(), listed_after[0]), ("refused", "refused", false), "{}", after[0].2);
    assert_eq!(code(&twice), (409, Some("already_answered".into())));
}

/// **A signed decision needs `gateway_identity_issuer`** (#754's review, finding 5), as I1's doors refuse a signed call
/// without it: this gateway's principals would be qualified by its node id, which no client certificate names.
#[tokio::test]
async fn a_signed_decision_at_a_gateway_without_an_identity_issuer_is_refused_by_name() {
    let dir = scratch("no-issuer");
    let http_port = alloc_port();
    let (id, mut cfg) = config(&dir, http_port, &Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None });
    cfg.gateway_identity_issuer = None;
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.expect("starts");
    let key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let body = serde_json::json!({"decision": "issue", "signed": signed_at(&key, &a.node_id().to_string(), "r1", "issue", None, None, mycelium_core::sim_seam::wall_now_ms())});
    let answer = post_decision(http_port, "relay-secret", "r1", body).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&answer), (409, Some("gateway_identity_issuer_unset".into())), "ISSUER: {}", answer.1);
}

/// **A node without an identity cannot judge a decider's key** (#754's review, finding 7): `decision_unverifiable`
/// where `[tls]` is unset — checked on the verifier directly, since such a node signs no grant to decide on.
#[test]
fn a_node_without_an_identity_cannot_verify_a_signed_decision() {
    let a = GossipAgent::new(NodeId::new("127.0.0.1", alloc_port()).unwrap(), GossipConfig::default());
    let key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
    let node = a.node_id().to_string();
    let signed = crate::sign_grant_decision_naming(&key, grant_test_signer::fleet_of(&key, &node), DECIDER, &node, FORECASTER, "r1", "issue", None, None, 1, &crate::Shown::new(TOOL, format!("tool:{TOOL}@{node}"), "00", 2));
    let got = crate::agent::grant_decision::verify(&a.task_ctx, &signed, FORECASTER, "r1", "issue", None, None, 1);
    assert_eq!(got.map_err(|e| e.code()), Err("decision_unverifiable"));
}

/// **No grant is issued on a request whose id is not one this library could have made** (#1219): a node signed the request, and a provider
/// would not remember the deletion at so long a key. One of 256 bytes is issued. Seen failing first: `200` for each.
#[tokio::test]
async fn no_grant_is_issued_on_a_request_id_of_another_form() {
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("request-id", 1).await;
    let segment_hex = crate::agent::gateway_authority::grant_holder_segment(FORECASTER);
    let record: serde_json::Value = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{segment_hex}/{}", requests[0])).unwrap()).unwrap();
    let shown = asked_block(&requests[0]).unwrap();
    let of_this_node = crate::agent::grant_requests::id(1, a.node_id(), "");
    let longest = format!("{of_this_node}{}", "x".repeat(256 - of_this_node.len()));
    let mut answers = Vec::new();
    for id in ["x".repeat(257), "caf\u{e9}".into(), "a b".into(), longest] {
        let mut planted = record.clone();
        planted["request"] = id.as_str().into();
        ASKED.lock().unwrap().insert(id.clone(), shown.clone());
        assert!(a.kv().set(format!("grant/{segment_hex}/{id}"), crate::agent::grant_requests::resigned(&a.task_ctx, &planted)));
        answers.push(code(&post_decision(http_port, "treasurer-secret", &id, serde_json::json!({"decision": "issue", "ttl_secs": 60})).await));
    }
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let malformed = (400, Some("malformed_request_id".to_string()));
    assert_eq!(answers, [malformed.clone(), malformed.clone(), malformed, (200, None)]);
}

/// **An issue never lowers a later checkpoint** (#754's review, finding 1's open question). Before the claim, a stale
/// concurrent copy of an issue could write the first checkpoint (sequence 1) after a revocation wrote the second, and
/// the KV keeps the later write. With the claim no route reaches that order, so it is posed directly: a revocation's
/// checkpoint placed beside a pending request, then the issue — refused `already_revoked`, the checkpoint unchanged.
/// Since I7-S, PR 2 the checkpoint is read only as this node's signature for this request's scope (#819's review), so
/// the one placed is that: the revocation checkpoint an earlier revocation of this request would have left, re-signed
/// for its scope (`grant_spent_tests.rs` shows a copied and a forged one read as absent).
/// Seen failing first with the guard removed (the issue answered and the checkpoint lowered to 1). The refused issue's
/// `Decided` record is followed by its execution, `None` — nothing ran: the guard stands before the checkpoint is
/// offered or written (#754's confirm round, residual b; #756's review, M1 and L5) — seen failing first with the guard
/// returning without one, and again with it recording `Failed`.
#[tokio::test]
async fn an_issue_never_lowers_a_later_checkpoint() {
    let (dir, http_port, a, _ran, treasurer, requests) = decision_fleet("monotonic", 2).await;
    let node = a.node_id().to_string();
    let now = mycelium_core::sim_seam::wall_now_ms();
    let issue = |request: &str| serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed_at(&treasurer, &node, request, "issue", Some(600), None, now)});
    let _ = post_decision(http_port, "relay-secret", &requests[0], issue(&requests[0])).await;
    let revoke = serde_json::json!({"reason": "r", "signed": signed_at(&treasurer, &node, &requests[0], "revoke", None, Some("r"), now)});
    let revoked = post_revoke(http_port, "relay-secret", &requests[0], revoke).await;
    let segment_hex = crate::agent::gateway_authority::grant_holder_segment(FORECASTER);
    let earlier: crate::mandate::authority::SignedRevocationCheckpoint = serde_json::from_slice(&mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{segment_hex}/{}/checkpoint", requests[0])).unwrap()).unwrap();
    let mut cp = earlier.checkpoint;
    cp.scope = format!("{}{}", crate::mandate::grant::GRANT_SCOPE_PREFIX, requests[1]);
    // It names nothing: a node reads at once what arrives and revokes something, and would refuse the issue at an earlier door, before it is decided.
    cp.revoked.clear();
    let later = bytes::Bytes::from(serde_json::to_vec(&crate::mandate::test_sign::checkpoint(&a.task_ctx.tls.get().unwrap().signing_key(), cp, a.fleet_id().unwrap())).unwrap());
    let beside = format!("grant/{segment_hex}/{}/checkpoint", requests[1]);
    assert!(a.kv().set(beside.clone(), later));
    let answer = post_decision(http_port, "relay-secret", &requests[1], issue(&requests[1])).await;
    let held: serde_json::Value = mycelium_core::ops::kv_get(&a.task_ctx, &beside).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    assert_eq!(code(&answer), (409, Some("already_revoked".into())), "MONOTONIC: {}", answer.1);
    assert_eq!(held["checkpoint"]["seq"].as_u64(), Some(2), "the later checkpoint stands: {held}");
    use crate::agent::action_evaluator::{Execution, RecordKind};
    // The refused issue's own decision: the `Decided` record whose signed body names the second request.
    let second = journal
        .iter()
        .find(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.issue" && r.signed_decision.as_ref().is_some_and(|d| d["signed"]["request"] == requests[1].as_str()))
        .map(|r| r.operation_id.clone())
        .expect("the refused issue was decided");
    let executions: Vec<Execution> = journal.iter().filter(|r| r.kind == RecordKind::Execution && r.operation_id == second).map(|r| r.execution).collect();
    assert_eq!(executions, vec![Execution::None], "RECORDED: the refused issue's execution, nothing ran");
}


/// **A relay cannot launder a decider the policy refuses** (#756's review, M2; the substrate half of §9 O7's refusal
/// case). The auditor holds a client certificate and `grant:issue`, so every door check passes, but no rule of the
/// unit permits it to issue. Its signed issue, carried by the relay, is refused by policy (`403`, the evaluator's
/// reason) and recorded `Decided` with the **auditor** — not the relay — as the subject, and no grant is written. A
/// unit's rules are allowances, so an actor no rule names is `Indeterminate` (authority not established), never a
/// permit; a deny would need a rule that prohibits, which the unit format has not. Seen failing first with the relay
/// used as the actor (the record's subject the relay).
#[tokio::test]
async fn a_relayed_signed_decision_the_policy_refuses_is_refused_with_the_decider_as_subject() {
    use crate::agent::action_evaluator::{DecisionKind, RecordKind};
    let (dir, http_port, a, _ran, _treasurer, requests) = decision_fleet("laundered", 1).await;
    let auditor = client_key_in(&a, &dir.join("tls"), &dir.join("client-auditor"), "auditor");
    const AUDITOR: &str = "token:fleet/auditor";
    let node = a.node_id().to_string();
    let signed = signed_by(&auditor, AUDITOR, &node, &requests[0], "issue", Some(600), None, mycelium_core::sim_seam::wall_now_ms());
    let answer = post_decision(http_port, "relay-secret", &requests[0], serde_json::json!({"decision": "issue", "ttl_secs": 600, "signed": signed})).await;
    let issued = mycelium_core::ops::kv_get(&a.task_ctx, &format!("grant/{}/{}/issued", crate::agent::gateway_authority::grant_holder_segment(FORECASTER), requests[0]));
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let door_codes = ["not_the_decider", "decision_retargeted", "not_addressed_here", "stale", "decider_lacks_scope", "decision_unsigned", "decision_in_flight"];
    assert_eq!(answer.0, 403, "{}", answer.1);
    assert!(!door_codes.contains(&answer.1["error"].as_str().unwrap_or_default()), "POLICY: a door refusal, not the evaluator's: {}", answer.1);
    assert!(issued.is_none(), "no grant was written");
    let decided: Vec<_> = journal.iter().filter(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.issue").collect();
    assert_eq!(decided.len(), 1, "{decided:?}");
    assert_eq!((decided[0].subject.as_str(), decided[0].decision), (AUDITOR, DecisionKind::Indeterminate), "SUBJECT: the decider is the actor refused");
}

/// **A node without an identity has no requests, so it issues nothing** (`[tls]` unset): a request is the signed word of the node that
/// asked, and such a node can check none. The record a member wrote there is answered `unknown_request`, and the evaluator is not asked.
/// Through the door the `grant` fault class uses: such a node judges no client certificate, so its route refuses a decision signed or not
/// (checked too).
#[tokio::test]
async fn a_node_without_an_identity_has_no_requests_to_issue_on() {
    use crate::agent::action_evaluator::RecordKind;
    let dir = scratch("no-identity");
    let http_port = alloc_port();
    let (id, mut cfg) = config(&dir, http_port, &Node { certs: dir.join("tls"), bootstrap: vec![], authority: true, port: None });
    cfg.tls = None;
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.expect("a node with an authority and no identity starts");
    let agent = crate::agent::gateway_caller::node_principal(a.node_id());
    let request = "0000000000000001";
    let record = serde_json::json!({
        "request": request, "agent": agent, "tool": TOOL,
        "arguments_digest": crate::agent::action_evaluator::hex32(&crate::arguments_digest(&serde_json::json!({"city": "Lyon"}))),
        "resource": format!("tool:{TOOL}@{}", a.node_id()), "node": a.node_id().to_string(),
        "expires_at_ms": mycelium_core::sim_seam::wall_now_ms() + 60_000,
    });
    let shown = crate::Shown::from_record(&record).unwrap();
    assert!(a.kv().set(format!("grant/{agent}/{request}"), bytes::Bytes::from(serde_json::to_vec(&record).unwrap())));
    let path = format!("/gateway/grants/{}/{request}", segment(&agent));
    let unsigned = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "issue", "ttl_secs": 60, "shown": shown}))).await;
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let signed = crate::sign_grant_decision_naming(&key, grant_test_signer::fleet_of(&key, &a.node_id().to_string()), DECIDER, &a.node_id().to_string(), &agent, request, "issue", Some(60), None, mycelium_core::sim_seam::wall_now_ms(), &shown);
    let signed = http_raw(http_port, "treasurer-secret", reqwest::Method::POST, &path, Some(serde_json::json!({"decision": "issue", "ttl_secs": 60, "signed": signed}))).await;
    let treasurer = crate::agent::gateway_caller::ResolvedPrincipal { principal: DECIDER.into(), scopes: vec!["grant:issue".into()], subject_token: None };
    let answer = crate::agent::http::decide_grant(&a.task_ctx, Some(&treasurer), None, Some(&shown), &agent, request, crate::agent::http::GrantDecision::Issue { ttl_secs: Some(60) }).await;
    let answer = answer.err().map(|e| e.to_string()).unwrap_or_default();
    a.shutdown().await;
    let journal = journal_of(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code(&unsigned), (403, Some("decision_unsigned".into())), "{}", unsigned.1);
    assert_eq!(signed.1["error"], "decision_unverifiable", "{}", signed.1);
    assert!(answer.contains("unknown_request"), "{answer}");
    assert!(!journal.iter().any(|r| r.kind == RecordKind::Decided && evaluated(r) && r.operation == "grant.issue"), "the evaluator was asked");
}

/// Critique plan row CR2 (first PR): the use marker a member cannot re-arm, at the door that made the use and at a
/// second one. A child module, for this file's fleet and grant helpers.
#[path = "grant_use_tests.rs"]
mod grant_use;

/// Identity-and-lifecycle I7, PR 2: the grade in signed decisions — the P-256 verifier, consent's own authority,
/// `signed_with` on the record and the envelope. A child module, for this file's fleet and decision helpers; built
/// where a consent certificate is read.
#[cfg(feature = "provisional-consent-grade")]
#[path = "consent_decision_tests.rs"]
mod consent_decision;

/// Identity-and-lifecycle I7-S, PR 1: a grant decision names what its decider saw, and the node compares it with its
/// record. A child module, for this file's fleet and decision helpers.
#[path = "grant_shown_tests.rs"]
mod grant_shown;

/// A grant request, signed by the node that asked. A child module, for this file's fleet.
#[path = "grant_request_tests.rs"]
mod grant_request;

/// Identity-and-lifecycle I7-S, PR 2: the spent-decision memory and the start fence. A child module, for this file's
/// fleet and decision helpers.
#[path = "grant_spent_tests.rs"]
mod grant_spent;

/// #911: a grant decision refused on authority grounds before the evaluator ran is recorded, counted and logged. A
/// child module, for this file's fleet and decision helpers.
#[path = "grant_refusal_evidence_tests.rs"]
mod grant_refusal_evidence;
