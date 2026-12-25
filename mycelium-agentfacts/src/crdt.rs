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

use mycelium::{GossipAgent, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{count_refused, count_unsafe, jcs_canonical, parses_back, FactsSignError, Refused, Unsafe};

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
    /// 64-byte Ed25519 signature over the RFC 8785 bytes of the tuple `{"f","t","v"}` by the node identity, the only form
    /// signed or verified (`deprecations.md` §265).
    pub signature:    Vec<u8>,
}

impl SignedField {
    /// A field with its signature. A field pulled from the domain board is deserialized instead.
    pub fn new(field: impl Into<String>, value: Value, issued_at_ms: u64, signature: Vec<u8>) -> Self {
        Self { field: field.into(), value, issued_at_ms, signature }
    }

    /// The tuple a field's signature covers.
    fn tuple(field: &str, value: &Value, issued_at_ms: u64) -> Value {
        json!({ "f": field, "t": issued_at_ms, "v": value })
    }

    /// Verify the field's signature against `pubkey` (the node's identity verifying key). A field that does not verify is
    /// counted ([`refused_records`](crate::refused_records)).
    ///
    /// `true` says the bytes verified, not that `value` is them: JCS writes `2` and `2.0` alike, so a value rewritten
    /// from `2` to `2.0` still verifies. Act on [`verified_value`](Self::verified_value).
    pub fn verify(&self, pubkey: &[u8; 32]) -> bool {
        self.verify_any(std::slice::from_ref(pubkey))
    }

    /// Verify against any key in a node's retained set (current key + rotation history). `true` if
    /// the signature checks out under *some* key the node has published — so a field signed before
    /// an identity rotation still verifies (the WS5 retained-key-set posture). Empty set ⇒ `false`.
    ///
    /// As with [`verify`](Self::verify), `true` does not say `value` is the bytes that verified: act on
    /// [`verified_value`](Self::verified_value).
    pub fn verify_any(&self, pubkeys: &[[u8; 32]]) -> bool {
        self.verified_any(pubkeys).is_some()
    }

    /// The value parsed from the bytes the signature covers under some key of `pubkeys` (#933's review): what a reader
    /// acts on, and what [`read_verified_fields`] and [`domain_facts`] return. It equals `value` except where two values
    /// share those bytes: JCS writes `2` and `2.0` alike, so a field reads back `2` for either. `None` if the signature
    /// does not verify.
    pub fn verified_value(&self, pubkeys: &[[u8; 32]]) -> Option<Value> {
        self.verified_any(pubkeys)
    }

    /// The value the tuple's signed bytes parse to, if the signature verifies over them under some key; counted if not,
    /// here only. With no usable key there is nothing to judge the field against, so it is not counted.
    fn verified_any(&self, pubkeys: &[[u8; 32]]) -> Option<Value> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let keys: Vec<VerifyingKey> = pubkeys.iter().filter_map(|pk| VerifyingKey::from_bytes(pk).ok()).collect();
        if keys.is_empty() {
            return None;
        }
        let verified = || {
            let sig = Signature::from_bytes(&<[u8; 64]>::try_from(self.signature.as_slice()).ok()?);
            let bytes = jcs_canonical(&Self::tuple(&self.field, &self.value, self.issued_at_ms))?;
            keys.iter().any(|vk| vk.verify(&bytes, &sig).is_ok()).then_some(())?;
            Some(serde_json::from_slice::<Value>(&bytes).ok()?.get_mut("v")?.take())
        };
        let value = verified();
        if value.is_none() {
            count_refused(Refused::Field);
        }
        value
    }

    /// Would a puller of the domain board parse a board carrying this field? One it could not would cost it every
    /// other node's fields too.
    fn fits_the_board(&self) -> bool {
        parses_back(&json!({ "nodes": [{ "fields": [self] }] }))
    }

    /// This field as read at `facts/{node}/{name}`, where `keys` are the ones trusted for `node`: with the value its
    /// verified bytes say, or `None`, counted, if it does not verify or its signed name is not `name`. So a genuine
    /// field copied under another name is not read there, and one copied under another node fails that node's keys.
    fn verified_at(self, name: &str, keys: &[[u8; 32]]) -> Option<Self> {
        let value = self.verified_value(keys)?;
        if self.field != name {
            count_refused(Refused::Field);
            return None;
        }
        Some(Self { value, ..self })
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// The record at a `facts/` key, or `None`, counted, if the bytes are not one.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let field = serde_json::from_slice(bytes).ok();
        if field.is_none() {
            count_refused(Refused::Field);
        }
        field
    }
}

/// Publish (or update) one self-signed AgentFacts `field` for **this** node. Writes
/// `facts/{self}/{field}` — gossiped like any KV value, LWW-merged by HLC. Updating the same field again supersedes it
/// (newest HLC wins); distinct fields never conflict. `Ok` says it was queued for gossip; an entry already there with a newer stamp still wins. See
/// [`FactsSignError::NotQueued`] for what the other answer leaves. Signed over the tuple's RFC 8785
/// bytes. A value holding a number of magnitude 2^53 or more ([`FactsSignError::UnsafeNumber`]), or nested too deeply for
/// a reader to parse ([`FactsSignError::TooDeep`]), is refused and nothing is written: only its owner can say how it
/// should be sent, usually as a string.
pub fn try_publish_field(agent: &GossipAgent, field: &str, value: Value) -> Result<(), FactsSignError> {
    let issued_at_ms = now_ms();
    let Some(jcs) = jcs_canonical(&SignedField::tuple(field, &value, issued_at_ms)) else {
        count_unsafe(Unsafe::FieldRefused);
        return Err(FactsSignError::UnsafeNumber);
    };
    let mut sf = SignedField { field: field.to_string(), value, issued_at_ms, signature: Vec::new() };
    if !sf.fits_the_board() {
        count_unsafe(Unsafe::FieldRefused);
        return Err(FactsSignError::TooDeep);
    }
    sf.signature = agent.sign_with_identity(&jcs).ok_or(FactsSignError::NoIdentity)?.to_vec();
    if agent.kv().set(field_key(&agent.node_id().to_string(), field), sf.encode()) { Ok(()) } else { Err(FactsSignError::NotQueued) }
}

/// The verifying keys this node **trusts for `node` now** — `GossipAgent::trusted_identity_keys`
/// (post-360 plan row Q): for a node with a certificate record, its anchored keys it has not
/// revoked; for a legacy node, its retained identity keys minus any revocation. Every verify path
/// tries the whole set, so a field signed before an identity rotation still verifies while the old
/// key is trusted. Never the raw `sys/identity/{node}` value, which any member can write and which
/// knows nothing of revocation. Empty for a node not yet learned, and for text that is not a node id as [`NodeId`]
/// writes it: `127.0.0.1:07946` parses to `127.0.0.1:7946`, whose fields are not at that path.
fn peer_identity_keys(agent: &GossipAgent, node: &str) -> Vec<[u8; 32]> {
    match node.parse() {
        Ok(n) if is_canonical(&n, node) => agent.trusted_identity_keys(&n),
        _ => Vec::new(),
    }
}

/// Is `text` the one spelling of `node`, the one its own keys are written under?
fn is_canonical(node: &NodeId, text: &str) -> bool {
    node.as_str() == text
}

/// Read and **verify** `node`'s published AgentFacts fields from the local gossip view, returning
/// the merged `{field: value}` map. Drops any field whose signature does not verify against the
/// node's identity key, that sits at a key other than the one its signed name gives,
/// or that is staler than `ttl_ms` (the evaporation/freshness convention) — so a forged `facts/{node}/…` write (LWW-accepted by the substrate, detection-not-prevention)
/// reads back as absent, counted ([`refused_records`](crate::refused_records)). `None`-key (identity not yet learned) yields an empty map.
pub fn read_verified_fields(agent: &GossipAgent, node: &str, ttl_ms: u64) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let keys = peer_identity_keys(agent, node);
    if keys.is_empty() {
        return out;
    }
    let now = now_ms();
    let prefix = format!("{FACTS_PREFIX}{node}/");
    for (key, bytes) in agent.kv().scan_prefix(&prefix) {
        let Some(name) = key.strip_prefix(prefix.as_str()) else { continue };
        let Some(sf) = SignedField::decode(&bytes) else { continue };
        if now.saturating_sub(sf.issued_at_ms) > ttl_ms {
            continue; // stale
        }
        // The value parsed from the bytes that verified, not the value as stored (#933's review).
        if let Some(sf) = sf.verified_at(name, &keys) {
            out.insert(sf.field, sf.value);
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
/// yet known locally, and forged, misplaced or stale fields, are dropped, and so is a field nested too deeply for a puller
/// to parse the board with it. A field is served with the value its
/// verified bytes say, so a member's rewrite of a signed `2` to `2.0` is not passed on.
pub fn domain_facts(agent: &GossipAgent, ttl_ms: u64) -> Vec<NodeFacts> {
    use base64::Engine as _;
    let now = now_ms();
    let mut by_node: BTreeMap<String, Vec<(String, SignedField)>> = BTreeMap::new();
    for (key, bytes) in agent.kv().scan_prefix(FACTS_PREFIX) {
        let Some(rest) = key.strip_prefix(FACTS_PREFIX) else { continue };
        // No node writes at a path that does not name one in its own spelling.
        let Some((node, name)) = rest.split_once('/').filter(|(node, _)| node.parse().is_ok_and(|n| is_canonical(&n, node))) else {
            count_refused(Refused::Field);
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
        let verified: Vec<SignedField> = fields
            .into_iter()
            .filter_map(|(name, sf)| sf.verified_at(&name, &keys))
            .filter(|sf| {
                let fits = sf.fits_the_board();
                if !fits {
                    count_refused(Refused::Field);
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
    out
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
        let tampered = SignedField { value: json!({"b": 9e15, "a": 2.0, "c": 1e14}), ..f.clone() };
        assert!(!tampered.verify(&pk), "a tampered JCS-signed field verified");
        let restamped = SignedField { issued_at_ms: 8, ..f };
        assert!(!restamped.verify(&pk), "a JCS-signed field verified under another stamp");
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
            let bytes = serde_json::to_vec(&json!({"f": field, "t": issued_at_ms, "v": value})).unwrap();
            let sig = agent.sign_with_identity(&bytes).expect("a tls identity").to_vec();
            let sf = SignedField::new(field, value, issued_at_ms, sig);
            verified.push(sf.verify(&agent.identity_public_key().unwrap()));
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
        assert!(!f.verify(&other), "another key's field verified");
        let before = crate::thread_refused_counts();
        assert!(!f.verify_any(&[]), "an empty key set verifies nothing");
        assert_eq!(crate::thread_refused_counts(), before, "a field with no key to judge it by was counted as refused");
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

    /// **An integer beyond 2^53 has no signed form, nor has its float rewrite** (#1104): JCS writes `10000000000000000000`
    /// and `1e19` in the same bytes, and a signature over them verifies for neither.
    #[test]
    fn a_signed_large_integer_and_its_float_rewrite_are_absent() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let signed = field_signed_over(&sk, json!(10_000_000_000_000_000_000u64), 7, br#"{"f":"load","t":7,"v":10000000000000000000}"#);
        assert_eq!(signed.verified_value(&keys), None, "an integer beyond 2^53 verified");
        let rewritten = SignedField { value: json!(1e19), ..signed };
        assert_eq!(rewritten.verified_value(&keys), None, "its float rewrite verified");
    }

    /// **A stored field has one signature** (`deprecations.md` §265). 2.46's second member, `signature_jcs`, is not read,
    /// so a field whose first signature is over the legacy form stays refused beside a valid one there; a field with no
    /// signature, or one that is not bytes, does not decode.
    #[test]
    fn a_stored_field_is_read_by_its_one_signature() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let keys = [sk.verifying_key().to_bytes()];
        let f = field_signed_over(&sk, divergent_value(), 7, DIVERGENT_FIELD_JCS.as_bytes());
        let stored: Value = serde_json::from_slice(&f.encode()).unwrap();
        let members: Vec<&str> = stored.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(members, ["field", "issued_at_ms", "signature", "value"]);
        let read = |edit: &dyn Fn(&mut Value)| {
            let mut v = stored.clone();
            edit(&mut v);
            SignedField::decode(&serde_json::to_vec(&v).unwrap()).map(|f| f.verify_any(&keys))
        };
        assert_eq!(read(&|_| ()), Some(true));
        let legacy_bytes = serde_json::to_vec(&json!({"f": "load", "t": 7, "v": divergent_value()})).unwrap();
        let legacy = field_signed_over(&sk, divergent_value(), 7, &legacy_bytes).signature;
        assert_eq!(read(&|v| { v["signature_jcs"] = v["signature"].take(); v["signature"] = json!(legacy); }), Some(false), "2.46's second signature was read");
        assert_eq!(read(&|v| { v.as_object_mut().unwrap().remove("signature"); }), None);
        assert_eq!(read(&|v| { v["signature"] = json!([256]); }), None);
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
        assert!(stored.verify_any(&keys));
        assert!(served.expect("on the board").verify_any(&keys), "a puller drops what the board serves");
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
            let tuple = jcs_canonical(&SignedField::tuple("deep", &nested(depth), issued_at_ms)).unwrap();
            let sf = SignedField::new("deep", nested(depth), issued_at_ms, agent.sign_with_identity(&tuple).unwrap().to_vec());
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
        let jcs = format!(r#"{{"f":"load","t":{issued_at_ms},"v":{{"a":2,"b":9000000000000000,"c":1000000000000000}}}}"#);
        let sig = agent.sign_with_identity(jcs.as_bytes()).expect("a tls identity");
        let sf = SignedField { field: "load".into(), value: divergent_value(), issued_at_ms, signature: sig.to_vec() };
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
        let canonical = jcs_canonical(&SignedField::tuple("owner", &value, issued_at_ms)).unwrap();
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

/// **What 3.0 signs, pinned across releases and languages** (`tests/fixtures/agentfacts/vector.json`,
/// `deprecations.md` §265). A document and a field, as served and as stored, holding numbers `serde_json` and RFC 8785
/// write differently, signed outside this crate over the RFC 8785 bytes in the file. It holds two promises: this
/// signer's bytes do not move, so what one 3.x release signs another verifies; and the one signature sits where a 2.45 or
/// 2.46 fetcher looks first, over the bytes it tries first, so that fetcher verifies a 3.0 record. That second promise
/// is about code not in this tree: 2.46.0 and 2.45.0 were run over this file, and a change to it needs that run again.
#[cfg(test)]
mod golden {
    use super::*;
    use crate::SignedFacts;
    use base64::Engine as _;

    #[test]
    fn what_this_release_signs_is_the_pinned_vector() {
        let vector: Value = serde_json::from_str(include_str!("../../tests/fixtures/agentfacts/vector.json")).unwrap();
        let text = |k: &str| vector[k].as_str().unwrap();
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let key = sk.verifying_key().to_bytes();
        assert_eq!(text("public_key_b64"), base64::engine::general_purpose::STANDARD.encode(key));

        let served = SignedFacts::from_served(&serde_json::from_str(text("document_served")).unwrap()).expect("a served document");
        assert_eq!(served.verified_bytes().as_deref(), Some(text("document_signed_bytes").as_bytes()), "the document does not verify over the pinned bytes");
        let signed = mycelium_core::tls::sign_bytes(&sk, &jcs_canonical(&served.document).unwrap());
        assert_eq!(served.signature_b64, base64::engine::general_purpose::STANDARD.encode(signed), "this release signs the document otherwise");
        let again: Value = serde_json::from_str(&served.to_json()).unwrap();
        assert_eq!(again, serde_json::from_str::<Value>(text("document_served")).unwrap(), "this release serves the document otherwise");

        let field = SignedField::decode(text("field_stored").as_bytes()).expect("a stored field");
        assert_eq!(field.verified_value(&[key]), Some(json!({"budget": 2, "rate": 1e-6, "zone": "eu-west"})));
        let tuple = jcs_canonical(&SignedField::tuple(&field.field, &field.value, field.issued_at_ms)).unwrap();
        assert_eq!(std::str::from_utf8(&tuple).unwrap(), text("field_signed_bytes"));
        assert_eq!(field.signature, mycelium_core::tls::sign_bytes(&sk, &tuple).to_vec(), "this release signs the field otherwise");
        assert_eq!(std::str::from_utf8(&field.encode()).unwrap(), text("field_stored"), "this release stores the field otherwise");

        // The vector holds what it is for: numbers the two renderings write differently.
        assert_ne!(serde_json::to_vec(&served.document).unwrap(), text("document_signed_bytes").as_bytes());
        assert_ne!(serde_json::to_vec(&SignedField::tuple(&field.field, &field.value, field.issued_at_ms)).unwrap(), tuple);
    }
}
