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

use crate::{candidate_forms, count_unsafe, first_verified, jcs_canonical, legacy_canonical, FactsForm, FactsSignError, Unsafe};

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
#[non_exhaustive]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SignedField {
    pub field:        String,
    pub value:        Value,
    pub issued_at_ms: u64,
    /// 64-byte Ed25519 signature over the canonical bytes of the tuple `{"f","t","v"}` by the node identity, in either
    /// form ([`FactsForm`]); [`try_publish_field`] signs the legacy form here, for a reader on 2.45 or older. Empty when
    /// the record has none, or a malformed one, so this release reads a field signed over JCS alone.
    #[serde(default, deserialize_with = "absent_if_malformed")]
    pub signature:    Vec<u8>,
    /// The same over the RFC 8785 form, tried first (#1104). An older reader ignores the member; `None` on a field an
    /// older node signed, or an older node's board relayed. A malformed one is read as absent, as on the edge document,
    /// so it does not cost a reader the field its first signature covers.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "absent_if_malformed")]
    pub signature_jcs: Option<Vec<u8>>,
}

fn absent_if_malformed<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).unwrap_or_default())
}

impl SignedField {
    /// A field with one signature, in either form. A field pulled from the domain board is deserialized instead, which
    /// keeps both.
    pub fn new(field: impl Into<String>, value: Value, issued_at_ms: u64, signature: Vec<u8>) -> Self {
        Self { field: field.into(), value, issued_at_ms, signature, signature_jcs: None }
    }

    /// The tuple a field's signature covers.
    fn tuple(field: &str, value: &Value, issued_at_ms: u64) -> Value {
        json!({ "f": field, "t": issued_at_ms, "v": value })
    }

    /// The legacy-form bytes, signed beside the JCS form for one release: deterministic (sorted-key) `serde_json` of the tuple.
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
    /// It equals `value` except where two values share the form's bytes: JCS writes `2` and `2.0` alike, so a field
    /// verified over its JCS form reads back `2` for either. `None` if no signature verifies.
    pub fn verified_value(&self, pubkeys: &[[u8; 32]]) -> Option<(FactsForm, Value)> {
        let (form, bytes) = self.verified_bytes_any(pubkeys)?;
        let mut tuple = crate::parse_verified(&bytes)?;
        Some((form, tuple.get_mut("v")?.take()))
    }

    fn verified_bytes_any(&self, pubkeys: &[[u8; 32]]) -> Option<(FactsForm, Vec<u8>)> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let keys: Vec<VerifyingKey> = pubkeys.iter().filter_map(|pk| VerifyingKey::from_bytes(pk).ok()).collect();
        if keys.is_empty() {
            return None;
        }
        let signature = |b: &[u8]| Some(Signature::from_bytes(&<[u8; 64]>::try_from(b).ok()?));
        let sig = signature(&self.signature);
        let jcs = self.signature_jcs.as_deref().and_then(signature);
        let over = |sig: &Option<Signature>, bytes: &[u8]| sig.as_ref().is_some_and(|s| keys.iter().any(|vk| vk.verify(bytes, s).is_ok()));
        first_verified(Self::candidate_forms(&self.field, &self.value, self.issued_at_ms), "field",
            |bytes| over(&jcs, bytes), |bytes| over(&sig, bytes))
    }

    /// Whether the first signature verifies over the **legacy** bytes of `value` as held — all a reader on 2.44 tries.
    /// Not counted: it asks what an older puller could verify, and reads nothing.
    fn verifies_for_an_older_reader(&self, pubkeys: &[[u8; 32]]) -> bool {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let Ok(sig) = <[u8; 64]>::try_from(self.signature.as_slice()) else { return false };
        let bytes = Self::canonical_legacy(&self.field, &self.value, self.issued_at_ms);
        pubkeys.iter().filter_map(|pk| VerifyingKey::from_bytes(pk).ok()).any(|vk| vk.verify(&bytes, &Signature::from_bytes(&sig)).is_ok())
    }

    /// The field as the domain board serves it, or `None` if it does not verify. Where the legacy signature covers the
    /// value as stored, that value: the legacy form binds it exactly, and the value the JCS bytes say (`2` for a signed
    /// `2.0`) would no longer verify for a puller that reads only the legacy signature. Otherwise the value parsed from
    /// the bytes that verified, so a member's rewrite is not served (#933's review).
    fn served(self, pubkeys: &[[u8; 32]]) -> Option<Self> {
        let (_, value) = self.verified_value(pubkeys)?;
        if self.verifies_for_an_older_reader(pubkeys) { Some(self) } else { Some(Self { value, ..self }) }
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        serde_json::from_slice(bytes).ok()
    }
}

/// Publish (or update) one self-signed AgentFacts `field` for **this** node. Writes
/// `facts/{self}/{field}` — gossiped like any KV value, LWW-merged by HLC. Updating the same field again supersedes it
/// (newest HLC wins); distinct fields never conflict. `Ok` says it was queued for gossip; an entry already there with a newer stamp still wins. See
/// [`FactsSignError::NotQueued`] for what the other answer leaves. Signed over both forms ([`FactsForm`]), so a reader on 2.45 or
/// older verifies it too (#1104). A value holding a number of magnitude 2^53 or more is refused
/// ([`FactsSignError::UnsafeNumber`]) and nothing is written: only its owner can say how it should be sent, usually as
/// a string.
pub fn try_publish_field(agent: &GossipAgent, field: &str, value: Value) -> Result<(), FactsSignError> {
    let issued_at_ms = now_ms();
    let Some(jcs) = jcs_canonical(&SignedField::tuple(field, &value, issued_at_ms)) else {
        count_unsafe(Unsafe::FieldRefused);
        return Err(FactsSignError::UnsafeNumber);
    };
    let sign = |bytes: &[u8]| agent.sign_with_identity(bytes).map(|s| s.to_vec()).ok_or(FactsSignError::NoIdentity);
    let signature = sign(&SignedField::canonical_legacy(field, &value, issued_at_ms))?;
    let signature_jcs = Some(sign(&jcs)?);
    let sf = SignedField { field: field.to_string(), value, issued_at_ms, signature, signature_jcs };
    if agent.kv().set(field_key(&agent.node_id().to_string(), field), sf.encode()) { Ok(()) } else { Err(FactsSignError::NotQueued) }
}

/// [`try_publish_field`], with every refusal read as `false`.
#[deprecated(since = "2.46.0", note = "use try_publish_field, which says why a field was not published")]
pub fn publish_field(agent: &GossipAgent, field: &str, value: Value) -> bool {
    try_publish_field(agent, field, value).is_ok()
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
        let verified: Vec<SignedField> = fields.into_iter().filter_map(|sf| sf.served(&keys)).collect();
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
        json!({"b": 9e15, "a": 2.0, "c": 1e15})
    }
    const DIVERGENT_FIELD_JCS: &str = r#"{"f":"load","t":7,"v":{"a":2,"b":9000000000000000,"c":1000000000000000}}"#;

    fn field_signed_over(sk: &ed25519_dalek::SigningKey, value: Value, issued_at_ms: u64, bytes: &[u8]) -> SignedField {
        use ed25519_dalek::Signer;
        SignedField { field: "load".into(), value, issued_at_ms, signature: sk.sign(bytes).to_bytes().to_vec(), signature_jcs: None }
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
        let tampered = SignedField { value: json!({"b": 9e15, "a": 2.0, "c": 1e14}), ..f.clone() };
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
        let rewritten = SignedField { field: "slots".into(), value: json!({"n": 2.0, "zero": -0.0}), issued_at_ms, signature: sig.to_vec(), signature_jcs: None };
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

    /// **A legacy-signed integer beyond 2^53 reads back exactly, and rewritten as a float it is absent** (#1104). The
    /// owner on 2.45 signs the u64 `10000000000000000000`. JCS writes `1e19` in the same bytes, so a member's `1e19`
    /// verified as JCS until this release; a number of that magnitude has no JCS form now, and the rewrite reads as a
    /// forged field does. Seen failing first against 2.45's `candidate_forms`: the rewrite verified.
    #[test]
    fn a_legacy_signed_large_integer_reads_exactly_and_its_float_rewrite_is_absent() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let signed = field_signed_over(&sk, json!(10_000_000_000_000_000_000u64), 7, br#"{"f":"load","t":7,"v":10000000000000000000}"#);
        assert_eq!(signed.verified_value(&keys), Some((FactsForm::Legacy, json!(10_000_000_000_000_000_000u64))));
        let rewritten = SignedField { value: json!(1e19), ..signed };
        assert_eq!(rewritten.verified_value(&keys), None, "a float rewrite of a signed integer verified");
    }

    fn dual(sk: &ed25519_dalek::SigningKey, value: Value) -> SignedField {
        use ed25519_dalek::Signer;
        let legacy = SignedField::canonical_legacy("load", &value, 7);
        let jcs = jcs_canonical(&SignedField::tuple("load", &value, 7)).expect("signable");
        SignedField { signature_jcs: Some(sk.sign(&jcs).to_bytes().to_vec()), ..field_signed_over(sk, value, 7, &legacy) }
    }

    /// **A field signed twice verifies over JCS and is not counted; each signature alone still does** (#1104). A reader
    /// on 2.45 or older drops `signature_jcs` when it decodes, and verifies what is left.
    #[test]
    fn a_dual_signed_field_verifies_over_jcs_and_for_an_older_reader() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let f = dual(&sk, divergent_value());
        let before = crate::thread_legacy_counts();
        assert_eq!(f.verified_form_any(&keys), Some(FactsForm::Jcs));
        assert_eq!(crate::thread_legacy_counts(), before, "a dual-signed field was counted as legacy");
        let older = SignedField { signature_jcs: None, ..SignedField::decode(&f.encode()).unwrap() };
        assert_eq!(older.verified_form_any(&keys), Some(FactsForm::Legacy));
        let jcs_only = SignedField { signature: Vec::new(), ..f.clone() };
        assert_eq!(jcs_only.verified_form_any(&keys), Some(FactsForm::Jcs), "the JCS signature does not stand alone");
        // Each signature covers its own form of this value and nothing else.
        let tampered = SignedField { value: json!({"b": 9e15, "a": 3.0, "c": 1e15}), ..f.clone() };
        assert_eq!(tampered.verified_form_any(&keys), None);
        let crossed = SignedField { signature_jcs: dual(&sk, json!("other")).signature_jcs, signature: vec![0; 64], ..f };
        assert_eq!(crossed.verified_form_any(&keys), None, "another value's JCS signature verified this one");
        // On the wire: no JCS signature (an older signer), no legacy one (a later signer), a malformed JCS one.
        let wire = |edit: fn(&mut serde_json::Map<String, Value>)| {
            let mut v: Value = serde_json::from_slice(&dual(&sk, divergent_value()).encode()).unwrap();
            edit(v.as_object_mut().unwrap());
            SignedField::decode(&serde_json::to_vec(&v).unwrap()).expect("decodes").verified_form_any(&keys)
        };
        assert_eq!(wire(|m| { m.remove("signature_jcs"); }), Some(FactsForm::Legacy), "an older signer's field");
        assert_eq!(wire(|m| { m.remove("signature"); }), Some(FactsForm::Jcs), "a JCS-only field");
        assert_eq!(wire(|m| { m.insert("signature".into(), json!(null)); }), Some(FactsForm::Jcs), "a JCS-only field with a null member");
        assert_eq!(wire(|m| { m.insert("signature".into(), json!("x")); }), Some(FactsForm::Jcs), "a JCS-only field with a malformed member");
        assert_eq!(wire(|m| { m.remove("signature"); m.remove("signature_jcs"); }), None, "a field with no signature verified");
        for bad in [|m: &mut serde_json::Map<String, Value>| { m.insert("signature_jcs".into(), json!("x")); },
                    |m: &mut serde_json::Map<String, Value>| { m.insert("signature_jcs".into(), json!([256])); },
                    |m: &mut serde_json::Map<String, Value>| { m.insert("signature_jcs".into(), json!(null)); }] {
            assert_eq!(wire(bad), Some(FactsForm::Legacy), "a malformed JCS signature cost the reader the field");
        }
    }

    /// **What the board serves still verifies for a puller that reads only the legacy signature** (#1104). The JCS bytes
    /// of a signed `2.0` say `2`, whose legacy bytes are not the signed ones, so serving the parsed value would leave a
    /// 2.44 puller with a field it drops. A member's rewrite (`2.0` stored as `2`) is served as the verified bytes say.
    #[test]
    fn the_board_serves_a_value_the_legacy_signature_covers() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let f = dual(&sk, divergent_value());
        let served = f.clone().served(&keys).expect("verifies");
        assert!(served.verifies_for_an_older_reader(&keys), "a 2.44 puller drops what the board served: {served:?}");
        assert_eq!(served.verified_form_any(&keys), Some(FactsForm::Jcs));
        let rewritten = SignedField { value: json!({"b": 9e15, "a": 2, "c": 1e15}), ..f };
        let served = rewritten.served(&keys).expect("verifies over JCS");
        assert_eq!(served.value, json!({"a": 2, "b": 9_000_000_000_000_000u64, "c": 1_000_000_000_000_000u64}));
        assert_eq!(field_signed_over(&sk, json!(1), 7, b"other").served(&keys), None, "a forged field was served");
    }

    /// **`try_publish_field` signs both forms, and refuses a number it cannot bind, by name and counted** (#1104).
    #[tokio::test]
    async fn publishing_signs_both_forms_and_refuses_an_unsafe_number() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-dual-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let published = try_publish_field(&agent, "load", divergent_value());
        let stored = agent.kv().get(&field_key(&me, "load")).and_then(|b| SignedField::decode(&b));
        let board = domain_facts(&agent, 60_000);
        let served = board.iter().find(|n| n.node == me).and_then(|n| n.fields.iter().find(|f| f.field == "load").cloned());
        let before = crate::thread_unsafe_counts();
        let refused = [json!(u64::MAX), json!(1e16), json!({"a": [-9007199254740992i64]})].map(|v| try_publish_field(&agent, "big", v));
        let after = crate::thread_unsafe_counts();
        let written = agent.kv().get(&field_key(&me, "big"));
        let as_text = try_publish_field(&agent, "big", json!("18446744073709551615"));
        let keys = [agent.identity_public_key().unwrap()];
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(published, Ok(()));
        let stored = stored.expect("stored");
        assert_eq!(stored.verified_form_any(&keys), Some(FactsForm::Jcs));
        assert!(stored.verifies_for_an_older_reader(&keys), "a 2.44 reader drops what this node signs");
        assert!(served.expect("on the board").verifies_for_an_older_reader(&keys), "a 2.44 puller drops what the board serves");
        assert_eq!(refused, [Err(FactsSignError::UnsafeNumber); 3]);
        assert_eq!(after[0], before[0] + 3, "refusals not counted");
        assert!(written.is_none(), "a refused field was written");
        assert_eq!(as_text, Ok(()));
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
        let jcs = format!(r#"{{"f":"load","t":{issued_at_ms},"v":{{"a":2,"b":9000000000000000,"c":1000000000000000}}}}"#);
        let sig = agent.sign_with_identity(jcs.as_bytes()).expect("a tls identity");
        let sf = SignedField { field: "load".into(), value: divergent_value(), issued_at_ms, signature: sig.to_vec(), signature_jcs: None };
        let _ = agent.kv().set(field_key(&me, "load"), sf.encode());
        let read = read_verified_fields(&agent, &me, 60_000).get("load").cloned();
        let board = domain_facts(&agent, 60_000);
        let on_board = board.iter().find(|n| n.node == me).is_some_and(|n| n.fields.iter().any(|f| f.field == "load"));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        // Read as the verified bytes say (#933's review): the integers JCS wrote.
        assert_eq!(read, Some(json!({"a": 2, "b": 9_000_000_000_000_000u64, "c": 1_000_000_000_000_000u64})), "read_verified_fields dropped a JCS-signed field");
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
        try_publish_field(&agent, "status", json!("ready")).unwrap();
        try_publish_field(&agent, "region", json!("eu-west")).unwrap();
        let fields = read_verified_fields(&agent, &me, 60_000);
        assert_eq!(fields.get("status"), Some(&json!("ready")));
        assert_eq!(fields.get("region"), Some(&json!("eu-west")));

        // Same-field update supersedes (LWW newest wins).
        tokio::time::sleep(Duration::from_millis(2)).await;
        try_publish_field(&agent, "status", json!("draining")).unwrap();
        assert_eq!(read_verified_fields(&agent, &me, 60_000).get("status"), Some(&json!("draining")));

        // A forged field (direct KV write, no valid signature) is LWW-accepted by the substrate
        // (detection-not-prevention) but read_verified_fields drops it.
        let forged = SignedField {
            field: "status".into(),
            value: json!("HACKED"),
            issued_at_ms: now_ms() + 1_000_000, // even "newer"
            signature: vec![0u8; 64], signature_jcs: None,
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
        let forged = SignedField { field: "owner".into(), value, issued_at_ms, signature, signature_jcs: None };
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

        try_publish_field(&a, "model", json!("acme-1")).unwrap();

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
        try_publish_field(&agent, "model", json!("acme-1")).unwrap();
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

        try_publish_field(&agent, "model", json!("acme-1")).unwrap();
        try_publish_field(&agent, "region", json!("eu")).unwrap();
        // A forged field must not appear on the board.
        let forged = SignedField {
            field: "evil".into(), value: json!("x"),
            issued_at_ms: now_ms(), signature: vec![0u8; 64], signature_jcs: None,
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
