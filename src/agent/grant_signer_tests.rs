//! The supervisor's half of a grant decision, for the tests that drive the decision routes: the routes refuse an
//! unsigned body (`decision_unsigned`, §9 O6), so a test that sends one as a supervisor's bearer has it signed here, as
//! the SDKs' `signer` option signs — under a client certificate from the node's own CA, issued on first use.

use crate::sig::FleetId;
use crate::{GossipAgent, Shown};
use rustls::pki_types::pem::PemObject;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, Weak};

/// An HTTP port, to the node serving it and its CA directory.
type Gateways = HashMap<u16, (Weak<GossipAgent>, PathBuf)>;

/// The gateways these tests started, by HTTP port: the node, and the directory of the CA it admits.
static GATEWAYS: LazyLock<Mutex<Gateways>> = LazyLock::new(Default::default);

/// A CA directory and a principal's name, to its key.
type Keys = HashMap<(PathBuf, String), ed25519_dalek::SigningKey>;

/// Each named principal's newest key, by its fleet's CA directory: one certificate per principal and fleet, since a
/// newer one, published at any gateway of the fleet, supersedes the key at all of them.
static KEYS: LazyLock<Mutex<Keys>> = LazyLock::new(Default::default);

/// Remember the gateway `a` serves, so [`sign_body`] can sign a supervisor's decisions at it. Keys published before a restart
/// are kept: the certificate is in the node's persisted store, or a test kept its own.
pub(crate) fn register(a: &Arc<GossipAgent>, certs: &Path) {
    if let Some(port) = a.task_ctx.config.http_port {
        GATEWAYS.lock().unwrap().insert(port, (Arc::downgrade(a), certs.to_path_buf()));
    }
}

/// `name`'s newest key under the CA at `certs` is `key`: a test that published its own certificate signs with it.
pub(crate) fn remember(certs: &Path, name: &str, key: &ed25519_dalek::SigningKey) {
    KEYS.lock().unwrap().insert((certs.to_path_buf(), name.to_string()), key.clone());
}

/// The fleet of each node these tests published a certificate at, by its name, and of each key so certified.
static FLEETS: LazyLock<Mutex<HashMap<Vec<u8>, FleetId>>> = LazyLock::new(Default::default);

/// `key`, certified and published at `a`, signs for `a`'s fleet ([`fleet_for`]).
pub(crate) fn of_fleet(a: &GossipAgent, key: &[u8]) {
    let fleet = a.fleet_id().expect("a node with [tls]");
    let mut fleets = FLEETS.lock().unwrap();
    fleets.insert(a.node_id().to_string().into_bytes(), fleet);
    fleets.insert(key.to_vec(), fleet);
}

/// The fleet a signature by `key`, addressed to `node`, is to be for: the key's, else the node's; a fleet of no node where
/// neither was published.
pub(crate) fn fleet_for(key: &[u8], node: &str) -> FleetId {
    let fleets = FLEETS.lock().unwrap();
    fleets.get(key).or_else(|| fleets.get(node.as_bytes())).copied().unwrap_or(crate::mandate::test_sign::FLEET)
}

/// [`fleet_for`] an Ed25519 key.
pub(crate) fn fleet_of(key: &ed25519_dalek::SigningKey, node: &str) -> FleetId {
    fleet_for(key.verifying_key().as_bytes(), node)
}

/// The gateways whose deciders sign with a clock ahead ([`past_the_start_fence`]).
static AHEAD: LazyLock<Mutex<std::collections::HashSet<u16>>> = LazyLock::new(Default::default);

/// Sign this gateway's decisions nearly as far ahead of its clock as it admits (250 ms inside the window, so a decision
/// is never on its edge; a gateway up for longer than that is past its fence). A gateway with no memory of an earlier
/// process refuses an issue on **another node's** request until the drift bound after its start has passed
/// (`decision_predates_start`; `grant_spent_tests` pins that); a test of what comes after the fence stands here rather
/// than wait the 300 s out.
pub(crate) fn past_the_start_fence(port: u16) {
    AHEAD.lock().unwrap().insert(port);
}

/// The key `name` signs with at the gateway on `port`: the one remembered, once its certificate is on record there (it
/// may still be on its way from the gateway it was published at), else a certificate issued and published now. `None` where no test registered the gateway.
async fn key_of(port: u16, name: &str) -> Option<(Arc<GossipAgent>, String, ed25519_dalek::SigningKey)> {
    use ed25519_dalek::pkcs8::DecodePrivateKey;
    let (a, certs) = GATEWAYS.lock().unwrap().get(&port).and_then(|(a, c)| Some((a.upgrade()?, c.clone())))?;
    let issuer = a.task_ctx.config.gateway_identity_issuer.clone()?;
    let principal = format!("token:{issuer}/{name}");
    let held = KEYS.lock().unwrap().get(&(certs.clone(), name.to_string())).cloned();
    if let Some(key) = held {
        for _ in 0..100 {
            if a.task_ctx.client_certs.mark(&principal).is_some() {
                return Some((a, principal, key));
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    let out = std::env::temp_dir().join(format!("grant-signer-{port}-{name}-{:x}", mycelium_core::sim_seam::mono_now_ns()));
    let (cert, key) = crate::issue_client_cert(&certs, &issuer, name, &out).expect("a supervisor's certificate");
    a.publish_client_cert(rustls::pki_types::CertificateDer::from_pem_file(&cert).unwrap().as_ref()).expect("published");
    let der = rustls::pki_types::PrivatePkcs8KeyDer::from_pem_file(&key).unwrap();
    let key = ed25519_dalek::SigningKey::from_pkcs8_der(der.secret_pkcs8_der()).unwrap();
    let _ = std::fs::remove_dir_all(&out);
    remember(&certs, name, &key);
    Some((a, principal, key))
}

/// Sign the decision `body` sent to `path` as `name`, naming the block it carries as `shown` (moved inside the
/// signature). Left as it is: a path that is no decision, a body already signed, a decision word the route refuses, and
/// a gateway no test registered.
pub(crate) async fn sign_body(port: u16, name: &str, path: &str, body: &mut Option<serde_json::Value>) {
    let Some(rest) = path.strip_prefix("/gateway/grants/") else { return };
    let (rest, revoke) = rest.strip_suffix("/revoke").map_or((rest, false), |r| (r, true));
    let Some((agent, request)) = rest.split_once('/') else { return };
    if agent == "request" || request.contains('/') {
        return;
    }
    let b = body.get_or_insert_with(|| serde_json::json!({}));
    if b.get("signed").is_some() {
        return;
    }
    let decision = if revoke { "revoke" } else { b["decision"].as_str().unwrap_or_default() }.to_string();
    if !matches!(decision.as_str(), "issue" | "refuse" | "revoke") {
        return;
    }
    let Some((_, holder)) = super::gateway_authority::grant_holder_from_path(&percent_decoded(agent)) else { return };
    let Some((a, decider, key)) = key_of(port, name).await else { return };
    let Some(fleet) = a.fleet_id() else { return };
    let ahead = if AHEAD.lock().unwrap().contains(&port) { a.task_ctx.config.max_clock_drift_ms - 250 } else { 0 };
    let (node, request, t) = (a.node_id().to_string(), percent_decoded(request), mycelium_core::sim_seam::wall_now_ms() + ahead);
    let ttl = (decision == "issue").then(|| b["ttl_secs"].as_u64()).flatten();
    let reason = (decision != "issue").then(|| b["reason"].as_str().map(str::to_string)).flatten();
    let shown: Option<Shown> = b.as_object_mut().and_then(|o| o.remove("shown")).and_then(|s| serde_json::from_value(s).ok());
    let signed = match &shown {
        Some(s) => crate::sign_grant_decision_naming(&key, fleet, &decider, &node, &holder, &request, &decision, ttl, reason.as_deref(), t, s),
        None => crate::sign_grant_decision(&key, fleet, &decider, &node, &holder, &request, &decision, ttl, reason.as_deref(), t),
    };
    b["signed"] = serde_json::to_value(signed).unwrap();
}

pub(crate) fn percent_decoded(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() && let Ok(b) = u8::from_str_radix(&segment[i + 1..i + 3], 16) {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
