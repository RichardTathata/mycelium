//! Identity-and-lifecycle I1 (D1′): a client's own signature on a gateway call — the vector, the provider's checks
//! at its receive boundary, the replay window, and the `/mcp` door.

use super::client_sig::{client_signature_payload, door_binding_mcp, ClientNonce, ClientSignature, ClientSigner};
use super::gateway_caller::{self, CallerError};
use super::GossipAgent;
#[cfg(feature = "compliance")]
use crate::config::GatewayNamedToken;
use crate::config::{GossipConfig, TlsConfig};
use crate::node_id::NodeId;
use crate::test_util::alloc_port;
use bytes::{BufMut, Bytes, BytesMut};
use mycelium_core::sig;
use rustls::pki_types::pem::PemObject;
use std::path::{Path, PathBuf};
#[cfg(feature = "compliance")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const PRINCIPAL: &str = "token:fleet/forecaster";
const TOOL: &str = "weather.forecast";

fn fresh(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myc-client-sig-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path, port: u16, issuer: Option<&str>) -> GossipConfig {
    let mut cfg = GossipConfig::default();
    cfg.bind_port = port;
    cfg.tls = Some({
        let mut tls = TlsConfig::default();
        tls.auto_cert_dir = dir.join("certs");
        tls
    });
    cfg.gateway_identity_issuer = issuer.map(str::to_string);
    cfg
}

async fn started(cfg: GossipConfig) -> Arc<GossipAgent> {
    let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
    let a = Arc::new(GossipAgent::new(id, cfg));
    a.start().await.unwrap();
    a
}

/// Issue `name`'s client certificate from the node's CA, publish it, and return its signing key.
fn issue_and_publish(a: &GossipAgent, dir: &Path, name: &str, out: &str) -> ed25519_dalek::SigningKey {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    let (cert, key) = crate::issue_client_cert(&dir.join("certs"), "fleet", name, &dir.join(out)).unwrap();
    let der = rustls::pki_types::CertificateDer::from_pem_file(&cert).unwrap();
    a.publish_client_cert(der.as_ref()).expect("published");
    let der = rustls::pki_types::PrivatePkcs8KeyDer::from_pem_file(&key).unwrap();
    ed25519_dalek::SigningKey::from_pkcs8_der(der.secret_pkcs8_der()).unwrap()
}

fn request_from(sender: &NodeId, kind: &str, framed: Bytes) -> super::rpc::RpcRequest {
    let mut buf = BytesMut::with_capacity(8 + framed.len());
    buf.put_u64_le(42);
    buf.put(framed);
    super::rpc::RpcRequest::from(crate::signal::Signal {
        kind: Arc::from(kind),
        scope: crate::signal::SignalScope::Individual(sender.clone()),
        payload: buf.freeze(),
        sender: sender.clone(),
        nonce: 7, process: 0, named: 0, straight: true
    })
}

fn tool_payload(arguments: &serde_json::Value) -> Bytes {
    Bytes::from(serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": TOOL, "arguments": arguments}}).to_string())
}

/// A tools/call request to `a` itself, framed as its gateway would, carrying `signed`.
fn signed_request(a: &GossipAgent, kind: &str, arguments: &serde_json::Value, signed: &(ClientSignature, ClientNonce)) -> super::rpc::RpcRequest {
    let resource = format!("tool:{TOOL}@{}", a.node_id());
    let framed = gateway_caller::frame_with_client_signature_at(
        &a.task_ctx, a.node_id(), kind, PRINCIPAL, &[], tool_payload(arguments), None, Some(&resource), Some(signed),
        a.task_ctx.hlc.decision_now_ms(),
    )
    .unwrap();
    request_from(a.node_id(), kind, framed)
}

fn sign(signer: &ClientSigner, arguments: &serde_json::Value) -> (ClientSignature, ClientNonce) {
    let (op, res, d) = door_binding_mcp(TOOL, arguments).expect("safe arguments");
    signer.sign(&op, &res, &d)
}

/// The fleet a vector file is signed for.
fn vector_fleet(v: &serde_json::Value) -> sig::FleetId {
    v["fleet_id_hex"].as_str().unwrap().parse().unwrap()
}

/// **The cross-language vector** (`tests/fixtures/cs/vector.json`): the payload rebuilt from its inputs, the
/// arguments' canonical digest, and the deterministic Ed25519 signature under the seed's key. jest and pytest check
/// the same file.
#[test]
fn the_client_signature_vector_is_the_same_in_every_language() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/cs/vector.json")).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let seed: [u8; 32] = (0..32).map(|i| u8::from_str_radix(&v["seed_hex"].as_str().unwrap()[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let (key, fleet) = (ed25519_dalek::SigningKey::from_bytes(&seed), vector_fleet(&v));
    let signed = |payload: &[u8]| sig::sign(&sig::domain::CALL_CLIENT, fleet, &sig::SecretKey::ed25519(&key), payload).unwrap().to_base64();
    assert_eq!(serde_json::to_string(&v["arguments"]).unwrap(), v["arguments_canonical"].as_str().unwrap());
    let (op, res, d) = door_binding_mcp("weather.forecast", &v["arguments"]).unwrap();
    assert_eq!((op.as_str(), hex(&d)), (v["operation"].as_str().unwrap(), v["arguments_digest_hex"].as_str().unwrap().to_string()));
    assert_eq!(res, "tool:weather.forecast");
    let instance = u64::from_str_radix(v["instance_hex"].as_str().unwrap(), 16).unwrap();
    let msg = client_signature_payload(
        v["principal"].as_str().unwrap(), &op, v["resource"].as_str().unwrap(), &d,
        v["issued_at_ms"].as_u64().unwrap(), instance, v["counter"].as_u64().unwrap(),
    );
    assert_eq!(hex(&msg), v["payload_hex"].as_str().unwrap());
    assert_eq!(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key.verifying_key().to_bytes()), v["verifying_key_b64"].as_str().unwrap());
    assert_eq!(signed(&msg), v["signature"].as_str().unwrap());
    let signer = ClientSigner::with_instance(key.clone(), v["principal"].as_str().unwrap(), fleet, instance);
    let (cs, _) = (0..=v["counter"].as_u64().unwrap()).map(|_| signer.sign_at(&op, &res, &d, v["issued_at_ms"].as_u64().unwrap())).last().unwrap();
    assert_eq!(serde_json::to_value(cs).unwrap(), v["meta"]["cs"], "what the signer sends, the fleet's id with it");
    let meta: (ClientSignature, ClientNonce) = (serde_json::from_value(v["meta"]["cs"].clone()).unwrap(), serde_json::from_value(v["meta"]["cn"].clone()).unwrap());
    assert_eq!(meta.1.instance(), Some(instance));
    // A name holding `@` is bound whole (#745's confirm round): `weather@v2` signs as itself, not as `weather`.
    let c = &v["at_case"];
    let (op2, res2, d2) = door_binding_mcp(c["name"].as_str().unwrap(), &c["arguments"]).unwrap();
    assert_eq!((res2.as_str(), hex(&d2)), (c["resource"].as_str().unwrap(), c["arguments_digest_hex"].as_str().unwrap().to_string()));
    let msg2 = client_signature_payload(v["principal"].as_str().unwrap(), &op2, &res2, &d2, v["issued_at_ms"].as_u64().unwrap(), instance, v["counter"].as_u64().unwrap());
    assert_eq!(hex(&msg2), c["payload_hex"].as_str().unwrap(), "AT: the message cut the name at its `@`");
    assert_eq!(signed(&msg2), c["signature"].as_str().unwrap());
}

/// **The arguments' canonical form is the same in every language** (#742's review, finding 1): RFC 8785 — exponent-form
/// floats (`0.00001`, `1e16`, `1e21`, `1e-7`), the largest double, non-ASCII text and control characters, and keys
/// sorted by UTF-16 code units at every depth. jest and pytest check the same cases. Seen failing first with the digest
/// over `serde_json`'s own encoding: `{"huge":1e21}` digested `{"huge":1e21}`, not `{"huge":1e+21}`.
#[test]
fn the_canonical_arguments_are_the_same_in_every_language() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/cs/vector.json")).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let cases = v["canonical_cases"].as_array().unwrap();
    assert!(cases.len() >= 7);
    for c in cases {
        let args = &c["arguments"];
        assert_eq!(super::client_sig::canonical_json(args), c["canonical"].as_str().unwrap(), "canonical form of {args}");
        assert_eq!(hex(&super::client_sig::client_arguments_digest(args)), c["digest_hex"].as_str().unwrap(), "DIVERGED: the digest of {args}");
    }
}

/// **A client-signed call verifies at the provider and names its key**; a call signed by a key with no certificate
/// on record, by a superseded key, over other arguments, or for a kind whose call the provider cannot read, is refused
/// by name. Seen failing first, each with its check planted out in `client_sig::check` (the standing, the signature,
/// the binding): the forged, superseded and tampered calls verified.
#[tokio::test]
async fn the_provider_checks_the_client_signature_binding_signature_and_key_standing() {
    let dir = fresh("checks");
    let a = started(config(&dir, alloc_port(), Some("fleet"))).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let kind = crate::signal::signal_kind::MCP_INVOKE;

    let signer = ClientSigner::new(k1.clone(), PRINCIPAL, a.fleet_id().unwrap());
    let ok = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, kind, &args, &sign(&signer, &args)));
    let ok_key = ok.as_ref().ok().and_then(|c| c.as_ref()).and_then(|c| c.client_signed.as_ref()).map(|s| s.key);

    let rogue = ClientSigner::new(ed25519_dalek::SigningKey::from_bytes(&[77u8; 32]), PRINCIPAL, a.fleet_id().unwrap());
    let foreign = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, kind, &args, &sign(&rogue, &args)));

    let other = serde_json::json!({"city": "Brest", "days": 3});
    let tampered = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, kind, &other, &sign(&signer, &args)));

    let unbound = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, "some.other.kind", &args, &sign(&signer, &args)));

    tokio::time::sleep(Duration::from_millis(5)).await;
    let _k2 = issue_and_publish(&a, &dir, "forecaster", "k2");
    let superseded = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, kind, &args, &sign(&signer, &args)));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(ok_key, Some(k1.verifying_key().to_bytes()), "a signed call verified, naming its key: {ok:?}");
    assert_eq!(foreign.err(), Some(CallerError::ClientSignature("client_key_unknown")), "FORGED: a key with no certificate on record");
    assert_eq!(tampered.err(), Some(CallerError::ClientSignature("client_signature_invalid")), "TAMPERED: a signature over other arguments");
    assert_eq!(unbound.err(), Some(CallerError::ClientSignature("client_signature_unbound")), "UNBOUND: a kind the provider cannot read");
    assert_eq!(superseded.err(), Some(CallerError::ClientSignature("client_key_superseded")), "SUPERSEDED: an older key after a newer certificate");
}

/// **A replayed `cn` is dropped, a reordered honest pair is admitted, and two processes under one certificate do not
/// collide.** Counter 1 then counter 0 from one process both verify (a gateway may deliver them out of order); counter
/// 1 again is a replay, dropped without an answer. A second process — another instance id — sends the same issue time
/// and counter and is admitted. Seen failing first: with the window planted to key on `(t, c)` across instances, the
/// second process's call was refused as a replay.
#[tokio::test]
async fn a_replayed_cn_is_dropped_and_reordered_and_concurrent_honest_calls_are_admitted() {
    let dir = fresh("replay");
    let a = started(config(&dir, alloc_port(), Some("fleet"))).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let kind = crate::signal::signal_kind::MCP_INVOKE;
    let (op, res, d) = door_binding_mcp(TOOL, &args).unwrap();
    let t = mycelium_core::sim_seam::wall_now_ms();
    let p1 = ClientSigner::with_instance(k1.clone(), PRINCIPAL, a.fleet_id().unwrap(), 0x1111);
    let first = p1.sign_at(&op, &res, &d, t);
    let second = p1.sign_at(&op, &res, &d, t);
    let verify = |s: &(ClientSignature, ClientNonce)| gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, kind, &args, s));
    let later_first = verify(&second);
    let earlier_second = verify(&first);
    let again = verify(&second);
    let p2 = ClientSigner::with_instance(k1, PRINCIPAL, a.fleet_id().unwrap(), 0x2222);
    let other_process = verify(&p2.sign_at(&op, &res, &d, t));
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(later_first.is_ok() && earlier_second.is_ok(), "a reordered honest pair is admitted: {later_first:?} {earlier_second:?}");
    assert_eq!(again.as_ref().err(), Some(&CallerError::ClientReplayed), "REPLAYED: the same cn was admitted twice");
    assert!(again.unwrap_err().unanswered(), "a replay is dropped without an answer");
    assert!(other_process.is_ok(), "COLLIDED: a second process under one certificate was refused: {other_process:?}");
}

/// **The `/mcp` door:** a client-signed `tools/call` runs, and the tool sees the verified signature; an unsigned call
/// from the same principal, whose certificate is on record, is refused `client_signature_required` before dispatch and
/// counted as refused (`gateway_actions_unsigned_refused`; identity-and-lifecycle §9 O3), while the window's counters
/// (`gateway_actions_unsigned`, `provider_actions_unsigned`) stay at zero; an unsigned call from a principal with no
/// certificate on record still runs; and a signed call at a gateway with no `gateway_identity_issuer` is refused by name
/// before dispatch. Seen failing first: with the door's issuer check planted out, the signed call at the issuer-less
/// gateway was dispatched; before O3, the unsigned call ran and was counted only. Needs `compliance`: a named token
/// table refuses the start without it.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn the_mcp_door_carries_a_client_signature_refuses_an_unsigned_one_and_needs_an_issuer() {
    use axum::http::header::AUTHORIZATION;
    let dir = fresh("door");
    let (port, http_port) = (alloc_port(), alloc_port());
    let mut cfg = config(&dir, port, Some("fleet"));
    cfg.http_port = Some(http_port);
    cfg.gateway_named_tokens = vec![
        GatewayNamedToken::new("forecaster", "fc-secret", vec!["mcp:invoke".into()]),
        // No certificate on record: unchanged by O3.
        GatewayNamedToken::new("auditor", "au-secret", vec!["mcp:invoke".into()]),
    ];
    let a = started(cfg).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let ran = Arc::new(AtomicUsize::new(0));
    let saw_signed = Arc::new(parking_lot::Mutex::new(Vec::<bool>::new()));
    let (r, s) = (Arc::clone(&ran), Arc::clone(&saw_signed));
    let _tool = a.mcp().register_mcp_tool_with_call(TOOL, serde_json::json!({"type": "object"}), move |call, _args| {
        let (r, s) = (Arc::clone(&r), Arc::clone(&s));
        async move {
            r.fetch_add(1, Ordering::SeqCst);
            let signed = matches!(&call.principal, crate::RequestPrincipal::Client(c) if c.client_signed.is_some());
            s.lock().push(signed);
            Ok(serde_json::json!("sunny"))
        }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let args = serde_json::json!({"city": "Lyon", "days": 3});
    let signer = ClientSigner::new(k1, PRINCIPAL, a.fleet_id().unwrap());
    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{http_port}/mcp");
    let call_as = |bearer: &'static str, meta: Option<serde_json::Value>| {
        let mut params = serde_json::json!({"name": TOOL, "arguments": args});
        if let Some(m) = meta {
            params["_meta"] = m;
        }
        client.post(&url).header(AUTHORIZATION, format!("Bearer {bearer}"))
            .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params})).send()
    };
    let call = |meta: Option<serde_json::Value>| call_as("fc-secret", meta);
    let signed: serde_json::Value = call(Some(ClientSigner::meta(&sign(&signer, &args)))).await.unwrap().json().await.unwrap();
    let unsigned: serde_json::Value = call(None).await.unwrap().json().await.unwrap();
    let keyless: serde_json::Value = call_as("au-secret", None).await.unwrap().json().await.unwrap();
    let counted = a.task_ctx.unsigned_actions.tools_call.load(Ordering::Relaxed);
    let stats: serde_json::Value = client.get(format!("http://127.0.0.1:{http_port}/stats")).header(AUTHORIZATION, "Bearer fc-secret")
        .send().await.unwrap().json().await.unwrap_or_default();
    a.shutdown().await;

    // A second gateway, the same tool and principal, no issuer.
    let dir2 = fresh("door-no-issuer");
    let (port2, http2) = (alloc_port(), alloc_port());
    let mut cfg2 = config(&dir2, port2, None);
    cfg2.http_port = Some(http2);
    cfg2.gateway_named_tokens = vec![GatewayNamedToken::new("forecaster", "fc-secret", vec!["mcp:invoke".into()])];
    let b = started(cfg2).await;
    let ran_b = Arc::new(AtomicUsize::new(0));
    let rb = Arc::clone(&ran_b);
    let _tool_b = b.mcp().register_mcp_tool(TOOL, serde_json::json!({"type": "object"}), move |_| {
        let rb = Arc::clone(&rb);
        async move {
            rb.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!("sunny"))
        }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let refused: serde_json::Value = client.post(format!("http://127.0.0.1:{http2}/mcp")).header(AUTHORIZATION, "Bearer fc-secret")
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": TOOL, "arguments": args, "_meta": ClientSigner::meta(&sign(&signer, &args))}}))
        .send().await.unwrap().json().await.unwrap();
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);

    assert!(signed.get("result").is_some(), "the signed call ran: {signed}");
    assert_eq!(unsigned["error"]["data"]["reason"], "client_signature_required", "SERVED: the unsigned call from a certificate holder: {unsigned}");
    assert!(keyless.get("result").is_some(), "an unsigned call from a principal with no certificate on record runs: {keyless}");
    assert_eq!(*saw_signed.lock(), vec![true, false], "the tool saw the signed call's verified signature, and the key-less call's none; the refused call never reached it");
    assert_eq!(counted, 1, "UNCOUNTED: the refused unsigned call from a certificate holder was not counted");
    assert_eq!(stats["gateway_actions_unsigned_refused"]["tools/call"], 1, "the refusal is on /stats: {stats}");
    assert_eq!(stats["gateway_actions_unsigned"]["tools/call"], 0, "the window's counter stays at zero: {stats}");
    assert_eq!(stats["provider_actions_unsigned"], 0, "and nothing reached the provider: {stats}");
    assert_eq!(stats["provider_actions_unsigned_refused"], 0, "{stats}");
    assert_eq!(refused["error"]["data"]["reason"], "gateway_identity_issuer_unset", "DISPATCHED: a signed call at an issuer-less gateway: {refused}");
    assert_eq!(ran_b.load(Ordering::SeqCst), 0, "nothing ran at the issuer-less gateway");
    assert_eq!(ran.load(Ordering::SeqCst), 2, "the signed call and the key-less one ran");
}

/// **The 1,025th instance of a key is refused with an answer, not dropped as a replay, and an instance's floor refuses
/// what lies at or below it** (#742's review, finding 2). A per-invocation signer (a CLI, a cron job) draws an instance
/// per call; past 1 024 inside the window the provider answers `client_instances_exhausted` — not unanswered, so the
/// caller is told — and counts it. Past 65 536 entries one instance's oldest is evicted and becomes its floor. Seen
/// failing first with the cap mapped to `ClientReplayed`: the 1,025th was dropped without an answer.
#[tokio::test]
async fn the_instance_cap_is_answered_and_the_eviction_floor_refuses_at_or_below_it() {
    use super::client_sig::{ClientReplay, ClientReplayWindows, ClientSigned, CLIENT_INSTANCES_PER_KEY, CLIENT_WINDOW_PER_INSTANCE};
    let w = ClientReplayWindows::default();
    let key = [9u8; 32];
    let s = |instance: u64, t: u64, counter: u64| ClientSigned { key, issued_at_ms: t, instance, counter };
    for c in 0..=CLIENT_WINDOW_PER_INSTANCE as u64 {
        assert_eq!(w.admit("p", &s(1, 1_000, c), Some(key), 0), Ok(()));
    }
    assert_eq!(w.admit("p", &s(1, 1_000, 0), Some(key), 0), Err(ClientReplay::Replayed), "the evicted oldest is the floor");
    assert_eq!(w.admit("p", &s(1, 999, 70_000), Some(key), 0), Err(ClientReplay::Replayed), "below the floor");
    assert_eq!(w.admit("p", &s(1, 1_001, 0), Some(key), 0), Ok(()), "above the floor");

    let dir = fresh("cap");
    let a = started(config(&dir, alloc_port(), Some("fleet"))).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let kb = k1.verifying_key().to_bytes();
    let now = a.task_ctx.hlc.decision_now_ms();
    for i in 0..CLIENT_INSTANCES_PER_KEY as u64 {
        a.task_ctx.client_replay.admit(PRINCIPAL, &ClientSigned { key: kb, issued_at_ms: now, instance: 10_000 + i, counter: 0 }, Some(kb), 0).unwrap();
    }
    let args = serde_json::json!({"city": "Lyon"});
    let one_more = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, crate::signal::signal_kind::MCP_INVOKE, &args, &sign(&ClientSigner::with_instance(k1, PRINCIPAL, a.fleet_id().unwrap(), 1), &args)));
    let refused = a.task_ctx.client_replay.instances_refused.load(std::sync::atomic::Ordering::Relaxed);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let err = one_more.unwrap_err();
    assert_eq!(err, CallerError::ClientSignature("client_instances_exhausted"), "DROPPED: the 1,025th instance was answered as a replay");
    assert!(!err.unanswered(), "the cap is answered");
    assert_eq!(refused, 1);
}

/// **A key's instances make room as their calls grow old, also while a leap of the clock is not believed**, and one from before the leap is still known.
/// Seen failing with them pruned by the time that is believed alone: `client_instances_exhausted` for the rest of two hours.
#[test]
fn a_keys_instances_make_room_while_a_leap_is_not_believed() {
    use super::client_sig::{ClientReplay, ClientReplayWindows, ClientSigned, CLIENT_INSTANCES_PER_KEY};
    const MIN: u64 = 60_000;
    for (clock, from) in mycelium_core::decision_clock::after_a_silent_day_and_after_a_leap() {
        let (w, key) = (ClientReplayWindows::default(), [9u8; 32]);
        let day_before = from - 24 * 60 * MIN;
        let old = ClientSigned { key, issued_at_ms: day_before, instance: 1, counter: 0 };
        assert_eq!(w.admit("p", &old, Some(key), day_before - 10 * MIN), Ok(()));
        for step in 0..11u64 {
            let now = clock.at(from + step * 11 * MIN);
            for i in 0..CLIENT_INSTANCES_PER_KEY as u64 / 2 {
                let signed = ClientSigned { key, issued_at_ms: now.wall_ms, instance: 2 + step * 10_000 + i, counter: 0 };
                assert_eq!(w.admit("p", &signed, Some(key), now.back(10 * MIN)), Ok(()), "{step}-{i}");
            }
            assert_eq!(w.admit("p", &old, Some(key), now.back(10 * MIN)), Err(ClientReplay::Replayed));
        }
    }
}

/// **A superseded key's windows go when its successor signs** (#742's review, item 7): a principal holds only its
/// current key's windows (and a racing predecessor's), so `by_principal` is bounded by the principals, not by every key
/// they ever held. Seen failing first: both keys' windows stayed.
#[test]
fn a_principals_superseded_key_windows_are_dropped_when_its_successor_signs() {
    use super::client_sig::{ClientReplayWindows, ClientSigned};
    let w = ClientReplayWindows::default();
    let (k1, k2) = ([1u8; 32], [2u8; 32]);
    w.admit("p", &ClientSigned { key: k1, issued_at_ms: 10, instance: 1, counter: 0 }, Some(k1), 0).unwrap();
    // K2 is current; a call K1 signed earlier still lands — both kept while they race.
    w.admit("p", &ClientSigned { key: k1, issued_at_ms: 11, instance: 1, counter: 1 }, Some(k2), 0).unwrap();
    w.admit("p", &ClientSigned { key: k2, issued_at_ms: 12, instance: 2, counter: 0 }, Some(k2), 0).unwrap();
    assert_eq!(w.keys_held("p"), 1, "GROWN: the superseded key's windows were kept");
}

/// **An unsigned call for a certificate holder is refused where it runs** (identity-and-lifecycle §9 O3; counted since
/// #742's review, item 4): a gateway that strips `cs`, or one that predates the door's refusal, cannot get the call run.
/// Both kinds that carry a client signature (`mcp.invoke`, `skill.invoke`) are refused `client_signature_required`, with
/// an answer, and counted as refused; an unsigned call for a principal with no certificate on record, a signed call, and
/// an unsigned request of another kind are admitted. Seen failing first: before O3 both unsigned calls were admitted.
#[tokio::test]
async fn an_unsigned_call_for_a_certificate_holder_is_refused_at_the_provider() {
    let dir = fresh("unsigned-provider");
    let a = started(config(&dir, alloc_port(), Some("fleet"))).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let args = serde_json::json!({"city": "Lyon"});
    let unsigned = |principal: &str, kind: &str| {
        let framed = gateway_caller::frame_with_context_at(&a.task_ctx, a.node_id(), kind, principal, &[], tool_payload(&args), None, None, a.task_ctx.hlc.decision_now_ms()).unwrap();
        gateway_caller::verify_received(&a.task_ctx, &request_from(a.node_id(), kind, framed))
    };
    let tool = unsigned(PRINCIPAL, crate::signal::signal_kind::MCP_INVOKE);
    let skill = unsigned(PRINCIPAL, "skill.invoke");
    let keyless = unsigned("token:fleet/auditor", crate::signal::signal_kind::MCP_INVOKE);
    let other_kind = unsigned(PRINCIPAL, "some.other.kind");
    let signed = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, crate::signal::signal_kind::MCP_INVOKE, &args, &sign(&ClientSigner::new(k1, PRINCIPAL, a.fleet_id().unwrap()), &args)));
    let counted = a.task_ctx.unsigned_actions.at_provider.load(std::sync::atomic::Ordering::Relaxed);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    for (what, got) in [("mcp.invoke", &tool), ("skill.invoke", &skill)] {
        let err = got.as_ref().err();
        assert_eq!(err, Some(&CallerError::ClientSignature("client_signature_required")), "SERVED at the provider: an unsigned {what}: {got:?}");
        assert!(!err.unwrap().unanswered(), "the refusal is answered, not dropped");
    }
    assert!(keyless.is_ok(), "a principal with no certificate on record is unchanged: {keyless:?}");
    assert!(other_kind.is_ok(), "a kind that carries no client signature is unchanged: {other_kind:?}");
    assert!(signed.is_ok(), "the signed call is admitted: {signed:?}");
    assert_eq!(counted, 2, "UNCOUNTED: the provider's refusals");
}

/// **The LLM doors refuse a client signature rather than drop it** (#742's review, item 4): `/gateway/llm/call` answers
/// `400 client_signature_unbound`, `/gateway/llm/stream` its error event. Seen failing first: the call went on to
/// resolve a provider (`404 no_provider`) with the signature dropped.
#[cfg(feature = "llm")]
#[tokio::test]
async fn the_llm_doors_refuse_a_client_signature_rather_than_drop_it() {
    let dir = fresh("llm");
    let (port, http_port) = (alloc_port(), alloc_port());
    let mut cfg = config(&dir, port, Some("fleet"));
    cfg.http_port = Some(http_port);
    let a = started(cfg).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    let signed = ClientSigner::meta(&ClientSigner::new(ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]), PRINCIPAL, a.fleet_id().unwrap()).sign("x", "y", &[0u8; 32]));
    let body = serde_json::json!({"ns": "demo", "name": "hello", "input": "hi", "_meta": signed});
    let client = reqwest::Client::new();
    let call = client.post(format!("http://127.0.0.1:{http_port}/gateway/llm/call")).json(&body).send().await.unwrap();
    let call_status = call.status().as_u16();
    let call_body: serde_json::Value = call.json().await.unwrap_or_default();
    let stream = client.post(format!("http://127.0.0.1:{http_port}/gateway/llm/stream")).json(&body).send().await.unwrap().text().await.unwrap();
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((call_status, call_body["reason"].as_str()), (400, Some("client_signature_unbound")), "DROPPED at /llm/call: {call_body}");
    assert!(stream.contains("client_signature_unbound"), "DROPPED at /llm/stream: {stream}");
}

/// **Both `/a2a` doors carry a client signature, and the skill sees it verified** (#742's review, finding 5):
/// `tasks/send` and `tasks/sendSubscribe` signed over `("skill.invoke", "skill:depot/dispatch", {"text": …})` reach the
/// skill with the signature verified at its receive boundary (the `skill.invoke` binding); at a gateway without an
/// issuer the stream answers a failed task naming it. Seen failing first with `None` planted at each door's dispatch: the
/// skill saw no signature on either path. **A signature over other text is refused at both doors by the gateway's own
/// check** (I1's PR 4), before the preflight — so it never reaches the skill; seen failing first with the doors' check
/// removed (the skill received both tampered calls). **An unsigned send and an unsigned stream from the certificate
/// holder are refused `client_signature_required` at both doors** (identity-and-lifecycle §9 O3), never reaching the
/// skill, and counted as refused; seen failing first before O3: both ran.
#[cfg(all(feature = "compliance", feature = "a2a"))]
#[tokio::test]
async fn both_a2a_doors_carry_a_client_signature_and_the_skill_sees_it() {
    use crate::capability::Capability;
    let a2a_node = |dir: &Path, issuer: Option<&str>| {
        let (port, http_port) = (alloc_port(), alloc_port());
        let mut cfg = config(dir, port, issuer);
        cfg.http_port = Some(http_port);
        cfg.gateway_named_tokens = vec![GatewayNamedToken::new("forecaster", "fc-secret", vec!["kv:read".into()])];
        let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg).with_a2a());
        (a, http_port)
    };
    let serve = |a: &Arc<GossipAgent>, seen: Arc<parking_lot::Mutex<Vec<bool>>>| {
        let (a, seen) = (Arc::clone(a), seen);
        let mut rx = a.service().rpc_rx("skill.invoke");
        tokio::spawn(async move {
            while let Some(req) = rx.recv().await {
                let signed = a.gateway_caller(&req).ok().flatten().is_some_and(|c| c.client_signed.is_some());
                seen.lock().push(signed);
                a.service().rpc_respond(&req, b"dispatched".to_vec());
            }
        });
    };
    let until_advertised = |a: &Arc<GossipAgent>| {
        let a = Arc::clone(a);
        async move { super::capability_ops::until_advertised(&a.task_ctx, "depot", "dispatch").await }
    };
    let client = reqwest::Client::new();
    let post = |http_port: u16, method: &'static str, params: serde_json::Value| {
        client.post(format!("http://127.0.0.1:{http_port}/a2a")).bearer_auth("fc-secret")
            .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).send()
    };
    let params = |id: &str, meta: serde_json::Value| serde_json::json!({
        "id": id, "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}, "_meta": meta,
    });

    let dir = fresh("a2a");
    let (a, http_port) = a2a_node(&dir, Some("fleet"));
    a.start().await.unwrap();
    let _cap = a.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
    let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
    serve(&a, Arc::clone(&seen));
    until_advertised(&a).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let signer = ClientSigner::new(k1, PRINCIPAL, a.fleet_id().unwrap());
    let meta = || {
        let (op, res, d) = super::client_sig::door_binding_a2a("depot/dispatch", "go");
        ClientSigner::meta(&signer.sign(&op, &res, &d))
    };
    let sent: serde_json::Value = post(http_port, "tasks/send", params("t-send", meta())).await.unwrap().json().await.unwrap();
    let streamed = post(http_port, "tasks/sendSubscribe", params("t-stream", meta())).await.unwrap().text().await.unwrap();
    let tampered_meta = || {
        let (op, res, d) = super::client_sig::door_binding_a2a("depot/dispatch", "stop");
        ClientSigner::meta(&signer.sign(&op, &res, &d))
    };
    let tampered_send: serde_json::Value = post(http_port, "tasks/send", params("t-tampered", tampered_meta())).await.unwrap().json().await.unwrap();
    let tampered_stream = post(http_port, "tasks/sendSubscribe", params("t-tampered-s", tampered_meta())).await.unwrap().text().await.unwrap();
    // Identity-and-lifecycle §9 O3: the certificate holder's unsigned send and stream, refused at both doors.
    let unsigned_send: serde_json::Value = post(http_port, "tasks/send", params("t-unsigned", serde_json::json!({}))).await.unwrap().json().await.unwrap();
    let unsigned_stream = post(http_port, "tasks/sendSubscribe", params("t-unsigned-s", serde_json::json!({}))).await.unwrap().text().await.unwrap();
    let refused_unsigned = a.task_ctx.unsigned_actions.skill_invoke.load(std::sync::atomic::Ordering::Relaxed);
    // The door's own refusal, not the provider's: nothing reached the provider's receive boundary (#1063's review, S3).
    let refused_at_provider = a.task_ctx.unsigned_actions.at_provider.load(std::sync::atomic::Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.shutdown().await;

    let dir2 = fresh("a2a-no-issuer");
    let (b, http2) = a2a_node(&dir2, None);
    b.start().await.unwrap();
    let _cap_b = b.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
    let seen_b = Arc::new(parking_lot::Mutex::new(Vec::new()));
    serve(&b, Arc::clone(&seen_b));
    until_advertised(&b).await;
    let refused = post(http2, "tasks/sendSubscribe", params("t-refused", meta())).await.unwrap().text().await.unwrap();
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&dir2);

    assert_eq!(sent["result"]["status"]["state"], "completed", "{sent}");
    assert!(streamed.contains("completed"), "{streamed}");
    assert_eq!(*seen.lock(), vec![true, true], "UNSIGNED or REACHED: the skill did not see the signature on both doors, or a tampered call reached it");
    assert_eq!(tampered_send["error"]["data"]["reason"], "client_signature_invalid", "{tampered_send}");
    assert!(tampered_stream.contains("failed") && tampered_stream.contains("client_signature_invalid"), "{tampered_stream}");
    assert_eq!(unsigned_send["error"]["data"]["reason"], "client_signature_required", "SERVED: an unsigned send from a certificate holder: {unsigned_send}");
    assert!(unsigned_stream.contains("failed") && unsigned_stream.contains("client_signature_required"), "SERVED: an unsigned stream: {unsigned_stream}");
    assert_eq!(refused_unsigned, 2, "UNCOUNTED: the two refused unsigned calls");
    assert_eq!(refused_at_provider, 0, "PASSED THE DOOR: an unsigned A2A call reached the provider, which refused it in the door's place");
    assert!(refused.contains("failed") && refused.contains("gateway_identity_issuer"), "the stream's refusal: {refused}");
    assert!(seen_b.lock().is_empty(), "nothing ran at the issuer-less gateway");
}

/// **An integer outside ±(2^53 − 1) is refused at the signer and at the provider** (#742's confirm round, finding 1).
/// RFC 8785 writes `9007199254740993` as `9007199254740992`, so the digest cannot tell them apart while the tool
/// receives the exact integer. Every signer refuses such arguments, and the provider refuses a call carrying them by
/// name, `client_signature_unsafe_integer` — the vector's integer cases, as jest and pytest check them. Seen failing
/// first with the check planted out: the provider verified a signature over `{"id":9007199254740992}` for a call whose
/// tool received `9007199254740993`.
#[tokio::test]
async fn an_integer_beyond_2_53_is_refused_at_the_signer_and_at_the_provider() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/cs/vector.json")).unwrap();
    for text in v["unsafe_integer_cases"].as_array().unwrap() {
        let args: serde_json::Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        assert_eq!(door_binding_mcp(TOOL, &args).err(), Some(super::client_sig::UnsafeInteger), "SIGNED: {text}");
    }
    for text in v["safe_integer_cases"].as_array().unwrap() {
        let args: serde_json::Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        assert!(door_binding_mcp(TOOL, &args).is_ok(), "refused a safe case: {text}");
    }

    let dir = fresh("unsafe-int");
    let a = started(config(&dir, alloc_port(), Some("fleet"))).await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    // A relay's swap: signed over the neighbour (they digest alike), sent with the exact large id.
    let sent: serde_json::Value = serde_json::from_str(r#"{"id":9007199254740993}"#).unwrap();
    let neighbour: serde_json::Value = serde_json::from_str(r#"{"id":9007199254740992}"#).unwrap();
    assert_eq!(super::client_sig::client_arguments_digest(&sent), super::client_sig::client_arguments_digest(&neighbour), "the two digest alike");
    let signer = ClientSigner::new(k1, PRINCIPAL, a.fleet_id().unwrap());
    let signed = signer.sign("tools/call", &format!("tool:{TOOL}"), &super::client_sig::client_arguments_digest(&neighbour));
    let verified = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, crate::signal::signal_kind::MCP_INVOKE, &sent, &signed));
    let at_signer = signer.sign_tools_call(TOOL, &sent);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(verified.err(), Some(CallerError::ClientSignature("client_signature_unsafe_integer")), "SWAPPED: a large id bound inexactly verified");
    assert!(at_signer.is_err(), "the signer refuses it");
}

#[cfg(feature = "compliance")]
/// A node with one tool named `name`, no evaluator, a gateway with the forecaster's token, and the forecaster's client
/// key published: what the door tests below call through `/mcp`.
async fn door_node(tag: &str, name: &'static str, tls: bool) -> (Arc<GossipAgent>, u16, Option<ed25519_dalek::SigningKey>, Arc<AtomicUsize>, PathBuf) {
    let dir = fresh(tag);
    let (port, http_port) = (alloc_port(), alloc_port());
    let mut cfg = config(&dir, port, Some("fleet"));
    if !tls {
        cfg.tls = None;
    }
    cfg.http_port = Some(http_port);
    cfg.gateway_named_tokens = vec![GatewayNamedToken::new("forecaster", "fc-secret", vec!["mcp:invoke".into()])];
    let a = started(cfg).await;
    let key = tls.then(|| issue_and_publish(&a, &dir, "forecaster", "k1"));
    let ran = Arc::new(AtomicUsize::new(0));
    let r = Arc::clone(&ran);
    let tool = a.mcp().register_mcp_tool(name, serde_json::json!({"type": "object"}), move |_| {
        let r = Arc::clone(&r);
        async move {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(serde_json::json!("sunny"))
        }
    });
    std::mem::forget(tool);
    tokio::time::sleep(Duration::from_millis(150)).await;
    (a, http_port, key, ran, dir)
}

#[cfg(feature = "compliance")]
async fn mcp_post(http_port: u16, name: &str, args: &serde_json::Value, meta: serde_json::Value) -> serde_json::Value {
    reqwest::Client::new().post(format!("http://127.0.0.1:{http_port}/mcp")).bearer_auth("fc-secret")
        .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args, "_meta": meta}}))
        .send().await.unwrap().json().await.unwrap_or_default()
}

/// **A client's signature counts in the fleet it was made for, and as a call's signature.** Two fleets can hold a certificate
/// for one key: a call signed for the first is refused in the second, by name where it says which fleet it is for and as a
/// signature that does not verify where it hides it. So are a signature made as a possession proof, one that names no
/// fleet, and one in the form that states neither. Each at the door, and those a gateway can frame at the provider.
///
/// Seen failing first: the door took the call signed for the other fleet.
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_signature_for_another_fleet_or_made_as_another_record_is_refused_at_the_door_and_at_the_provider() {
    let (a, http_port, key, ran, dir) = door_node("other-fleet", TOOL, true).await;
    let (key, here) = (key.unwrap(), a.fleet_id().unwrap());
    let elsewhere = ClientSigner::new(key.clone(), PRINCIPAL, sig::FleetId::from_bytes([2; 32]).unwrap());
    let signer = ClientSigner::new(key.clone(), PRINCIPAL, here);
    let args = serde_json::json!({"city": "Lyon"});
    let (op, res, d) = door_binding_mcp(TOOL, &args).unwrap();

    let named = sign(&elsewhere, &args);
    let mut hidden = sign(&elsewhere, &args);
    hidden.0.f = here.to_string();
    let mut as_possession = sign(&signer, &args);
    let payload = client_signature_payload(PRINCIPAL, &op, &res, &d, as_possession.1.t, as_possession.1.instance().unwrap(), as_possession.1.c);
    let sk = sig::SecretKey::ed25519(&key);
    as_possession.0.sig = sig::sign(&sig::domain::MANDATE_POSSESSION, here, &sk, &payload).unwrap().to_base64();
    let mut bare = sign(&signer, &args);
    bare.0.sig = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, sig::forge::raw(&sk, &payload));
    let mut no_id = sign(&signer, &args);
    no_id.0.f = here.to_string().to_uppercase();

    let mut got = Vec::new();
    for (what, signed) in [("for another fleet", &named), ("for another fleet, hidden", &hidden), ("as a possession proof", &as_possession), ("no envelope", &bare), ("no fleet's id", &no_id)] {
        let door = mcp_post(http_port, TOOL, &args, ClientSigner::meta(signed)).await;
        let provider = gateway_caller::verify_received(&a.task_ctx, &signed_request(&a, crate::signal::signal_kind::MCP_INVOKE, &args, signed));
        let Err(CallerError::ClientSignature(provider)) = provider else { panic!("{what}: {provider:?}") };
        got.push((what, door["error"]["data"]["reason"].as_str().unwrap_or("RAN").to_string(), provider));
    }
    let mut unnamed = ClientSigner::meta(&sign(&signer, &args));
    unnamed["cs"].as_object_mut().unwrap().remove("f");
    let unnamed = mcp_post(http_port, TOOL, &args, unnamed).await;
    let ran_before = ran.load(Ordering::SeqCst);
    let honest = mcp_post(http_port, TOOL, &args, ClientSigner::meta(&sign(&signer, &args))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    let expected = [
        ("for another fleet", "client_signature_wrong_fleet"),
        ("for another fleet, hidden", "client_signature_invalid"),
        ("as a possession proof", "client_signature_invalid"),
        ("no envelope", "client_signature_malformed"),
        ("no fleet's id", "client_signature_malformed"),
    ];
    assert_eq!(got, expected.map(|(what, code)| (what, code.to_string(), code)));
    assert_eq!(unnamed["error"]["data"]["reason"], "request_malformed", "no field for the fleet: {unnamed}");
    assert!(["§281", "mycelium-py", "1.0"].iter().all(|w| unnamed["error"]["message"].as_str().unwrap().contains(w)), "and says what to do: {unnamed}");
    assert!(unnamed.to_string().contains("missing field `f`"), "{unnamed}");
    assert_eq!(ran_before, 0, "none of them ran");
    assert!(honest.get("result").is_some(), "signed for this fleet, it runs: {honest}");
}

/// **A signer reads who it signs as, and for which fleet, from the file beside its key**, and from no other text.
#[test]
fn a_signer_is_made_from_the_file_the_issuer_wrote() {
    let dir = fresh("client-file");
    crate::mint_ca(&dir.join("ca")).unwrap();
    crate::issue_client_cert(&dir.join("ca"), "fleet", "forecaster", &dir.join("out")).unwrap();
    let file = std::fs::read_to_string(dir.join("out").join(crate::client_file_name("fleet", "forecaster"))).unwrap();
    let key = || ed25519_dalek::SigningKey::from_bytes(&[5u8; 32]);
    let ca = std::fs::read_to_string(dir.join("ca").join("ca-cert.pem")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let ca = rustls::pki_types::CertificateDer::from_pem_slice(ca.as_bytes()).unwrap();
    let signer = ClientSigner::from_client_file(key(), &file).expect("the issuer's file");
    let decision = signer.sign_grant_decision("n", "a", "r", "revoke", None, None);
    assert_eq!((decision.decider.as_str(), decision.f), (PRINCIPAL, crate::fleet_profile(&ca).unwrap().fleet.to_string()));
    for (what, text) in [("not JSON", "hello".to_string()), ("another schema", file.replace("mycelium.client/1", "other/1")), ("no fleet", file.replace("fleet_id", "fleet")), ("no principal", file.replace("\"principal\"", "\"who\"")), ("a person's", file.replace("token:", "consent:")), ("an empty principal", file.replace(PRINCIPAL, "")), ("no issuer", file.replace(PRINCIPAL, "token:/forecaster")), ("a cut id", file.replacen(&decision_fleet_prefix(&file), "", 1))] {
        assert!(ClientSigner::from_client_file(key(), &text).is_err(), "{what} read as a client's file");
    }
}

/// The first eight digits of the id a client's file names.
fn decision_fleet_prefix(file: &str) -> String {
    serde_json::from_str::<serde_json::Value>(file).unwrap()["fleet_id"].as_str().unwrap()[..8].to_string()
}

/// **A tool whose name holds an `@` binds its signature** (#745's review, item 7): the provider reads the tool from the
/// envelope's claim `tool:{name}@{provider}` up to the **last** `@`, so `weather@v2`'s signed call runs. Seen failing
/// first with the claim cut at the first `@` (`client_signature_unbound`).
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_tool_whose_name_holds_an_at_sign_binds_its_signature() {
    const AT: &str = "weather@v2";
    let (a, http_port, key, ran, dir) = door_node("at-sign", AT, true).await;
    let signer = ClientSigner::new(key.unwrap(), PRINCIPAL, a.fleet_id().unwrap());
    let args = serde_json::json!({"city": "Lyon"});
    let (op, res, d) = door_binding_mcp(AT, &args).unwrap();
    let answer = mcp_post(http_port, AT, &args, ClientSigner::meta(&signer.sign(&op, &res, &d))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert!(answer.get("result").is_some(), "UNBOUND: a signed call to a tool named with an @: {answer}");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

/// **The door refuses what the provider would, by name and before its preflight** (I1's PR 4, #745's review, items 2
/// and 11): a signature issued outside the caller envelope's window (`stale` — a skewed clock), arguments holding an
/// integer outside ±(2^53 − 1) (`client_signature_unsafe_integer`), and, at a gateway with no `[tls]` in a `tls` build,
/// any signature (`client_signature_unverifiable` — no CA anchor, so no key is judged, rather than `client_key_unknown`).
/// Each is the gateway's own answer (`-32602`, the reason in `error.data.reason` — the provider's refusal of the same call
/// is `-32022`), and the tool does not run. Seen failing first, one build per plant: the door's freshness check removed
/// and the door's unsafe-integer refusal removed (each answered `-32022` by the provider), the no-identity refusal
/// removed (`client_key_unknown`).
#[cfg(feature = "compliance")]
#[tokio::test]
async fn the_door_refuses_a_stale_an_unsafe_and_an_unverifiable_signature_by_name() {
    let (a, http_port, key, ran, dir) = door_node("door-refusals", TOOL, true).await;
    let signer = ClientSigner::new(key.unwrap(), PRINCIPAL, a.fleet_id().unwrap());
    let args = serde_json::json!({"city": "Lyon"});
    let (op, res, d) = door_binding_mcp(TOOL, &args).unwrap();
    let old = mycelium_core::sim_seam::wall_now_ms() - gateway_caller::CALLER_CONTEXT_MAX_AGE_MS - a.task_ctx.config.max_clock_drift_ms - 60_000;
    let stale = mcp_post(http_port, TOOL, &args, ClientSigner::meta(&signer.sign_at(&op, &res, &d, old))).await;
    let big = serde_json::json!({"id": 1u64 << 60});
    let (op2, res2, _) = door_binding_mcp(TOOL, &serde_json::json!({})).unwrap();
    let unsafe_int = mcp_post(http_port, TOOL, &big, ClientSigner::meta(&signer.sign(&op2, &res2, &[0u8; 32]))).await;
    let ran_here = ran.load(Ordering::SeqCst);
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);

    let (b, http_b, _, ran_b, dir_b) = door_node("door-no-tls", TOOL, false).await;
    let unverifiable = mcp_post(http_b, TOOL, &args, ClientSigner::meta(&signer.sign(&op, &res, &d))).await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir_b);

    // The door's answer is `-32602`; the provider's own refusal of the same call would be `-32022`.
    assert_eq!((&stale["error"]["code"], &stale["error"]["data"]["reason"]), (&serde_json::json!(-32602), &serde_json::json!("stale")), "STALE: {stale}");
    assert_eq!((&unsafe_int["error"]["code"], &unsafe_int["error"]["data"]["reason"]), (&serde_json::json!(-32602), &serde_json::json!("client_signature_unsafe_integer")), "UNSAFE: {unsafe_int}");
    assert_eq!(ran_here, 0, "neither ran");
    assert_eq!(unverifiable["error"]["data"]["reason"], "client_signature_unverifiable", "UNVERIFIABLE: {unverifiable}");
    assert_eq!(ran_b.load(Ordering::SeqCst), 0);
}

/// **A provider's refusal reaches an `/mcp` client with its reason** (#745's review): a tool's serve loop answered a
/// caller-context refusal `-32022` with the reason only in the message's text, so an SDK could not tell a retriable
/// `client_key_unknown` from a final refusal, nor the gateway give back a grant's use. Staged with the provider's
/// instance window full (a refusal only the provider makes): the answer's `data.reason` is `client_instances_exhausted`.
/// Seen failing first with the answer as it was (no `data`).
#[cfg(feature = "compliance")]
#[tokio::test]
async fn a_providers_refusal_reaches_an_mcp_client_as_json_rpc_with_its_reason() {
    use super::client_sig::{ClientSigned, CLIENT_INSTANCES_PER_KEY};
    let (a, http_port, key, ran, dir) = door_node("relay-refusal", TOOL, true).await;
    let key = key.unwrap();
    let kb = key.verifying_key().to_bytes();
    let now = a.task_ctx.hlc.decision_now_ms();
    for i in 0..CLIENT_INSTANCES_PER_KEY as u64 {
        a.task_ctx.client_replay.admit(PRINCIPAL, &ClientSigned { key: kb, issued_at_ms: now, instance: 10_000 + i, counter: 0 }, Some(kb), 0).unwrap();
    }
    let args = serde_json::json!({"city": "Lyon"});
    let answer = mcp_post(http_port, TOOL, &args, ClientSigner::meta(&sign(&ClientSigner::with_instance(key, PRINCIPAL, a.fleet_id().unwrap(), 1), &args))).await;
    a.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(answer["jsonrpc"], "2.0", "RAW: {answer}");
    assert_eq!(answer["error"]["data"]["reason"], "client_instances_exhausted", "{answer}");
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

/// **A provider's refusal is a failed task at both `/a2a` doors, and the journal says nothing completed** (#745's
/// review, O4): the unary send answered `completed` with the refusal as the task's artifact, the stream likewise, and
/// the gateway's evidence journal recorded `Execution::Completed` — an effect that never ran. Staged with the
/// provider's instance window full, a refusal only the provider makes (`client_instances_exhausted`): the send answers
/// a JSON-RPC error naming the reason, the stream a failed task naming it, and the journal records `failed` for both.
/// Seen failing first with the refusal read as a reply (both answered `completed`, both recorded `completed`).
#[cfg(all(feature = "compliance", feature = "a2a"))]
#[tokio::test]
async fn a_providers_refusal_is_a_failed_task_at_both_a2a_doors_and_on_the_record() {
    use super::client_sig::{ClientSigned, CLIENT_INSTANCES_PER_KEY};
    use crate::agent::action_evaluator::{AeEvidence, Execution};
    use crate::{ReferenceEvaluator, Rule};
    use crate::agent::evidence_journal::{EvidenceJournal, EvidenceProfile};
    use crate::capability::Capability;
    let dir = fresh("a2a-refused");
    let (port, http_port) = (alloc_port(), alloc_port());
    let mut cfg = config(&dir, port, Some("fleet"));
    cfg.http_port = Some(http_port);
    cfg.gateway_named_tokens = vec![GatewayNamedToken::new("forecaster", "fc-secret", vec!["kv:read".into()])];
    let a = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg).with_a2a());
    let journal = dir.join("evidence.log");
    a.with_evidence_journal(EvidenceJournal::open(journal.clone(), EvidenceProfile::Strict).unwrap());
    a.with_action_evaluator(Arc::new(ReferenceEvaluator::new("rev-a2a").with_catalogue("cat-a2a", "1").map_action("skill.invoke", "*").allow(Rule::new(PRINCIPAL, "skill.invoke", "*"))));
    a.start().await.unwrap();
    let _cap = a.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
    let mut rx = a.service().rpc_rx("skill.invoke");
    let ran = Arc::new(AtomicUsize::new(0));
    let (a2, r2) = (Arc::clone(&a), Arc::clone(&ran));
    tokio::spawn(async move {
        while let Some(req) = rx.recv().await {
            r2.fetch_add(1, Ordering::SeqCst);
            a2.service().rpc_respond(&req, b"dispatched".to_vec());
        }
    });
    super::capability_ops::until_advertised(&a.task_ctx, "depot", "dispatch").await;
    let k1 = issue_and_publish(&a, &dir, "forecaster", "k1");
    let kb = k1.verifying_key().to_bytes();
    let now = a.task_ctx.hlc.decision_now_ms();
    for i in 0..CLIENT_INSTANCES_PER_KEY as u64 {
        a.task_ctx.client_replay.admit(PRINCIPAL, &ClientSigned { key: kb, issued_at_ms: now, instance: 10_000 + i, counter: 0 }, Some(kb), 0).unwrap();
    }
    let signer = ClientSigner::with_instance(k1, PRINCIPAL, a.fleet_id().unwrap(), 1);
    let meta = || {
        let (op, res, d) = super::client_sig::door_binding_a2a("depot/dispatch", "go");
        ClientSigner::meta(&signer.sign(&op, &res, &d))
    };
    let post = |method: &'static str, id: &str, meta: serde_json::Value| {
        reqwest::Client::new().post(format!("http://127.0.0.1:{http_port}/a2a")).bearer_auth("fc-secret")
            .json(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {
                "id": id, "skillId": "depot/dispatch", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}, "_meta": meta}}))
            .send()
    };
    let sent: serde_json::Value = post("tasks/send", "t-refused", meta()).await.unwrap().json().await.unwrap();
    let streamed = post("tasks/sendSubscribe", "t-refused-s", meta()).await.unwrap().text().await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.shutdown().await;
    let executions: Vec<Execution> = crate::read_evidence_journal(&journal).unwrap().iter()
        .filter_map(|b| serde_json::from_slice::<AeEvidence>(b).ok())
        .filter(|e| e.kind == crate::agent::action_evaluator::RecordKind::Execution)
        .map(|e| e.execution).collect();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(sent["error"]["data"]["reason"], "client_instances_exhausted", "COMPLETED: the unary send: {sent}");
    assert!(streamed.contains("failed") && streamed.contains("client_instances_exhausted"), "COMPLETED: the stream: {streamed}");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "the skill never ran");
    assert_eq!(executions, vec![Execution::Failed, Execution::Failed], "RECORDED: the journal's executions");
}

/// **RFC 8785's numbers are ECMAScript's, ties included** (#750's review, item 1): every double in
/// `tests/fixtures/cs/es_numbers.json` — Node's `String(x)` of a fixed-seed sample, led by 300 doubles whose last digit
/// is a tie — is written as ECMAScript writes it. jest and pytest read the same file. Seen failing first with the
/// former digit choice (`{:e}`, a tie rounded up: `1658206780088562.3` where ECMAScript writes `…562.2`).
#[test]
fn rfc_8785_writes_every_sampled_double_as_ecmascript_does() {
    let fx: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/cs/es_numbers.json")).unwrap();
    let mut wrong = Vec::new();
    for case in fx["cases"].as_array().unwrap() {
        let x = f64::from_bits(u64::from_str_radix(case[0].as_str().unwrap(), 16).unwrap());
        let got = super::client_sig::canonical_json(&serde_json::json!(x));
        if got != case[1].as_str().unwrap() {
            wrong.push(format!("{x:?}: {got} (ECMAScript {})", case[1]));
        }
    }
    assert!(wrong.is_empty(), "TIES: {} of {} differ, e.g. {:?}", wrong.len(), fx["cases"].as_array().unwrap().len(), &wrong[..wrong.len().min(3)]);
}

/// **The grant-decision signature is the same in every language** (identity-and-lifecycle I3): every case of
/// `tests/fixtures/decision/vector.json` — generated by the Python implementation, reproduced by jest — has the
/// payload `grant_decision_payload` writes and the signature `ClientSigner::sign_grant_decision` makes (Ed25519 is
/// deterministic), over a reason outside ASCII and both empty terms.
#[test]
fn the_decision_vector_is_the_same_in_every_language() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/decision/vector.json")).unwrap();
    let seed: [u8; 32] = (0..32).map(|i| u8::from_str_radix(&v["seed_hex"].as_str().unwrap()[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let (key, fleet) = (ed25519_dalek::SigningKey::from_bytes(&seed), vector_fleet(&v));
    let (decider, node, agent, t) = (v["decider"].as_str().unwrap(), v["node"].as_str().unwrap(), v["agent"].as_str().unwrap(), v["t"].as_u64().unwrap());
    for case in v["cases"].as_array().unwrap() {
        let (request, decision) = (case["request"].as_str().unwrap(), case["decision"].as_str().unwrap());
        let (ttl, reason) = (case["ttl_secs"].as_u64(), case["reason"].as_str());
        let msg = crate::grant_decision_payload(decider, node, agent, request, decision, ttl, reason, t, None, None);
        let hex: String = msg.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, case["payload_hex"].as_str().unwrap(), "{case}");
        let signed = crate::sign_grant_decision(&key, fleet, decider, node, agent, request, decision, ttl, reason, t);
        assert_eq!(serde_json::to_value(&signed).unwrap(), case["signed"], "{case}");
    }
}

/// **The grade is in the signed payload, the same in every language** (identity-and-lifecycle I7): the `graded`
/// section of `tests/fixtures/decision/vector.json`, generated once and pinned, read by this test, jest and pytest.
/// - A service naming `service` (Ed25519, deterministic) signs exactly the pinned signature.
/// - A consent principal's P-256 signature — ECDSA is randomised, so it is verified, not reproduced — verifies over
///   the payload with its grade (`SignedDecision::verify_signature`, the production path) and not with any other
///   grade or none: **a relay altering the grade breaks the signature**. One case per consent grade. Were the
///   gate closed (a provisional OID; since the registered PEN 67762 it is open in every build) the same genuine
///   signature would verify under nothing.
///
/// Seen failing first with the payload written without the grade (each graded payload differed from its pin).
#[test]
fn the_graded_decision_vector_is_the_same_in_every_language() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/decision/vector.json")).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let seed: [u8; 32] = (0..32).map(|i| u8::from_str_radix(&v["seed_hex"].as_str().unwrap()[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let (key, fleet) = (ed25519_dalek::SigningKey::from_bytes(&seed), vector_fleet(&v));
    let (decider, node, agent, t) = (v["decider"].as_str().unwrap(), v["node"].as_str().unwrap(), v["agent"].as_str().unwrap(), v["t"].as_u64().unwrap());
    let terms = |case: &serde_json::Value| (case["request"].as_str().unwrap().to_string(), case["decision"].as_str().unwrap().to_string(), case["ttl_secs"].as_u64(), case["reason"].as_str().map(str::to_string), case["grade"].as_str().unwrap().to_string());
    let service = v["graded"]["service"].as_array().unwrap();
    assert!(!service.is_empty());
    for case in service {
        let (request, decision, ttl, reason, grade) = terms(case);
        assert_eq!(grade, crate::GRADE_SERVICE);
        let msg = crate::grant_decision_payload(decider, node, agent, &request, &decision, ttl, reason.as_deref(), t, Some(&grade), None);
        assert_eq!(hex(&msg), case["payload_hex"].as_str().unwrap(), "{case}");
        let signed = crate::sign_grant_decision_graded(&key, fleet, decider, node, agent, &request, &decision, ttl, reason.as_deref(), t, Some(&grade));
        assert_eq!(serde_json::to_value(&signed).unwrap(), case["signed"], "{case}");
        assert!(signed.verify_signature(fleet, &decision, ttl, reason.as_deref()));
    }
    let consent = &v["graded"]["consent"];
    let cases = consent["cases"].as_array().unwrap();
    let mut grades: Vec<&str> = cases.iter().map(|c| c["grade"].as_str().unwrap()).collect();
    grades.sort_unstable();
    let mut all: Vec<&str> = crate::ConsentGrade::ALL.iter().map(|g| g.as_str()).collect();
    all.sort_unstable();
    assert_eq!(grades, all, "one case per consent grade");
    for case in cases {
        let (request, decision, ttl, reason, grade) = terms(case);
        let signed: crate::SignedDecision = serde_json::from_value(case["signed"].clone()).unwrap();
        assert_eq!((signed.decider.as_str(), signed.request.as_str(), signed.grade.as_deref()), (consent["decider"].as_str().unwrap(), request.as_str(), Some(grade.as_str())));
        {
            use base64::Engine as _;
            assert_eq!(hex(&base64::engine::general_purpose::STANDARD.decode(&signed.k).unwrap()), consent["point_hex"].as_str().unwrap());
        }
        assert_eq!(crate::p256_point_from_spki_pem(consent["spki_pem"].as_str().unwrap()).map(|p| hex(&p)).as_deref(), Ok(consent["point_hex"].as_str().unwrap()));
        assert_eq!(hex(&signed.payload(&decision, ttl, reason.as_deref())), case["payload_hex"].as_str().unwrap(), "{case}");
        // A build that reads no consent certificate (its gate closed, as for a provisional OID) verifies no consent
        // signature — the genuine one included. Open in every build since the registered PEN 67762.
        if !mycelium_core::tls::consent_grade_oid_open() {
            assert!(!signed.verify_signature(fleet, &decision, ttl, reason.as_deref()), "VERIFIED: a consent signature by a build whose provisional gate is closed: {case}");
            continue;
        }
        assert!(signed.verify_signature(fleet, &decision, ttl, reason.as_deref()), "VERIFY: the pinned consent signature: {case}");
        for other in all.iter().copied().chain(["service"]).map(Some).chain([None]) {
            if other == Some(grade.as_str()) {
                continue;
            }
            let altered = crate::SignedDecision { grade: other.map(str::to_string), ..signed.clone() };
            assert!(!altered.verify_signature(fleet, &decision, ttl, reason.as_deref()), "ALTERED: the grade rewritten to {other:?} still verifies: {case}");
        }
    }
}

/// **What the decider saw is in the signed payload, the same in every language** (identity-and-lifecycle I7-S): the
/// `shown` section of `tests/fixtures/decision/vector.json`, generated once and pinned, read by this test, jest and
/// pytest.
/// - A service naming the block (Ed25519, deterministic) signs exactly the pinned body, through
///   `sign_grant_decision_naming` (which names the grade `service`) and through `ClientSigner`'s record form.
/// - A consent principal's pinned P-256 signature verifies with its block and **not with any one field of the block
///   altered, nor with the block removed**: a relay cannot change what the decider says it saw.
///
/// Seen failing first with the block's expiry written before the digest (every payload differed from its pin).
#[test]
fn the_shown_decision_vector_is_the_same_in_every_language() {
    let v: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/decision/vector.json")).unwrap();
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let seed: [u8; 32] = (0..32).map(|i| u8::from_str_radix(&v["seed_hex"].as_str().unwrap()[i * 2..i * 2 + 2], 16).unwrap()).collect::<Vec<_>>().try_into().unwrap();
    let (key, fleet) = (ed25519_dalek::SigningKey::from_bytes(&seed), vector_fleet(&v));
    let (decider, node, agent, t) = (v["decider"].as_str().unwrap(), v["node"].as_str().unwrap(), v["agent"].as_str().unwrap(), v["t"].as_u64().unwrap());
    let terms = |c: &serde_json::Value| (c["request"].as_str().unwrap().to_string(), c["decision"].as_str().unwrap().to_string(), c["ttl_secs"].as_u64(), c["reason"].as_str().map(str::to_string), c["grade"].as_str().unwrap().to_string());
    let shown_of = |c: &serde_json::Value| -> crate::Shown { serde_json::from_value(c["shown"].clone()).unwrap() };
    let service = v["shown"]["service"].as_array().unwrap();
    assert!(service.len() >= 3);
    for case in service {
        let (request, decision, ttl, reason, grade) = terms(case);
        let shown = shown_of(case);
        let msg = crate::grant_decision_payload(decider, node, agent, &request, &decision, ttl, reason.as_deref(), t, Some(&grade), Some(&shown));
        assert_eq!(hex(&msg), case["payload_hex"].as_str().unwrap(), "{case}");
        let signed = crate::sign_grant_decision_naming(&key, fleet, decider, node, agent, &request, &decision, ttl, reason.as_deref(), t, &shown);
        assert_eq!(serde_json::to_value(&signed).unwrap(), case["signed"], "{case}");
        assert!(signed.verify_signature(fleet, &decision, ttl, reason.as_deref()));
        // The block from a request record names the same four fields.
        let record = serde_json::json!({ "agent": agent, "request": request, "tool": shown.tool, "resource": shown.resource, "arguments_digest": shown.arguments_digest, "expires_at_ms": shown.request_expires_at_ms });
        assert_eq!(crate::Shown::from_record(&record), Some(shown.clone()));
        let from_signer = crate::ClientSigner::new(key.clone(), decider, fleet).sign_grant_decision_naming(node, &record, &decision, ttl, reason.as_deref()).unwrap();
        assert_eq!((from_signer.shown.as_ref(), from_signer.grade.as_deref()), (Some(&shown), Some("service")));
        assert!(from_signer.verify_signature(fleet, &decision, ttl, reason.as_deref()));
        // A block with no grade verifies as nothing: the block requires one.
        assert!(!crate::SignedDecision { grade: None, ..signed.clone() }.verify_signature(fleet, &decision, ttl, reason.as_deref()));
    }
    let consent = &v["shown"]["consent"];
    for case in consent["cases"].as_array().unwrap() {
        let (request, decision, ttl, reason, grade) = terms(case);
        let signed: crate::SignedDecision = serde_json::from_value(case["signed"].clone()).unwrap();
        assert_eq!((signed.decider.as_str(), signed.request.as_str(), signed.grade.as_deref(), signed.shown.as_ref()), (consent["decider"].as_str().unwrap(), request.as_str(), Some(grade.as_str()), Some(&shown_of(case))));
        assert_eq!(hex(&signed.payload(&decision, ttl, reason.as_deref())), case["payload_hex"].as_str().unwrap(), "{case}");
        if !mycelium_core::tls::consent_grade_oid_open() {
            assert!(!signed.verify_signature(fleet, &decision, ttl, reason.as_deref()), "VERIFIED: a consent signature by a build whose provisional gate is closed: {case}");
            continue;
        }
        assert!(signed.verify_signature(fleet, &decision, ttl, reason.as_deref()), "VERIFY: the pinned consent signature: {case}");
        let s = shown_of(case);
        let altered = [
            ("tool", crate::Shown { tool: format!("{}x", s.tool), ..s.clone() }),
            ("resource", crate::Shown { resource: format!("{}x", s.resource), ..s.clone() }),
            ("arguments_digest", crate::Shown { arguments_digest: s.arguments_digest.to_uppercase(), ..s.clone() }),
            ("request_expires_at_ms", crate::Shown { request_expires_at_ms: s.request_expires_at_ms + 1, ..s.clone() }),
        ];
        for (field, other) in altered {
            assert_eq!(s.differs_from(&other), Some(field));
            let body = crate::SignedDecision { shown: Some(other), ..signed.clone() };
            assert!(!body.verify_signature(fleet, &decision, ttl, reason.as_deref()), "ALTERED: {field} rewritten still verifies: {case}");
        }
        assert!(!crate::SignedDecision { shown: None, ..signed.clone() }.verify_signature(fleet, &decision, ttl, reason.as_deref()), "REMOVED: the block dropped still verifies: {case}");
    }
}

/// **What a client's call and a decision sign is what the vectors state**, made without this code.
#[test]
fn a_calls_and_a_decisions_payload_are_the_vectors() {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let vectors = |file: &str| serde_json::from_str::<serde_json::Value>(file).unwrap()["vectors"].as_array().unwrap().clone();
    for v in vectors(include_str!("../../tests/fixtures/sig-v3/call__client.json")) {
        let s = &v["states"];
        let text = |k: &str| s[k].as_str().unwrap();
        let digest = crate::client_arguments_digest(&serde_json::from_str(text("arguments_canonical")).unwrap());
        let instance = u64::from_str_radix(text("instance_hex"), 16).unwrap();
        let ours = client_signature_payload(text("principal"), text("operation"), text("resource"), &digest, s["issued_at_ms"].as_u64().unwrap(), instance, s["counter"].as_u64().unwrap());
        assert_eq!(hex(&ours), v["payload_hex"], "{s}");
    }
    let decisions = [include_str!("../../tests/fixtures/sig-v3/grant__decision-service.json"), include_str!("../../tests/fixtures/sig-v3/grant__decision-consent.json")];
    for v in decisions.into_iter().flat_map(vectors) {
        let s = &v["states"];
        let text = |k: &str| s[k].as_str().unwrap();
        let shown: Option<crate::Shown> = serde_json::from_value(s["shown"].clone()).unwrap();
        let ours = crate::grant_decision_payload(text("decider"), text("node"), text("agent"), text("request"), text("decision"), s["ttl_secs"].as_u64(), s["reason"].as_str(), s["issued_at_ms"].as_u64().unwrap(), s["grade"].as_str(), shown.as_ref());
        assert_eq!(hex(&ours), v["payload_hex"], "{s}");
    }
}
