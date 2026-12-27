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

use mycelium::sig::{self, domain, FleetId, OriginFleet, PublicKey};
use mycelium::{GossipAgent, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{count_refused, count_unsafe, fleet_of, jcs_canonical, parses_back, FactsRefused, FactsSignError, Refused, Unsafe};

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

/// One independently-signed AgentFacts field — the unit of CRDT merge. The signature is the node identity's, in the
/// signing envelope ([`mycelium::sig`]) as a `facts/field` of the fleet the field states, and covers the field's name, its
/// node, its time and its value, so a reader can verify each field on its own (no whole-document signature to break under
/// field-level merge).
#[non_exhaustive]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SignedField {
    pub field:        String,
    pub value:        Value,
    pub issued_at_ms: u64,
    /// The node whose field this is, as its node id is written.
    pub node:         String,
    /// The id of the fleet the signer says it is of, 64 lowercase hex digits; the signature covers it.
    pub fleet:        String,
    /// Over the RFC 8785 bytes of `{"f": field, "n": node, "t": issued_at_ms, "v": value}`.
    pub signature:    sig::Signature,
}

impl SignedField {
    /// A field from the JSON a domain board served, for a puller to [verify](Self::verified_as_stated). Refused, saying what to do,
    /// when it is not one or is in the form a 2.x node signs; counted ([`refused_records`](crate::refused_records)).
    pub fn from_served(body: &Value) -> Result<Self, FactsRefused> {
        let old = body.is_object() && body.get("fleet").is_none() && body.get("node").is_none();
        Self::deserialize(body)
            .map_err(|_| if old { FactsRefused::NotThisForm } else { FactsRefused::Malformed })
            .inspect_err(|why| count_refused(Refused::Field, *why))
    }

    /// What a field's signature covers.
    fn tuple(node: &str, field: &str, value: &Value, issued_at_ms: u64) -> Value {
        json!({ "f": field, "n": node, "t": issued_at_ms, "v": value })
    }

    /// The value of this field **of `node`**, if one of `pubkeys` signed it **in the fleet the field states**: for a puller
    /// outside the fleet, which has the entry's `node` and `public_key_b64` from the domain board. Counted if refused
    /// ([`refused_records`](crate::refused_records)).
    ///
    /// **It says that a holder of that key signed this, and no more.** Whoever makes a key can write any node and any fleet, so
    /// a reader that must know whose field this is passes the key its operator gave it, not the one beside the field. A reader
    /// inside a fleet uses [`verified_in`](Self::verified_in).
    ///
    /// The value is the one parsed from the bytes the signature covers (#933's review). It equals `value` except where two
    /// values share those bytes: JCS writes `2` and `2.0` alike, so a field reads back `2` for either.
    pub fn verified_as_stated(&self, node: &str, pubkeys: &[[u8; 32]]) -> Result<Value, FactsRefused> {
        let keys: Vec<PublicKey> = pubkeys.iter().filter_map(|k| PublicKey::from_bytes(sig::Suite::Ed25519, k).ok()).collect();
        self.judged(&keys, || self.check(node, &keys))
    }

    /// The value of this field, if it is the field `name` of `node` **in the reader's `own` fleet**, signed by one of `keys`,
    /// which the reader trusts for that node ([`GossipAgent::trusted_public_keys`]). `node` and `name` are from the key it was
    /// stored under, `facts/{node}/{name}`. What [`read_verified_fields`] and [`domain_facts`] ask of each field; the value and
    /// the count are as [`verified_as_stated`](Self::verified_as_stated)'s.
    pub fn verified_in(&self, own: &FleetId, node: &str, name: &str, keys: &[PublicKey]) -> Result<Value, FactsRefused> {
        self.judged(keys, || {
            if fleet_of(&self.fleet) != Some(*own) {
                return Err(FactsRefused::AnotherFleet);
            }
            if self.field != name {
                return Err(FactsRefused::AnotherField);
            }
            self.check(node, keys)
        })
    }

    /// What `check` answers, a refusal counted. With no usable key there is nothing to judge the field against, so that is not.
    fn judged(&self, keys: &[PublicKey], check: impl FnOnce() -> Result<Value, FactsRefused>) -> Result<Value, FactsRefused> {
        if keys.is_empty() {
            return Err(FactsRefused::Signature(sig::Refusal::NoKey));
        }
        check().inspect_err(|why| count_refused(Refused::Field, *why))
    }

    fn check(&self, node: &str, keys: &[PublicKey]) -> Result<Value, FactsRefused> {
        if self.node != node {
            return Err(FactsRefused::AnotherNode);
        }
        let fleet = fleet_of(&self.fleet).ok_or(FactsRefused::Malformed)?;
        let bytes = jcs_canonical(&Self::tuple(&self.node, &self.field, &self.value, self.issued_at_ms)).ok_or(FactsRefused::UnsafeNumber)?;
        sig::verify(&domain::FACTS_FIELD, OriginFleet(fleet), keys, &bytes, &self.signature).map_err(FactsRefused::Signature)?;
        let mut tuple: Value = serde_json::from_slice(&bytes).map_err(|_| FactsRefused::TooDeep)?;
        Ok(tuple["v"].take())
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// The record at a `facts/` key, or `None`, counted, if the bytes are not one.
    fn decode(bytes: &[u8]) -> Option<Self> {
        match serde_json::from_slice::<Value>(bytes) {
            Ok(body) => Self::from_served(&body).ok(),
            Err(_) => {
                count_refused(Refused::Field, FactsRefused::Malformed);
                None
            }
        }
    }
}

/// Would a puller of the domain board parse a board carrying this value? One it could not would cost it every
/// other node's fields too.
fn fits_the_board(value: &Value) -> bool {
    parses_back(&json!({ "nodes": [{ "fields": [{ "value": value }] }] }))
}

/// Publish (or update) one self-signed AgentFacts `field` for **this** node. Writes
/// `facts/{self}/{field}` — gossiped like any KV value, LWW-merged by HLC. Updating the same field again supersedes it
/// (newest HLC wins); distinct fields never conflict. `Ok` says it was queued for gossip; an entry already there with a newer stamp still wins. See
/// [`FactsSignError::NotQueued`] for what the other answer leaves. Signed as this node's `facts/field`,
/// over RFC 8785 bytes. A value holding a number of magnitude 2^53 or more ([`FactsSignError::UnsafeNumber`]), or nested too deeply for
/// a reader to parse ([`FactsSignError::TooDeep`]), is refused and nothing is written: only its owner can say how it
/// should be sent, usually as a string.
pub fn try_publish_field(agent: &GossipAgent, field: &str, value: Value) -> Result<(), FactsSignError> {
    let (issued_at_ms, node) = (now_ms(), agent.node_id().to_string());
    let Some(jcs) = jcs_canonical(&SignedField::tuple(&node, field, &value, issued_at_ms)) else {
        count_unsafe(Unsafe::FieldRefused);
        return Err(FactsSignError::UnsafeNumber);
    };
    if !fits_the_board(&value) {
        count_unsafe(Unsafe::FieldRefused);
        return Err(FactsSignError::TooDeep);
    }
    let signature = agent.sign_origin(&domain::FACTS_FIELD, &jcs).ok_or(FactsSignError::NoIdentity)?;
    let fleet = agent.fleet_id().ok_or(FactsSignError::NoIdentity)?.to_string();
    let key = field_key(&node, field);
    let sf = SignedField { field: field.to_string(), value, issued_at_ms, node, fleet, signature };
    if agent.kv().set(key, sf.encode()) { Ok(()) } else { Err(FactsSignError::NotQueued) }
}

/// The verifying keys this node **trusts for `node` now** — `GossipAgent::trusted_public_keys`
/// (post-360 plan row Q): for a node with a certificate record, its anchored keys it has not
/// revoked; for a legacy node, its retained identity keys minus any revocation. Every verify path
/// tries the whole set, so a field signed before an identity rotation still verifies while the old
/// key is trusted. Never the raw `sys/identity/{node}` value, which any member can write and which
/// knows nothing of revocation. Empty for a node not yet learned, and for text that is not a node id as [`NodeId`]
/// writes it: `127.0.0.1:07946` parses to `127.0.0.1:7946`, whose fields are not at that path.
pub(crate) fn trusted_keys(agent: &GossipAgent, node: &str) -> Vec<PublicKey> {
    match node.parse() {
        Ok(n) if is_canonical(&n, node) => agent.trusted_public_keys(&n),
        _ => Vec::new(),
    }
}

/// Is `text` the one spelling of `node`, the one its own keys are written under?
fn is_canonical(node: &NodeId, text: &str) -> bool {
    node.as_str() == text
}

/// Read and **verify** `node`'s published AgentFacts fields from the local gossip view, returning
/// the merged `{field: value}` map. Drops any field whose signature does not verify against the
/// node's identity key, that is another node's or another fleet's, that sits at a key other than the one its signed name gives,
/// or that is staler than `ttl_ms` (the evaporation/freshness convention) — so a forged `facts/{node}/…` write (LWW-accepted by the substrate, detection-not-prevention)
/// reads back as absent, counted ([`refused_records`](crate::refused_records)). `None`-key (identity not yet learned) yields an empty map.
pub fn read_verified_fields(agent: &GossipAgent, node: &str, ttl_ms: u64) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let keys = trusted_keys(agent, node);
    let Some(fleet) = agent.fleet_id().filter(|_| !keys.is_empty()) else { return out };
    let now = now_ms();
    let prefix = format!("{FACTS_PREFIX}{node}/");
    for (key, bytes) in agent.kv().scan_prefix(&prefix) {
        let Some(name) = key.strip_prefix(prefix.as_str()) else { continue };
        let Some(sf) = SignedField::decode(&bytes) else { continue };
        if now.saturating_sub(sf.issued_at_ms) > ttl_ms {
            continue; // stale
        }
        // The value parsed from the bytes that verified, not the value as stored (#933's review).
        if let Ok(value) = sf.verified_in(&fleet, node, name, &keys) {
            out.insert(sf.field, value);
        }
    }
    out
}

/// One node's slice of the domain-wide CRDT facts board: its identity key plus its **verified**,
/// fresh signed fields. A puller re-verifies each field as one of `node`'s, against `public_key_b64`
/// ([`SignedField::verified_as_stated`]).
/// **That `node` has this key is the serving node's word**: nothing signs the pairing.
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
/// yet known locally, and forged, misplaced or stale fields, are dropped, and so is a field nested too deeply for a puller
/// to parse the board with it. A field is served with the value its
/// verified bytes say, so a member's rewrite of a signed `2` to `2.0` is not passed on.
pub fn domain_facts(agent: &GossipAgent, ttl_ms: u64) -> Vec<NodeFacts> {
    domain_facts_under(agent, ttl_ms).0
}

/// The keys each node with facts was judged by, as [`trusted_keys`] gave them; none for a node this one does not know.
pub(crate) type JudgedBy = Vec<(String, Vec<PublicKey>)>;

/// [`domain_facts`], and the keys it judged them by: the board is as good as those.
pub(crate) fn domain_facts_under(agent: &GossipAgent, ttl_ms: u64) -> (Vec<NodeFacts>, JudgedBy) {
    use base64::Engine as _;
    let mut judged_by = Vec::new();
    let Some(fleet) = agent.fleet_id() else { return (Vec::new(), judged_by) };
    let now = now_ms();
    let mut by_node: BTreeMap<String, Vec<(String, SignedField)>> = BTreeMap::new();
    for (key, bytes) in agent.kv().scan_prefix(FACTS_PREFIX) {
        let Some(rest) = key.strip_prefix(FACTS_PREFIX) else { continue };
        // No node writes at a path that does not name one in its own spelling.
        let Some((node, name)) = rest.split_once('/').filter(|(node, _)| node.parse().is_ok_and(|n| is_canonical(&n, node))) else {
            count_refused(Refused::Field, FactsRefused::AnotherNode);
            continue;
        };
        let Some(sf) = SignedField::decode(&bytes) else { continue };
        if now.saturating_sub(sf.issued_at_ms) > ttl_ms {
            continue;
        }
        by_node.entry(node.to_string()).or_default().push((name.to_string(), sf));
    }
    let mut out = Vec::new();
    for (node, fields) in by_node {
        let keys = trusted_keys(agent, &node);
        judged_by.push((node.clone(), keys.clone()));
        // The published key is the node's *current* identity — first in its published history, if the
        // node trusts that key (the history is a plain KV value; only its order is read from it, never
        // which keys count) — else this node's own current key for itself, else any trusted key. Fields
        // are verified against the whole trusted set, so pre-rotation signatures still pass.
        let history_first = agent.kv().get(&format!("sys/identity/{node}"))
            .and_then(|b| (b.len() >= 32).then(|| <[u8; 32]>::try_from(&b[..32]).ok()).flatten())
            .filter(|k| keys.iter().any(|t| t.as_bytes() == k));
        let own = (agent.node_id().to_string() == node).then(|| agent.identity_public_key()).flatten();
        let Some(current) = history_first.or(own).map(Vec::from).or_else(|| keys.first().map(|k| k.as_bytes().to_vec())) else { continue };
        let verified: Vec<SignedField> = fields
            .into_iter()
            .filter_map(|(name, sf)| sf.verified_in(&fleet, &node, &name, &keys).ok().map(|value| SignedField { value, ..sf }))
            .filter(|sf| {
                let fits = fits_the_board(&sf.value);
                if !fits {
                    count_refused(Refused::Field, FactsRefused::TooDeep);
                }
                fits
            })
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
    (out, judged_by)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::GossipConfig;
    use std::sync::Arc;
    use std::time::Duration;

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    // Nodes that must peer over mTLS share one `cert_dir` (a shared auto-CA — separate dirs give
    // separate CAs and the handshake fails).
    async fn tls_agent(bootstrap: Option<u16>, cert_dir: &std::path::Path) -> (Arc<GossipAgent>, u16) {
        let port = alloc_port();
        (tls_agent_at(port, bootstrap, cert_dir).await, port)
    }

    async fn tls_agent_at(port: u16, bootstrap: Option<u16>, cert_dir: &std::path::Path) -> Arc<GossipAgent> {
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
        agent
    }

    /// **A field's signature does not verify as a document, nor a document's as a field**: the two are different kinds of
    /// record. Seen failing first on d05030a4f, where both were one Ed25519 signature over RFC 8785 bytes.
    #[tokio::test]
    async fn a_field_does_not_verify_as_a_document() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-kind-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        try_publish_field(&agent, "status", json!("ready")).unwrap();
        let sf = SignedField::decode(&agent.kv().get(&field_key(&me, "status")).expect("stored")).unwrap();
        let key = agent.identity_public_key().unwrap();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        use base64::Engine as _;
        let body = json!({
            "document": SignedField::tuple(&sf.node, &sf.field, &sf.value, sf.issued_at_ms), "domain": "facts/document", "fleet": sf.fleet,
            "public_key_b64": base64::engine::general_purpose::STANDARD.encode(key), "signature_b64": sf.signature,
        });
        let judged = |b: &Value| crate::SignedFacts::from_served(b).and_then(|f| f.verified_as_stated()).err().map(FactsRefused::code);
        assert_eq!(judged(&body), Some("signature"), "a field verified as a document");
        let mut said = body.clone();
        said["domain"] = json!("facts/field");
        assert_eq!(judged(&said), Some("another_kind"));
        // The other way: a node's signature on a document that has a field's shape.
        let signer = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let good = field_signed_over(&signer, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        let document = crate::tests::signed_over(0x07, SignedField::tuple(NODE, "load", &divergent_value(), 7), DIVERGENT_FIELD_JCS.as_bytes());
        assert!(document.verified_as_stated().is_ok());
        let as_field = SignedField { signature: sig::Signature::from_base64(&document.signature_b64).unwrap(), ..good };
        assert!(!as_field.verified_as_stated(NODE, &[signer.verifying_key().to_bytes()]).is_ok(), "a document verified as a field");
    }

    /// **A field of node X is not read at node Y, though both hold one key**: the signed bytes name the node. The two nodes
    /// share a key file, and one CA certified the key for each. Seen failing first on d05030a4f: Y's reader returned X's value.
    #[tokio::test]
    async fn a_field_of_one_node_is_not_read_at_another_with_the_same_key() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-twokeys-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (x, x_port) = tls_agent(None, &cert_dir).await;
        let y_port = alloc_port();
        std::fs::copy(cert_dir.join(format!("127_0_0_1_{x_port}.key")), cert_dir.join(format!("127_0_0_1_{y_port}.key"))).unwrap();
        let y = tls_agent_at(y_port, None, &cert_dir).await;
        let (x_id, y_id) = (x.node_id().to_string(), y.node_id().to_string());
        assert_eq!(x.identity_public_key(), y.identity_public_key(), "the premise: one key");
        wait_identity(&y, &y_id).await;
        try_publish_field(&x, "status", json!("of X")).unwrap();
        let bytes = x.kv().get(&field_key(&x_id, "status")).expect("stored");
        let _ = y.kv().set(field_key(&y_id, "status"), bytes.to_vec());
        let read = read_verified_fields(&y, &y_id, 60_000);
        let board = domain_facts(&y, 60_000).len();
        x.shutdown_with_timeout(Duration::from_secs(5)).await;
        y.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!((read.get("status"), board), (None, 0), "(Y's status, nodes on Y's board)");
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
    const DIVERGENT_FIELD_JCS: &str = r#"{"f":"load","n":"127.0.0.1:9000","t":7,"v":{"a":2,"b":9000000000000000,"c":1000000000000000}}"#;

    /// The node of the fields signed without an agent, and the fleet they state.
    const NODE: &str = "127.0.0.1:9000";

    /// A field `load` of [`NODE`] whose signature covers `bytes`, whatever they say.
    fn field_signed_over(sk: &ed25519_dalek::SigningKey, value: Value, issued_at_ms: u64, bytes: &[u8]) -> SignedField {
        let signature = sig::sign(&domain::FACTS_FIELD, crate::tests::origin(), &sig::SecretKey::ed25519(sk), bytes).unwrap();
        SignedField { field: "load".into(), value, issued_at_ms, node: NODE.into(), fleet: crate::tests::origin().0.to_string(), signature }
    }

    /// A field of `agent`'s whose signature is its own over `bytes`, whatever they say.
    fn own_field(agent: &GossipAgent, field: &str, value: Value, issued_at_ms: u64, bytes: &[u8]) -> SignedField {
        let signature = agent.sign_origin(&domain::FACTS_FIELD, bytes).expect("a tls identity");
        let fleet = agent.fleet_id().unwrap().to_string();
        SignedField { field: field.into(), value, issued_at_ms, node: agent.node_id().to_string(), fleet, signature }
    }

    /// A field nobody signed: the signature's length and hint are right.
    fn unsigned(agent: &GossipAgent, field: &str, value: Value, issued_at_ms: u64) -> SignedField {
        let key = PublicKey::from_bytes(sig::Suite::Ed25519, &agent.identity_public_key().unwrap()).unwrap();
        let carried = [&[1], &key.id().as_bytes()[..8], &[0; 64]].concat();
        SignedField { signature: sig::Signature::from_bytes(&carried).unwrap(), ..own_field(agent, field, value, issued_at_ms, b"") }
    }

    /// **A field signed over its RFC 8785 form verifies** (#933), and a tampered one does not. Seen failing first on
    /// 549b7a6b, where `verify` rebuilt only `serde_json`'s tuple.
    #[test]
    fn a_field_signed_over_its_jcs_form_verifies() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let pk = sk.verifying_key().to_bytes();
        let f = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        assert!(f.verified_as_stated(NODE, &[pk]).is_ok(), "a JCS-signed field did not verify");
        assert!(f.verified_as_stated(NODE, &[[9u8; 32], pk]).is_ok(), "a JCS-signed field did not verify against the key set");
        let tampered = SignedField { value: json!({"b": 9e15, "a": 2.0, "c": 1e14}), ..f.clone() };
        assert!(!tampered.verified_as_stated(NODE, &[pk]).is_ok(), "a tampered JCS-signed field verified");
        let restamped = SignedField { issued_at_ms: 8, ..f.clone() };
        assert!(!restamped.verified_as_stated(NODE, &[pk]).is_ok(), "a JCS-signed field verified under another stamp");
        // The node and the fleet it states are signed too, and the node is the one it stood at.
        let judged = |f: &SignedField, node: &str| f.verified_as_stated(node, &[pk]).err().map(FactsRefused::code);
        assert_eq!(judged(&f, "127.0.0.1:9001"), Some("another_node"));
        // The reader inside a fleet: its own fleet, the node and the name of the key it read, and its trusted keys.
        let keys = [PublicKey::from_bytes(sig::Suite::Ed25519, &pk).unwrap()];
        let (own, elsewhere) = (crate::tests::origin().0, FleetId::from_bytes([1; 32]).unwrap());
        let inside = |own: &FleetId, node: &str, name: &str, keys: &[PublicKey]| f.verified_in(own, node, name, keys).err().map(FactsRefused::code);
        assert_eq!(inside(&own, NODE, "load", &keys), None);
        assert_eq!(inside(&elsewhere, NODE, "load", &keys), Some("another_fleet"), "as stated it verifies");
        assert_eq!(inside(&own, "127.0.0.1:9001", "load", &keys), Some("another_node"));
        assert_eq!(inside(&own, NODE, "status", &keys), Some("another_field"));
        assert_eq!(inside(&own, NODE, "load", &[]), Some("no_key"));
        assert_eq!(judged(&SignedField { node: "127.0.0.1:9001".into(), ..f.clone() }, "127.0.0.1:9001"), Some("signature"));
        assert_eq!(judged(&SignedField { fleet: "ab".repeat(32), ..f.clone() }, NODE), Some("signature"));
        for fleet in ["AB".repeat(32), "ab".repeat(31), "00".repeat(32), String::new()] {
            assert_eq!(judged(&SignedField { fleet, ..f.clone() }, NODE), Some("malformed"));
        }
    }

    /// **A field signed over `serde_json`'s rendering alone is absent** (#1104, `deprecations.md` §265): `verify` refuses
    /// it, and neither `read_verified_fields` nor the domain board returns it, and every refusal is counted. Seen failing first on
    /// f2f12ccf.
    #[tokio::test]
    async fn a_field_signed_over_the_serde_json_form_is_absent() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-legacy-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        let _ = agent.kv().set(field_key(&me, "garbled"), b"not a field".to_vec());
        let mut verified = Vec::new();
        let before = crate::thread_refused_counts();
        for (field, value) in [("load", divergent_value()), ("big", json!(u64::MAX))] {
            let issued_at_ms = now_ms();
            let bytes = serde_json::to_vec(&SignedField::tuple(&me, field, &value, issued_at_ms)).unwrap();
            let sf = own_field(&agent, field, value, issued_at_ms, &bytes);
            verified.push(sf.verified_as_stated(&me, &[agent.identity_public_key().unwrap()]).is_ok());
            let _ = agent.kv().set(field_key(&me, field), sf.encode());
        }
        let read = read_verified_fields(&agent, &me, 60_000);
        let board = domain_facts(&agent, 60_000);
        let after = crate::thread_refused_counts();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        // Two `verify` calls, then three records (one not decodable) at each of the two readers.
        assert_eq!(after, [before[0], before[1] + 8], "a refused field was not counted");
        assert_eq!((verified, read.len(), board.len()), (vec![false, false], 0, 0), "(verify, fields read, nodes on the board)");
    }

    /// **A genuine field is read only at the key its owner wrote it under** (`deprecations.md` §265): what follows the
    /// node in the key is the signed name, and the node part is the node whose trusted keys sign it, in its one spelling. A
    /// copy under another name, another node or another spelling of the node is absent and counted. Seen failing first on
    /// b412e199: the copy under another name was read and on the board, in place of the newer value, and the other
    /// spelling had a board entry of its own.
    #[tokio::test]
    async fn a_field_copied_to_another_key_is_absent() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-copy-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (a, a_port) = tls_agent(None, &cert_dir).await;
        let (b, _b_port) = tls_agent(Some(a_port), &cert_dir).await;
        let (a_id, b_id) = (a.node_id().to_string(), b.node_id().to_string());
        wait_identity(&b, &b_id).await;
        try_publish_field(&a, "status", json!("old")).unwrap();
        let old = a.kv().get(&field_key(&a_id, "status")).expect("stored");
        tokio::time::sleep(Duration::from_millis(5)).await;
        try_publish_field(&a, "status", json!("new")).unwrap();
        // B holds A's identity and newest value before anything is copied.
        let mut arrived = false;
        for _ in 0..200 {
            arrived = read_verified_fields(&b, &a_id, 120_000).get("status") == Some(&json!("new"));
            if arrived { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let other_spelling = format!("127.0.0.1:0{a_port}");
        let mut seen = Vec::new();
        for key in [field_key(&a_id, "zz"), field_key(&b_id, "status"), field_key(&other_spelling, "status")] {
            let _ = b.kv().set(key.clone(), old.to_vec());
            let before = crate::thread_refused_counts()[1];
            let read = [&a_id, &b_id, &other_spelling].map(|n| read_verified_fields(&b, n, 120_000).into_values().collect::<Vec<_>>());
            let board: Vec<(String, Value)> = domain_facts(&b, 120_000).into_iter()
                .flat_map(|n| n.fields.into_iter().map(move |f| (n.node.clone(), f.value))).collect();
            seen.push((read, board, crate::thread_refused_counts()[1] - before));
            let _ = b.kv().delete(key);
        }
        a.shutdown_with_timeout(Duration::from_secs(5)).await;
        b.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert!(arrived, "A's field never verified at B");
        // Counted by each reader that looks under the key: the node's own read, if it names a node, and the board.
        let expected = [2, 2, 1].map(|counted| ([vec![json!("new")], vec![], vec![]], vec![(a_id.clone(), json!("new"))], counted));
        assert_eq!(seen, expected, "(reads by A's id, B's id and the other spelling; the board; refusals counted) per copy");
    }

    /// **An older genuine value of the same field, put back at its own key, is read until its age passes the reader's
    /// `ttl_ms`** — a known limit, pinned so that closing it is seen. The signature covers when a value was issued, not
    /// that it is the owner's latest, and a reader keeps no memory of what it read before.
    #[tokio::test]
    async fn an_older_value_of_the_same_field_is_read_until_it_is_stale() {
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-older-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        try_publish_field(&agent, "status", json!("old")).unwrap();
        let old = agent.kv().get(&field_key(&me, "status")).expect("stored");
        try_publish_field(&agent, "status", json!("new")).unwrap();
        let _ = agent.kv().set(field_key(&me, "status"), old.to_vec());
        let read = read_verified_fields(&agent, &me, 60_000).get("status").cloned();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let stale = read_verified_fields(&agent, &me, 50).get("status").cloned();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!((read, stale), (Some(json!("old")), None));
    }

    /// **A forged field fails, and so does a swapped integer beyond 2^53** (#933). The swap was seen verifying with
    /// `jcs_canonical`'s refusal planted out.
    #[test]
    fn a_forged_field_fails() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let other = ed25519_dalek::SigningKey::from_bytes(&[0x08; 32]).verifying_key().to_bytes();
        let f = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        assert!(!f.verified_as_stated(NODE, &[other]).is_ok(), "another key's field verified");
        let before = crate::thread_refused_counts();
        assert!(!f.verified_as_stated(NODE, &[]).is_ok(), "an empty key set verifies nothing");
        assert_eq!(crate::thread_refused_counts(), before, "a field with no key to judge it by was counted as refused");
        let swapped = field_signed_over(&sk, json!(9007199254740993u64), 7, br#"{"f":"load","n":"127.0.0.1:9000","t":7,"v":9007199254740992}"#);
        assert!(!swapped.verified_as_stated(NODE, &[sk.verifying_key().to_bytes()]).is_ok(), "a JCS signature verified a swapped integer");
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
        let signed = format!(r#"{{"f":"slots","n":"{me}","t":{issued_at_ms},"v":{{"n":2,"zero":0}}}}"#);
        let rewritten = own_field(&agent, "slots", json!({"n": 2.0, "zero": -0.0}), issued_at_ms, signed.as_bytes());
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

    /// **An integer beyond 2^53 has no signed form, nor has its float rewrite** (#1104): JCS writes `10000000000000000000`
    /// and `1e19` in the same bytes, and a signature over them verifies for neither.
    #[test]
    fn a_signed_large_integer_and_its_float_rewrite_are_absent() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let signed = field_signed_over(&sk, json!(10_000_000_000_000_000_000u64), 7, br#"{"f":"load","n":"127.0.0.1:9000","t":7,"v":10000000000000000000}"#);
        assert_eq!(signed.verified_as_stated(NODE, &keys), Err(FactsRefused::UnsafeNumber), "an integer beyond 2^53 verified");
        let rewritten = SignedField { value: json!(1e19), ..signed };
        assert_eq!(rewritten.verified_as_stated(NODE, &keys), Err(FactsRefused::UnsafeNumber), "its float rewrite verified");
    }

    /// **A field is read in one form, and what is not in it says what to do** (`deprecations.md` §279): a field as a 2.x board
    /// served it, a genuine one, is refused by that name; one without a member, or with a signature that is not one
    /// base64 string, is not a field.
    #[test]
    fn a_field_in_another_form_is_refused_by_name() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let f = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        let stored: Value = serde_json::from_slice(&f.encode()).unwrap();
        let members: Vec<&str> = stored.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(members, ["field", "fleet", "issued_at_ms", "node", "signature", "value"]);
        let read = |edit: &dyn Fn(&mut Value)| {
            let mut v = stored.clone();
            edit(&mut v);
            let before = crate::thread_refused_counts()[1];
            let read = SignedField::from_served(&v).and_then(|f| f.verified_as_stated(NODE, &[sk.verifying_key().to_bytes()]));
            (read.err().map(FactsRefused::code), crate::thread_refused_counts()[1] - before)
        };
        let without = |v: &mut Value, m: &str| { v.as_object_mut().unwrap().remove(m); };
        assert_eq!(read(&|_| ()), (None, 0));
        assert_eq!(read(&|v| *v = crate::tests::vector()["field_of_2x"].clone()), (Some("not_this_form"), 1));
        for member in members {
            assert_eq!(read(&|v| without(v, member)), (Some("malformed"), 1), "without {member}");
        }
        assert_eq!(read(&|v| v["signature"] = json!([1, 2])), (Some("malformed"), 1));
        assert_eq!(read(&|v| v["signature"] = json!("AAAA")), (Some("malformed"), 1));
        assert!(FactsRefused::NotThisForm.to_string().contains("upgrade that node to 3.0"));
    }

    /// **A field of the same node and key in another fleet is not read**: a node moved to a new fleet with its old key file
    /// and address. As it was signed it states the other fleet; rewritten to state this one, its signature fails.
    #[tokio::test]
    async fn a_field_of_another_fleet_is_absent() {
        let port = alloc_port();
        let [first, second] = ["a", "b"].map(|f| std::env::temp_dir().join(format!("myc-crdt-fleet-{f}-{port}")));
        for dir in [&first, &second] { let _ = std::fs::remove_dir_all(dir); }
        let before = tls_agent_at(port, None, &first).await;
        let me = before.node_id().to_string();
        try_publish_field(&before, "status", json!("ready")).unwrap();
        let signed = SignedField::decode(&before.kv().get(&field_key(&me, "status")).expect("stored")).unwrap();
        let key = before.identity_public_key().unwrap();
        before.shutdown_with_timeout(Duration::from_secs(5)).await;
        std::fs::create_dir_all(&second).unwrap();
        let file = format!("127_0_0_1_{port}.key");
        std::fs::copy(first.join(&file), second.join(&file)).unwrap();
        let agent = tls_agent_at(port, None, &second).await;
        let premise = (agent.identity_public_key() == Some(key), agent.fleet_id().unwrap().to_string() == signed.fleet, signed.verified_as_stated(&me, &[key]).is_ok());
        let rewritten = SignedField { fleet: agent.fleet_id().unwrap().to_string(), ..signed.clone() };
        let refused = [&signed, &rewritten].map(|f| {
            let _ = agent.kv().set(field_key(&me, "status"), f.encode());
            let before = crate::thread_refused_counts()[1];
            (read_verified_fields(&agent, &me, 60_000).len(), domain_facts(&agent, 60_000).len(), crate::thread_refused_counts()[1] - before)
        });
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        for dir in [&first, &second] { let _ = std::fs::remove_dir_all(dir); }
        assert_eq!(premise, (true, false, true), "(one key, one fleet, the field verifies in its own fleet)");
        assert_eq!(refused, [(0, 0, 2), (0, 0, 2)], "(fields read, nodes on the board, refusals counted)");
    }

    /// **`try_publish_field` signs the RFC 8785 bytes, and refuses a number it cannot bind, by name and counted** (#1104).
    #[tokio::test]
    async fn publishing_signs_the_rfc_8785_form_and_refuses_an_unsafe_number() {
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
        assert!(stored.verified_as_stated(&me, &keys).is_ok());
        assert!(served.expect("on the board").verified_as_stated(&me, &keys).is_ok(), "a puller drops what the board serves");
        assert_eq!(refused, [Err(FactsSignError::UnsafeNumber); 3]);
        assert_eq!(after[0], before[0] + 3, "refusals not counted");
        assert!(written.is_none(), "a refused field was written");
        assert_eq!(as_text, Ok(()));
    }

    /// **A value too deep to be read back is refused by name before it is signed, and one already stored does not cost a
    /// puller the board** (`deprecations.md` §265). At the exact boundary: `serde_json` parses 127 levels, and a field's
    /// value sits five below the top of the served board, so 122 is published and read there and 123 is refused. A signed
    /// field stored at 126 is still read on the node (one level above it) and left off the board, counted; at 127 it does
    /// not decode. Seen failing first on b57ef057: every depth was published, and past 122 the board did not parse.
    #[tokio::test]
    async fn a_value_too_deep_to_be_read_back_is_refused() {
        use crate::tests::nested;
        let cert_dir = std::env::temp_dir().join(format!("myc-crdt-deep-{}", alloc_port()));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let (agent, _p) = tls_agent(None, &cert_dir).await;
        let me = agent.node_id().to_string();
        wait_identity(&agent, &me).await;
        // The board as a puller parses it: its fields' names, or `None` if the body does not parse.
        let pulled = || serde_json::from_str::<Value>(&crate::http::domain_body(&agent, 60_000)).ok().map(|b| {
            b["nodes"].as_array().unwrap().iter().flat_map(|n| n["fields"].as_array().unwrap()).map(|f| f["field"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        });
        let before = crate::thread_unsafe_counts()[0];
        let published = [122, 123, 126, 127, 200].map(|d| try_publish_field(&agent, &format!("d{d}"), nested(d)).map_err(|e| e.to_string()));
        let counted = crate::thread_unsafe_counts()[0] - before;
        let board = pulled();
        let mut stored = Vec::new();
        for depth in [126, 127] {
            let issued_at_ms = now_ms();
            let tuple = jcs_canonical(&SignedField::tuple(&me, "deep", &nested(depth), issued_at_ms)).unwrap();
            let sf = own_field(&agent, "deep", nested(depth), issued_at_ms, &tuple);
            let _ = agent.kv().set(field_key(&me, "deep"), sf.encode());
            let read = read_verified_fields(&agent, &me, 60_000).contains_key("deep");
            let before = crate::thread_refused_counts()[1];
            stored.push((depth, read, pulled(), crate::thread_refused_counts()[1] - before));
        }
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let deep = || Err("a value nested too deeply for a reader to parse: send it as a string".to_string());
        let d122 = || Some(vec!["d122".to_string()]);
        assert_eq!((published, counted, board), ([Ok(()), deep(), deep(), deep(), deep()], 4, d122()));
        assert_eq!(stored, [(126, true, d122(), 1), (127, false, d122(), 1)], "(depth, read on the node, the board, refusals counted by it)");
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
        let jcs = format!(r#"{{"f":"load","n":"{me}","t":{issued_at_ms},"v":{{"a":2,"b":9000000000000000,"c":1000000000000000}}}}"#);
        let sf = own_field(&agent, "load", divergent_value(), issued_at_ms, jcs.as_bytes());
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
        let forged = unsigned(&agent, "status", json!("HACKED"), now_ms() + 1_000_000); // even "newer"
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
        let canonical = jcs_canonical(&SignedField::tuple(&me, "owner", &value, issued_at_ms)).unwrap();
        let fleet = agent.fleet_id().unwrap();
        let signature = sig::sign(&domain::FACTS_FIELD, OriginFleet(fleet), &sig::SecretKey::ed25519(&intruder), &canonical).unwrap();
        let forged = SignedField { field: "owner".into(), value, issued_at_ms, node: me.clone(), fleet: fleet.to_string(), signature };
        assert!(forged.verified_as_stated(&me, &[intruder.verifying_key().to_bytes()]).is_ok(), "the premise: only the key is wrong");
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
        let keys: Vec<Vec<u8>> = trusted_keys(&agent, &me).iter().map(|k| k.as_bytes().to_vec()).collect();
        assert!(keys.contains(&new_key.to_vec()) && keys.contains(&old_key.to_vec()), "both keys trusted after a rotation");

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
        let forged = unsigned(&agent, "evil", json!("x"), now_ms());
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
        assert!(entry.fields.iter().all(|f| f.verified_as_stated(&me, &[pk]).is_ok()), "every board field verifies");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }
}

/// **What a 3.0 node signs for AgentFacts, pinned across languages** (`tests/fixtures/agentfacts/vector.json`, made by
/// `tests/fixtures/sig-v3/generate.py` with OpenSSL and none of this code; the Python and TypeScript suites read it too):
/// a document as served, a field as stored and the board that carries it, holding numbers `serde_json` and RFC 8785 write
/// differently, and changed ones with the name each is refused under.
#[cfg(test)]
mod golden {
    use super::*;
    use crate::{tests::vector, SignedFacts};
    use base64::Engine as _;

    #[test]
    fn what_this_release_signs_is_the_pinned_vector() {
        let vector = vector();
        let text = |k: &str| vector[k].as_str().unwrap();
        let sk = sig::SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&std::array::from_fn(|i| i as u8 + 1)));
        assert_eq!(text("public_key_b64"), base64::engine::general_purpose::STANDARD.encode(sk.public().as_bytes()));
        let key: [u8; 32] = sk.public().as_bytes().try_into().unwrap();
        let fleet = OriginFleet(fleet_of(text("fleet")).unwrap());

        let served = SignedFacts::from_served(&serde_json::from_str(text("document_served")).unwrap()).expect("a served document");
        assert_eq!(served.verified_bytes_as_stated().as_deref(), Ok(text("document_payload").as_bytes()), "the document does not verify over the pinned bytes");
        let signed = sig::sign(&domain::FACTS_DOCUMENT, fleet, &sk, &jcs_canonical(&served.document).unwrap()).unwrap();
        assert_eq!(served.signature_b64, signed.to_base64(), "this release signs the document otherwise");
        assert_eq!(served.to_json(), text("document_served"), "this release serves the document otherwise");

        let field = SignedField::decode(text("field_stored").as_bytes()).expect("a stored field");
        assert_eq!(field.verified_as_stated(text("node"), &[key]), Ok(json!({"budget": 2, "rate": 1e-6, "zone": "eu-west"})));
        let tuple = jcs_canonical(&SignedField::tuple(&field.node, &field.field, &field.value, field.issued_at_ms)).unwrap();
        assert_eq!(std::str::from_utf8(&tuple).unwrap(), text("field_payload"));
        assert_eq!(field.signature, sig::sign(&domain::FACTS_FIELD, fleet, &sk, &tuple).unwrap(), "this release signs the field otherwise");
        assert_eq!(std::str::from_utf8(&field.encode()).unwrap(), text("field_stored"), "this release stores the field otherwise");
        let node = NodeFacts { node: field.node.clone(), public_key_b64: text("public_key_b64").into(), fields: vec![field.clone()] };
        assert_eq!(crate::http::board(&[node]).to_string(), text("board_served"), "this release serves the board otherwise");

        // The vector holds what it is for: numbers the two renderings write differently.
        assert_ne!(serde_json::to_vec(&served.document).unwrap(), text("document_payload").as_bytes());
        assert_ne!(serde_json::to_vec(&SignedField::tuple(&field.node, &field.field, &field.value, field.issued_at_ms)).unwrap(), tuple);
    }

    /// **A record another key signed verifies as what it states, under this fleet's id and this node's name**: anyone can write
    /// both. Only a key the reader had before it fetched refuses it.
    #[test]
    fn only_a_pinned_key_tells_whose_a_record_is() {
        let vector = vector();
        let raw = |b64: &str| <[u8; 32]>::try_from(base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap();
        let pinned = vector["public_key_b64"].as_str().unwrap();
        let (document, board) = (&vector["another_signer"]["document"], &vector["another_signer"]["board"]);
        let genuine: Value = serde_json::from_str(vector["document_served"].as_str().unwrap()).unwrap();

        let mut signed = SignedFacts::from_served(document).unwrap();
        assert_eq!((&signed.fleet, &signed.document["id"]), (&vector["fleet"].as_str().unwrap().to_string(), &genuine["document"]["id"]), "the premise");
        assert_eq!(signed.verified_as_stated().map(|d| d["id"].clone()), Ok(genuine["document"]["id"].clone()));
        assert_ne!(signed.public_key_b64, pinned, "what a reader that pins compares");
        signed.public_key_b64 = pinned.into();
        assert_eq!(signed.verified_as_stated(), Err(FactsRefused::Signature(sig::Refusal::KeyHint)));

        let entry = &board["nodes"][0];
        let node = entry["node"].as_str().unwrap();
        assert_eq!(node, vector["node"].as_str().unwrap(), "the premise");
        let field = SignedField::from_served(&entry["fields"][0]).unwrap();
        assert_eq!(field.verified_as_stated(node, &[raw(entry["public_key_b64"].as_str().unwrap())]), Ok(json!("not this node's")));
        assert_eq!(field.verified_as_stated(node, &[raw(pinned)]), Err(FactsRefused::Signature(sig::Refusal::KeyHint)));
    }

    #[test]
    fn every_changed_vector_is_refused_by_name() {
        let vector = vector();
        let key: [u8; 32] = base64::engine::general_purpose::STANDARD.decode(vector["public_key_b64"].as_str().unwrap()).unwrap().try_into().unwrap();
        let cases = vector["refused"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for case in cases {
            let refused = match case.get("at_node") {
                None => SignedFacts::from_served(&case["body"]).and_then(|f| f.verified_as_stated()).err(),
                Some(node) => SignedField::from_served(&case["body"]).and_then(|f| f.verified_as_stated(node.as_str().unwrap(), &[key])).err(),
            };
            assert_eq!(refused.map(FactsRefused::code), case["expect"].as_str(), "{}", case["name"]);
        }
    }
}
