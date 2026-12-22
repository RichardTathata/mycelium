//! M16-B — the **CRDT AgentFacts update layer** (intra-domain; PUSH).
//!
//! The NANDA abstract names a *"CRDT-based update protocol"* its v0.3 body does not deliver: it
//! falls back to whole-document VC + host-at-URL + TTL re-fetch, because **whole-document signing
//! is in tension with field-level merge** — you cannot merge two independently-signed documents
//! field-by-field and preserve either signature.
//!
//! Mycelium's substrate *is* that missing protocol. Each AgentFacts **field** is an independently
//! **node-signed** KV entry at `facts/{node}/{field}`; **LWW + HLC + anti-entropy** is the
//! convergent, concurrent-safe merge — concurrent edits to *different* fields both survive (distinct
//! keys), same-field edits LWW by HLC, late joiners catch up via anti-entropy, freshness is the
//! evaporation convention. Per-**entry** signatures are exactly the precondition that makes
//! field-level merge possible — so Mycelium is *better-suited* to a CRDT AgentFacts than NANDA's
//! own whole-doc VC. **Push intra-domain (here); pull at the edge** (the M16-A endpoint).

use std::collections::BTreeMap;

use mycelium::GossipAgent;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{candidate_forms, first_verified, legacy_canonical, FactsForm};

/// KV prefix owned by the per-field AgentFacts CRDT layer: `facts/{node}/{field}`.
pub const FACTS_PREFIX: &str = "facts/";

/// Unix-ms now, through the substrate's replay seam (`mycelium::sim_seam::wall_now_ms`, the one
/// wall clock every `now_ms` reads — post-360 row J, 2026-10-12).
fn now_ms() -> u64 {
    mycelium::sim_seam::wall_now_ms()
}

fn field_key(node: &str, field: &str) -> String {
    format!("{FACTS_PREFIX}{node}/{field}")
}

/// One independently-signed AgentFacts field — the unit of CRDT merge. The signature binds the
/// `(field, value, issued_at)` tuple under the node identity, so a reader can verify each field on
/// its own (no whole-document signature to break under field-level merge).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SignedField {
    pub field:        String,
    pub value:        Value,
    pub issued_at_ms: u64,
    /// 64-byte Ed25519 signature over the canonical bytes of the tuple `{"f","t","v"}` by the node identity, in either
    /// form ([`FactsForm`]); [`publish_field`] signs the legacy form in this release (#933).
    pub signature:    Vec<u8>,
}

impl SignedField {
    /// The tuple a field's signature covers.
    fn tuple(field: &str, value: &Value, issued_at_ms: u64) -> Value {
        json!({ "f": field, "t": issued_at_ms, "v": value })
    }

    /// The legacy-form bytes signed in this release: deterministic (sorted-key) `serde_json` of the tuple.
    pub(crate) fn canonical_legacy(field: &str, value: &Value, issued_at_ms: u64) -> Vec<u8> {
        legacy_canonical(&Self::tuple(field, value, issued_at_ms))
    }

    /// The forms a verifier tries for the tuple, in order ([`candidate_forms`](crate::candidate_forms)).
    pub(crate) fn candidate_forms(field: &str, value: &Value, issued_at_ms: u64) -> Vec<(FactsForm, Vec<u8>)> {
        candidate_forms(&Self::tuple(field, value, issued_at_ms))
    }

    /// Verify the field's signature against `pubkey` (the node's identity verifying key), in either form.
    ///
    /// `true` says the bytes verified, not that `value` is them: JCS writes `2` and `2.0` alike, so a value rewritten
    /// from `2` to `2.0` still verifies. Act on [`verified_value`](Self::verified_value).
    pub fn verify(&self, pubkey: &[u8; 32]) -> bool {
        self.verified_form_any(std::slice::from_ref(pubkey)).is_some()
    }

    /// Verify against any key in a node's retained set (current key + rotation history). `true` if
    /// the signature checks out under *some* key the node has published — so a field signed before
    /// an identity rotation still verifies (the WS5 retained-key-set posture). Empty set ⇒ `false`.
    ///
    /// As with [`verify`](Self::verify), `true` does not say `value` is the bytes that verified: act on
    /// [`verified_value`](Self::verified_value).
    pub fn verify_any(&self, pubkeys: &[[u8; 32]]) -> bool {
        self.verified_form_any(pubkeys).is_some()
    }

    /// The form the signature verified over under some key of `pubkeys`, or `None` (#933). The tuple is rendered once
    /// per form, each form tried against every key before the next; a legacy-form verification is counted once
    /// ([`legacy_form_verified`](crate::legacy_form_verified)).
    pub fn verified_form_any(&self, pubkeys: &[[u8; 32]]) -> Option<FactsForm> {
        self.verified_bytes_any(pubkeys).map(|(form, _)| form)
    }

    /// The form the signature verified over under some key of `pubkeys` **and the value parsed from the bytes it
    /// covers** (#933's review): what a reader acts on, and what [`read_verified_fields`] and [`domain_facts`] return.
    /// It equals `value` except where two values share the form's bytes — a signed `2` presented as `2.0` comes back
    /// `2`, a signed `10000000000000000000` presented as `1e19` comes back the integer. `None` if the signature verifies
    /// over neither form.
    pub fn verified_value(&self, pubkeys: &[[u8; 32]]) -> Option<(FactsForm, Value)> {
        let (form, bytes) = self.verified_bytes_any(pubkeys)?;
        let mut tuple = crate::parse_verified(&bytes)?;
        Some((form, tuple.get_mut("v")?.take()))
    }

    fn verified_bytes_any(&self, pubkeys: &[[u8; 32]]) -> Option<(FactsForm, Vec<u8>)> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let sig = Signature::from_bytes(&<[u8; 64]>::try_from(self.signature.as_slice()).ok()?);
        let keys: Vec<VerifyingKey> = pubkeys.iter().filter_map(|pk| VerifyingKey::from_bytes(pk).ok()).collect();
        if keys.is_empty() {
            return None;
        }
        first_verified(Self::candidate_forms(&self.field, &self.value, self.issued_at_ms), "field", |bytes| {
            keys.iter().any(|vk| vk.verify(bytes, &sig).is_ok())
        })
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

/// Publish (or update) one self-signed AgentFacts `field` for **this** node. Writes
/// `facts/{self}/{field}` — gossiped like any KV value, LWW-merged by HLC. `false` if the node has
/// no `tls` identity to sign with. Updating the same field again supersedes it (newest HLC wins);
/// distinct fields never conflict. Signed over the legacy form in this release, so a reader on 2.44 verifies it; the
/// next release signs JCS (#933, `deprecations.md` §248).
pub fn publish_field(agent: &GossipAgent, field: &str, value: Value) -> bool {
    let issued_at_ms = now_ms();
    let canonical = SignedField::canonical_legacy(field, &value, issued_at_ms);
    let Some(sig) = agent.sign_with_identity(&canonical) else { return false };
    let sf = SignedField { field: field.to_string(), value, issued_at_ms, signature: sig.to_vec() };
    agent.kv().set(field_key(&agent.node_id().to_string(), field), sf.encode())
}

/// The verifying keys this node **trusts for `node` now** — `GossipAgent::trusted_identity_keys`
/// (post-360 plan row Q): for a node with a certificate record, its anchored keys it has not
/// revoked; for a legacy node, its retained identity keys minus any revocation. Every verify path
/// tries the whole set, so a field signed before an identity rotation still verifies while the old
/// key is trusted. Never the raw `sys/identity/{node}` value, which any member can write and which
/// knows nothing of revocation. Empty for a node id that does not parse or is not yet learned.
fn peer_identity_keys(agent: &GossipAgent, node: &str) -> Vec<[u8; 32]> {
    match node.parse() {
        Ok(n) => agent.trusted_identity_keys(&n),
        Err(_) => Vec::new(),
    }
}

/// Read and **verify** `node`'s published AgentFacts fields from the local gossip view, returning
/// the merged `{field: value}` map. Drops any field whose signature does not verify against the
/// node's identity key, or that is staler than `ttl_ms` (the evaporation/freshness convention) —
/// so a forged `facts/{node}/…` write (LWW-accepted by the substrate, detection-not-prevention)
/// reads back as absent. `None`-key (identity not yet learned) yields an empty map.
pub fn read_verified_fields(agent: &GossipAgent, node: &str, ttl_ms: u64) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let keys = peer_identity_keys(agent, node);
    if keys.is_empty() {
        return out;
    }
    let now = now_ms();
    for (_key, bytes) in agent.kv().scan_prefix(&format!("{FACTS_PREFIX}{node}/")) {
        let Some(sf) = SignedField::decode(&bytes) else { continue };
        if now.saturating_sub(sf.issued_at_ms) > ttl_ms {
            continue; // stale
        }
        // The value parsed from the bytes that verified, not the value as stored (#933's review).
        if let Some((_, value)) = sf.verified_value(&keys) {
            out.insert(sf.field, value);
        }
    }
    out
}

/// One node's slice of the domain-wide CRDT facts board: its identity key plus its **verified**,
/// fresh signed fields. A puller re-verifies each field against `public_key_b64`.
#[derive(Clone, Debug, Serialize)]
pub struct NodeFacts {
    pub node:           String,
    pub public_key_b64: String,
    pub fields:         Vec<SignedField>,
}

/// Assemble the **domain-wide** CRDT facts board from this node's local gossip view: every node
/// that has published facts (`facts/{node}/…`), with its identity key and its verified, fresh
/// fields. This is the converged, multi-author view to serve at the edge — the quilt pulls one URL
/// and gets the whole patch, each field independently verifiable. Nodes whose identity key isn't
/// yet known locally, and forged/stale fields, are dropped.
pub fn domain_facts(agent: &GossipAgent, ttl_ms: u64) -> Vec<NodeFacts> {
    use base64::Engine as _;
    let now = now_ms();
    let mut by_node: BTreeMap<String, Vec<SignedField>> = BTreeMap::new();
    for (key, bytes) in agent.kv().scan_prefix(FACTS_PREFIX) {
        let Some(rest) = key.strip_prefix(FACTS_PREFIX) else { continue };
        let Some((node, _field)) = rest.split_once('/') else { continue };
        let Some(sf) = SignedField::decode(&bytes) else { continue };
        if now.saturating_sub(sf.issued_at_ms) > ttl_ms {
            continue;
        }
        by_node.entry(node.to_string()).or_default().push(sf);
    }
    let mut out = Vec::new();
    for (node, fields) in by_node {
        let keys = peer_identity_keys(agent, &node);
        // The published key is the node's *current* identity — first in its published history, if the
        // node trusts that key (the history is a plain KV value; only its order is read from it, never
        // which keys count) — else this node's own current key for itself, else any trusted key. Fields
        // are verified against the whole trusted set, so pre-rotation signatures still pass.
        let history_first = agent.kv().get(&format!("sys/identity/{node}"))
            .and_then(|b| (b.len() >= 32).then(|| <[u8; 32]>::try_from(&b[..32]).ok()).flatten())
            .filter(|k| keys.contains(k));
        let own = (agent.node_id().to_string() == node).then(|| agent.identity_public_key()).flatten();
        let Some(current) = history_first.or(own).or_else(|| keys.first().copied()) else { continue };
        // Each served with the value parsed from the bytes that verified (#933's review), which the signature covers.
        let verified: Vec<SignedField> = fields
            .into_iter()
            .filter_map(|sf| sf.verified_value(&keys).map(|(_, value)| SignedField { value, ..sf }))
            .collect();
        if verified.is_empty() {
            continue;
        }
        out.push(NodeFacts {
            node,
            public_key_b64: base64::engine::general_purpose::STANDARD.encode(current),
            fields: verified,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::{GossipAgent, GossipConfig, NodeId};
    use std::sync::Arc;
    use std::time::Duration;

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    // Nodes that must peer over mTLS share one `cert_dir` (a shared auto-CA — separate dirs give
    // separate CAs and the handshake fails).
    async fn tls_agent(bootstrap: Option<u16>, cert_dir: &std::path::Path) -> (Arc<GossipAgent>, u16) {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.bootstrap_peers = bootstrap.map(|b| vec![NodeId::new("127.0.0.1", b).unwrap()]).unwrap_or_default();
        cfg.health_check_interval_secs = 1;
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.to_path_buf();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();
        (agent, port)
    }

    async fn wait_identity(agent: &GossipAgent, node: &str) {
        for _ in 0..100 {
            if agent.kv().get(&format!("sys/identity/{node}")).is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("identity never gossiped");
    }

    /// A field value where RFC 8785 and `serde_json` differ, and its JCS tuple written out by hand (#933).
    fn divergent_value() -> Value {
        json!({"b": 1e16, "a": 2.0, "c": 1e15})
    }
    const DIVERGENT_FIELD_JCS: &str = r#"{"f":"load","t":7,"v":{"a":2,"b":10000000000000000,"c":1000000000000000}}"#;

    fn field_signed_over(sk: &ed25519_dalek::SigningKey, value: Value, issued_at_ms: u64, bytes: &[u8]) -> SignedField {
        use ed25519_dalek::Signer;
        SignedField { field: "load".into(), value, issued_at_ms, signature: sk.sign(bytes).to_bytes().to_vec() }
    }

    /// **A field signed over its RFC 8785 form verifies** (#933), and a tampered one does not. Seen failing first on
    /// 549b7a6b, where `verify` rebuilt only `serde_json`'s tuple.
    #[test]
    fn a_field_signed_over_its_jcs_form_verifies() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let pk = sk.verifying_key().to_bytes();
        let f = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        assert!(f.verify(&pk), "a JCS-signed field did not verify");
        assert!(f.verify_any(&[[9u8; 32], pk]), "a JCS-signed field did not verify against the key set");
        let tampered = SignedField { value: json!({"b": 1e16, "a": 2.0, "c": 1e14}), ..f.clone() };
        assert!(!tampered.verify(&pk), "a tampered JCS-signed field verified");
        let restamped = SignedField { issued_at_ms: 8, ..f };
        assert!(!restamped.verify(&pk), "a JCS-signed field verified under another stamp");
    }

    /// **A field signed over the legacy form still verifies, once, and is counted** (#933) — what `publish_field` signs
    /// in this release, and 2.44 did. Seen failing with the legacy branch of `candidate_forms` planted out.
    #[test]
    fn a_field_signed_over_the_legacy_form_still_verifies_and_is_counted() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let pk = sk.verifying_key().to_bytes();
        let legacy = SignedField::canonical_legacy("load", &divergent_value(), 7);
        assert_ne!(legacy, DIVERGENT_FIELD_JCS.as_bytes());
        let f = field_signed_over(&sk, divergent_value(), 7, &legacy);
        let before = crate::thread_legacy_counts();
        assert_eq!(f.verified_form_any(&[[9u8; 32], pk]), Some(FactsForm::Legacy), "a legacy-signed field did not verify");
        assert_eq!(crate::thread_legacy_counts()[2], before[2] + 1, "counted once, not once per key tried");
        let jcs = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        assert_eq!(jcs.verified_form_any(&[pk]), Some(FactsForm::Jcs));
    }

    /// **A forged field fails under both forms, and a swapped integer beyond 2^53 under JCS** (#933). The swap is a
    /// guard, seen failing with `canonical_json_exact` planted to `canonical_json`.
    #[test]
    fn a_forged_field_fails_under_both_forms() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let other = ed25519_dalek::SigningKey::from_bytes(&[0x08; 32]).verifying_key().to_bytes();
        let jcs = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        let legacy = field_signed_over(&sk, divergent_value(), 7, &SignedField::canonical_legacy("load", &divergent_value(), 7));
        assert_eq!(jcs.verified_form_any(&[other]), None);
        assert_eq!(legacy.verified_form_any(&[other]), None);
        assert_eq!(jcs.verified_form_any(&[]), None, "an empty key set verifies nothing");
        let swapped = field_signed_over(&sk, json!(9007199254740993u64), 7, br#"{"f":"load","t":7,"v":9007199254740992}"#);
        assert!(!swapped.verify(&sk.verifying_key().to_bytes()), "a JCS signature verified a swapped integer");
    }

    /// **A signed integer rewritten as a float is read as the integer that was signed** (#933's review, M1). RFC 8785
    /// writes `2` and `2.0` alike, so a member that rewrites a field the owner signed as `2` to `2.0`, keeping the
    /// signature, still verifies over JCS; a reader that handed back the value as presented gave `2.0`, where `as_u64`
    /// is `None`. The reader acts on the bytes that verified. Seen failing first on 27eb7fb3: read `2.0`.
    #[tokio::test]
    async fn a_signed_integer_rewritten_as_a_float_is_read_as_the_integer() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-m1-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let issued_at_ms = now_ms();
        let signed = format!(r#"{{"f":"slots","t":{issued_at_ms},"v":{{"n":2,"zero":0}}}}"#);
        let sig = agent.sign_with_identity(signed.as_bytes()).expect("a tls identity");
        let rewritten = SignedField { field: "slots".into(), value: json!({"n": 2.0, "zero": -0.0}), issued_at_ms, signature: sig.to_vec() };
        let _ = agent.kv().set(field_key(&me, "slots"), rewritten.encode());
        let read = read_verified_fields(&agent, &me, 60_000).get("slots").cloned();
        let board = domain_facts(&agent, 60_000);
        let served = board.iter().find(|n| n.node == me).and_then(|n| n.fields.iter().find(|f| f.field == "slots").map(|f| f.value.clone()));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let read = read.expect("the field verifies");
        assert_eq!(read["n"].as_u64(), Some(2), "read the rewritten float, not the signed integer: {read}");
        assert_eq!(read["zero"].as_u64(), Some(0), "read the rewritten -0.0: {read}");
        let served = served.expect("on the board");
        assert_eq!(served["n"].as_u64(), Some(2), "the board served the rewritten float: {served}");
    }

    /// **A signed integer beyond 2^53 rewritten as a float is read as the integer** (#933's review, round 2). The owner
    /// legacy-signs the u64 `10000000000000000000`; a member presents `1e19`, whose JCS bytes are the same, so it
    /// verifies as JCS. The reader parses the verified bytes as they are — the integer, the only reading a legacy signer
    /// can have meant — and the board serves that, which a 2.44 puller verifies too. Seen failing first on 752a9120,
    /// where the JCS read-back turned it into a float.
    #[tokio::test]
    async fn a_signed_large_integer_rewritten_as_a_float_is_read_as_the_integer() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-r2-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let issued_at_ms = now_ms();
        let signed = format!(r#"{{"f":"big","t":{issued_at_ms},"v":10000000000000000000}}"#);
        let sig = agent.sign_with_identity(signed.as_bytes()).expect("a tls identity");
        let rewritten = SignedField { field: "big".into(), value: json!(1e19), issued_at_ms, signature: sig.to_vec() };
        let _ = agent.kv().set(field_key(&me, "big"), rewritten.encode());
        let read = read_verified_fields(&agent, &me, 60_000).get("big").cloned();
        let board = domain_facts(&agent, 60_000);
        let served = board.iter().find(|n| n.node == me).and_then(|n| n.fields.iter().find(|f| f.field == "big").cloned());
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let read = read.expect("the field verifies");
        assert_eq!(read.as_u64(), Some(10_000_000_000_000_000_000), "read the rewritten float, not the signed integer: {read}");
        let served = served.expect("on the board");
        assert_eq!(served.value.as_u64(), Some(10_000_000_000_000_000_000), "the board served the rewritten float");
        assert_eq!(
            SignedField::canonical_legacy("big", &served.value, issued_at_ms),
            signed.as_bytes(),
            "what the board serves is the integer a 2.44 puller verifies"
        );
    }

    /// **A JCS-signed field is read and served** (#933): `read_verified_fields` and the domain board (`domain_facts`)
    /// keep a field the node signed over its RFC 8785 form. Seen failing first on 549b7a6b: both dropped it as forged.
    #[tokio::test]
    async fn a_jcs_signed_field_is_read_and_on_the_board() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-jcs-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let issued_at_ms = now_ms();
        let jcs = format!(r#"{{"f":"load","t":{issued_at_ms},"v":{{"a":2,"b":10000000000000000,"c":1000000000000000}}}}"#);
        let sig = agent.sign_with_identity(jcs.as_bytes()).expect("a tls identity");
        let sf = SignedField { field: "load".into(), value: divergent_value(), issued_at_ms, signature: sig.to_vec() };
        let _ = agent.kv().set(field_key(&me, "load"), sf.encode());
        let read = read_verified_fields(&agent, &me, 60_000).get("load").cloned();
        let board = domain_facts(&agent, 60_000);
        let on_board = board.iter().find(|n| n.node == me).is_some_and(|n| n.fields.iter().any(|f| f.field == "load"));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        // Read as the verified bytes say (#933's review): the integers JCS wrote.
        assert_eq!(read, Some(json!({"a": 2, "b": 10_000_000_000_000_000u64, "c": 1_000_000_000_000_000u64})), "read_verified_fields dropped a JCS-signed field");
        assert!(on_board, "the domain board dropped a JCS-signed field");
    }

    #[tokio::test]
    async fn per_field_merge_lww_and_forgery_rejection() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-1-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;

        // Two distinct fields both survive (different keys — no conflict).
        assert!(publish_field(&agent, "status", json!("ready")));
        assert!(publish_field(&agent, "region", json!("eu-west")));
        let fields = read_verified_fields(&agent, &me, 60_000);
        assert_eq!(fields.get("status"), Some(&json!("ready")));
        assert_eq!(fields.get("region"), Some(&json!("eu-west")));

        // Same-field update supersedes (LWW newest wins).
        tokio::time::sleep(Duration::from_millis(2)).await;
        assert!(publish_field(&agent, "status", json!("draining")));
        assert_eq!(read_verified_fields(&agent, &me, 60_000).get("status"), Some(&json!("draining")));

        // A forged field (direct KV write, no valid signature) is LWW-accepted by the substrate
        // (detection-not-prevention) but read_verified_fields drops it.
        let forged = SignedField {
            field: "status".into(),
            value: json!("HACKED"),
            issued_at_ms: now_ms() + 1_000_000, // even "newer"
            signature: vec![0u8; 64],
        };
        let _ = agent.kv().set(field_key(&me, "status"), forged.encode());
        assert_ne!(
            read_verified_fields(&agent, &me, 60_000).get("status"),
            Some(&json!("HACKED")),
            "a forged field never reads back as verified"
        );

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// **A field signed by a key written into the raw identity entry does not verify** (post-360 plan
    /// row Q). This crate verified against the raw `sys/identity/{node}` value, which any member can
    /// write and which knows nothing of revocation; it reads the node's trusted keys now. Seen failing
    /// first on e5c2c27e: "a key written into the raw identity entry signed a verified field".
    #[tokio::test]
    async fn a_field_signed_by_a_key_written_into_the_raw_identity_does_not_verify() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-raw-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let intruder = ed25519_dalek::SigningKey::from_bytes(&[0x3c; 32]);
        let current = agent.identity_public_key().unwrap();
        let _ = agent.kv().set(format!("sys/identity/{me}"), [intruder.verifying_key().to_bytes(), current].concat());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let issued_at_ms = now_ms();
        let value = json!("intruder");
        let canonical = SignedField::canonical_legacy("owner", &value, issued_at_ms);
        let signature = {
            use ed25519_dalek::Signer;
            intruder.sign(&canonical).to_bytes().to_vec()
        };
        let forged = SignedField { field: "owner".into(), value, issued_at_ms, signature };
        let _ = agent.kv().set(field_key(&me, "owner"), forged.encode());
        let verified = read_verified_fields(&agent, &me, 60_000).get("owner").cloned();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(verified, None, "a key written into the raw identity entry signed a verified field");
    }

    #[tokio::test]
    async fn intra_domain_field_gossips_and_verifies_cross_node() {
        // A publishes a field; B reads + verifies it after intra-domain gossip — the PUSH path.
        // Both share a cert_dir so mTLS peering succeeds (shared auto-CA).
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-2-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (a, a_port) = tls_agent(None, &cert_dir).await;
        let (b, _b_port) = tls_agent(Some(a_port), &cert_dir).await;
        let a_id = a.node_id().to_string();

        assert!(publish_field(&a, "model", json!("acme-1")));

        // B catches up via gossip/anti-entropy: A's identity + A's facts field.
        let mut seen = None;
        for _ in 0..200 {
            let fields = read_verified_fields(&b, &a_id, 120_000);
            if let Some(v) = fields.get("model") {
                seen = Some(v.clone());
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(seen, Some(json!("acme-1")), "B verifies A's field cross-node");

        a.shutdown_with_timeout(Duration::from_secs(5)).await;
        b.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[tokio::test]
    async fn field_signed_before_rotation_still_verifies_after_rotation() {
        // The retained-key-set gap (Run-26 fix): a field signed by the OLD identity key must still
        // read back as verified after the node rotates its identity, because `sys/identity/{node}`
        // retains `new ‖ old` and verification tries the whole set. Without the fix, only the
        // current key is tried and the pre-rotation field silently vanishes from the board.
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-rot-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;

        // Publish a field under the original identity key.
        assert!(publish_field(&agent, "model", json!("acme-1")));
        assert_eq!(
            read_verified_fields(&agent, &me, 120_000).get("model"),
            Some(&json!("acme-1")),
            "field verifies under the original key"
        );
        let old_key = agent.identity_public_key().unwrap();

        // Rotate the identity. `sys/identity/{me}` becomes `new ‖ old`; the field is NOT republished.
        let new_key = agent
            .rotate_identity(Duration::from_millis(50))
            .await
            .expect("rotation succeeds");
        assert_ne!(new_key, old_key, "rotation produced a fresh key");

        // The history entry now carries both keys (current first).
        let keys = peer_identity_keys(&agent, &me);
        assert!(keys.contains(&new_key) && keys.contains(&old_key), "both keys trusted after a rotation");

        // The pre-rotation field (still signed by the old key) must still verify against the set.
        assert_eq!(
            read_verified_fields(&agent, &me, 120_000).get("model"),
            Some(&json!("acme-1")),
            "old-key-signed field survives the rotation via the retained key set"
        );
        // And it appears on the assembled board, advertised under the *current* key.
        let board = domain_facts(&agent, 120_000);
        let entry = board.iter().find(|n| n.node == me).expect("node on the board");
        use base64::Engine as _;
        let advertised: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(&entry.public_key_b64).unwrap().try_into().unwrap();
        assert_eq!(advertised, new_key, "board advertises the current key");
        assert!(entry.fields.iter().any(|f| f.field == "model"), "field present on the board");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[tokio::test]
    async fn domain_facts_assembles_verified_per_node_board() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-3-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;

        assert!(publish_field(&agent, "model", json!("acme-1")));
        assert!(publish_field(&agent, "region", json!("eu")));
        // A forged field must not appear on the board.
        let forged = SignedField {
            field: "evil".into(), value: json!("x"),
            issued_at_ms: now_ms(), signature: vec![0u8; 64],
        };
        let _ = agent.kv().set(field_key(&me, "evil"), forged.encode());

        let board = domain_facts(&agent, 60_000);
        let entry = board.iter().find(|n| n.node == me).expect("this node on the board");
        let names: Vec<&str> = entry.fields.iter().map(|f| f.field.as_str()).collect();
        assert!(names.contains(&"model") && names.contains(&"region"), "verified fields present");
        assert!(!names.contains(&"evil"), "forged field excluded from the board");
        // Each served field verifies against the published key.
        use base64::Engine as _;
        let pk: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(&entry.public_key_b64).unwrap().try_into().unwrap();
        assert!(entry.fields.iter().all(|f| f.verify(&pk)), "every board field verifies");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}
