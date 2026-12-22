//! `mycelium-agentfacts` — WS-F **M16-A**: self-certified AgentFacts emission for a Mycelium
//! domain, the "sovereign patch" a NANDA-style discovery quilt **pulls** at the edge.
//!
//! A domain self-elects to publish (run-dark by default); a [`SignedFacts`] document is built from
//! **live substrate state** (this node's capabilities, locality, identity) and **self-signed by
//! the node Ed25519 identity** — no issuer/TRS authority (Core Principle 1; trust is the fetcher's
//! to decide). It is a superset of the A2A Agent Card Mycelium already serves.
//!
//! ## Decoupled from NANDA's churning field names (the load-bearing rule)
//!
//! [`AgentFacts`] is a **stable, substrate-shaped** struct (our names: capabilities, locality,
//! identity, ttl). The NANDA JSON-LD mapping lives in **one place** — [`to_nanda_jsonld`]. When the
//! spec renames a field (it is a moving v0.3 RFC; AgentFacts may even become "Agent Metadata
//! Layer"), only that serializer changes; the substrate-derived core never does.
//!
//! Built **entirely on Mycelium's public API** (companion-crate contract, same as
//! `mycelium-tuple-space` / `mycelium-wasm-host`).

#![deny(unsafe_code)]


use base64::Engine as _;
use mycelium::GossipAgent;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

mod crdt;
mod http;
mod knowledge;
pub use crdt::{
    domain_facts, publish_field, read_verified_fields, NodeFacts, SignedField, FACTS_PREFIX,
};
pub use http::{agent_facts_routes, mount_agent_facts, AGENT_FACTS_PATH, DOMAIN_FACTS_PATH};
pub use knowledge::{ClaimError, claim, subject_for};

/// Unix-ms now, through the substrate's replay seam (`mycelium::sim_seam::wall_now_ms`, the one
/// wall clock every `now_ms` reads — post-360 row J, 2026-10-12).
fn now_ms() -> u64 {
    mycelium::sim_seam::wall_now_ms()
}

fn b64() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// One capability this domain advertises (a skill the quilt can discover).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CapabilityFact {
    pub namespace:     String,
    pub name:          String,
    pub schema_id:     Option<String>,
    pub input_schema:  Option<String>,
    pub output_schema: Option<String>,
}

/// The domain's revocation-log head (WS-D / D3): the Merkle `root` over this node's validated key
/// revocations and how many there are. Surfacing it lets a quilt fetcher check "is this domain's key
/// set current?" and verify inclusion proofs against the live `/gateway/transparency` endpoint — no
/// new trust authority. Obtain it from `GossipAgent::revocation_head()` (the `compliance` feature)
/// and pass it in [`FactsOptions`]; the substrate-shaped facts stay independent of the feature.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RevocationHead {
    pub root:  String,
    pub count: u64,
}

/// Stable, **substrate-shaped** agent facts (deliberately NOT NANDA field names — see crate docs).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AgentFacts {
    pub node_id:         String,
    /// Ed25519 identity public key — the self-certification anchor.
    pub identity_pubkey: [u8; 32],
    pub capabilities:    Vec<CapabilityFact>,
    pub locality:        Option<String>,
    /// Edge endpoint URLs the quilt can reach this domain at.
    pub endpoints:       Vec<String>,
    /// Endpoint freshness (seconds) — the quilt re-pulls after this (`facts_url` TTL).
    pub ttl_secs:        u64,
    pub issued_at_ms:    u64,
    /// Revocation-log head, if surfaced (WS-D / D3). `None` ⇒ omitted from the document.
    pub revocation:      Option<RevocationHead>,
    /// Operator-set cluster / environment name (`GossipConfig::cluster_name`), if any — read from
    /// the agent. Lets a federation fetcher tell which environment a node belongs to. `None` ⇒ omitted.
    pub cluster:         Option<String>,
}

/// Operator-supplied facets the substrate doesn't itself know: the public edge URLs, an optional
/// jurisdiction/locality string, the publish TTL, and (optionally) the revocation-log head.
#[derive(Clone, Debug, Default)]
pub struct FactsOptions {
    pub endpoints: Vec<String>,
    pub locality:  Option<String>,
    pub ttl_secs:  u64,
    /// WS-D / D3: the revocation head from `GossipAgent::revocation_head()`, if the operator wants
    /// to surface it in the federation edge. Decouples this crate from the `compliance` feature.
    pub revocation: Option<RevocationHead>,
}

impl AgentFacts {
    /// Build from a node's live substrate state (public API only). `None` if the node has no `tls`
    /// identity — AgentFacts are self-certified and require one. `capabilities` are this node's own
    /// advertised `cap/{self}/…` entries it has not stopped refreshing (a stale one, or one that
    /// doesn't decode as a [`Capability`](mycelium::Capability), e.g. a locality key, is skipped); they are sorted for a
    /// deterministic document.
    pub fn from_agent(agent: &GossipAgent, opts: &FactsOptions) -> Option<Self> {
        let identity_pubkey = agent.identity_public_key()?;
        let node_id = agent.node_id().to_string();

        // This node's own advertisements as the node judges them (`own_advertised`, staleness only): one it stopped
        // refreshing (read back from persisted state after a restart) is not certified, and one its HLC stamped
        // ahead of its wall clock is, since it serves it (#734's review, finding 3, and confirm round, C).
        let mut capabilities = Vec::new();
        for cap in agent.capabilities().own_advertised() {
            capabilities.push(CapabilityFact {
                namespace:     cap.namespace.to_string(),
                name:          cap.name.to_string(),
                schema_id:     cap.schema_id.as_ref().map(|s| s.to_string()),
                input_schema:  cap.input_schema.as_ref().map(|s| s.to_string()),
                output_schema: cap.output_schema.as_ref().map(|s| s.to_string()),
            });
        }
        capabilities.sort_by(|a, b| (&a.namespace, &a.name).cmp(&(&b.namespace, &b.name)));
        capabilities.dedup();

        Some(Self {
            node_id,
            identity_pubkey,
            capabilities,
            locality: opts.locality.clone(),
            endpoints: opts.endpoints.clone(),
            ttl_secs: opts.ttl_secs,
            issued_at_ms: now_ms(),
            revocation: opts.revocation.clone(),
            cluster: agent.cluster_name().map(str::to_string),
        })
    }
}

/// Map the stable [`AgentFacts`] to a NANDA-style AgentFacts JSON-LD document. **This is the only
/// place NANDA's (churning) field names appear** — a spec rename changes this function alone.
pub fn to_nanda_jsonld(facts: &AgentFacts) -> Value {
    let capabilities: Vec<Value> = facts
        .capabilities
        .iter()
        .map(|c| {
            let id = format!("{}/{}", c.namespace, c.name);
            let mut o = json!({ "id": id, "name": id });
            if let Some(s) = &c.schema_id {
                o["schemaId"] = json!(s);
            }
            if let Some(s) = &c.input_schema {
                o["inputSchema"] = serde_json::from_str(s).unwrap_or_else(|_| json!(s));
            }
            if let Some(s) = &c.output_schema {
                o["outputSchema"] = serde_json::from_str(s).unwrap_or_else(|_| json!(s));
            }
            o
        })
        .collect();

    let mut doc = json!({
        "@context":     "https://projectnanda.org/agentfacts/v0",
        "id":           format!("did:mycelium:{}", facts.node_id),
        "capabilities": capabilities,
        "endpoints":    { "static": facts.endpoints, "adaptive_resolver": facts.endpoints },
        "certification": {
            "scheme":    "self-certified",
            "alg":       "ed25519",
            "publicKey": b64().encode(facts.identity_pubkey),
        },
        "ttl":          facts.ttl_secs,
        "issuedAt":     facts.issued_at_ms,
    });
    if let Some(loc) = &facts.locality {
        doc["jurisdiction"] = json!(loc);
    }
    // Operator cluster / environment name — lets a fetcher tell which environment a node belongs to.
    if let Some(cluster) = &facts.cluster {
        doc["cluster"] = json!(cluster);
    }
    // WS-D / D3: surface the revocation-log head so a quilt fetcher can check key-set currency and
    // verify inclusion proofs against /gateway/transparency. No new authority — self-certified.
    if let Some(rev) = &facts.revocation {
        doc["certification"]["revocation"] = json!({ "root": rev.root, "count": rev.count });
    }
    doc
}

/// A self-signed AgentFacts document ready to publish at the edge. The signature is Ed25519 over
/// the canonical JSON bytes of `document`, by the node identity; a fetcher verifies it against
/// `public_key_b64` (self-certified — trust is the fetcher's decision).
#[derive(Clone, Debug, Serialize)]
pub struct SignedFacts {
    pub document:       Value,
    pub alg:            &'static str,
    pub public_key_b64: String,
    pub signature_b64:  String,
}

/// **The form a signature verified over** (#933, `deprecations.md` §248). An AgentFacts signature — the edge document's
/// and each CRDT field's — was made over `serde_json`'s rendering of the value, which a verifier rebuilds with its own
/// `serde_json`; that rendering is not a standard and changed in 1.0.157 (§201). RFC 8785 (JCS,
/// [`mycelium::canonical_json`], the client signature's form) is. This release verifies both — JCS first, the legacy
/// form where its bytes differ, counted ([`legacy_form_verified`]) — and still **signs the legacy form**, so a reader
/// on 2.44 keeps verifying what this node signs. The next release signs JCS; the one after refuses the legacy form.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactsForm {
    /// RFC 8785, with an integer literal beyond ±(2^53 − 1) refused ([`mycelium::canonical_json_exact`]).
    Jcs,
    /// `serde_json::to_vec` of the value: what every signer before the next release signs.
    Legacy,
}

/// The legacy-form bytes: `serde_json`'s deterministic (sorted-key) serialization. What [`signed_agent_facts`] and
/// [`publish_field`] sign in this release.
pub(crate) fn legacy_canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// The forms a verifier tries, in order, with their bytes: JCS, then the legacy form **only where its bytes differ**
/// — a value without an integral or large float (strings, booleans, safe integers) has one rendering, so it is verified
/// once and is not counted as legacy. A value holding an integer literal JCS would round has no JCS form: only the
/// legacy form, which binds the integer exactly.
///
/// Two values can share a form's bytes (JCS writes `2` and `2.0` alike), so whoever reads a verified record acts on the
/// value **parsed from the bytes that verified** ([`SignedFacts::verified_document`],
/// [`SignedField::verified_value`]), never on the value presented beside the signature.
pub(crate) fn candidate_forms(value: &Value) -> Vec<(FactsForm, Vec<u8>)> {
    let legacy = legacy_canonical(value);
    match mycelium::canonical_json_exact(value) {
        Ok(jcs) if jcs.as_bytes() == legacy.as_slice() => vec![(FactsForm::Jcs, legacy)],
        Ok(jcs) => vec![(FactsForm::Jcs, jcs.into_bytes()), (FactsForm::Legacy, legacy)],
        Err(_) => vec![(FactsForm::Legacy, legacy)],
    }
}

/// `[document legacy_signed, document no_jcs_form, field legacy_signed, field no_jcs_form]`.
static LEGACY: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

#[cfg(test)]
thread_local! {
    /// The same counts, for this thread only: a test asserts a delta no other test can cause.
    static THREAD_LEGACY: std::cell::Cell<[u64; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[cfg(test)]
pub(crate) fn thread_legacy_counts() -> [u64; 4] {
    THREAD_LEGACY.with(|c| c.get())
}

/// How many **verifications** this process made over the legacy form, by record and by why (#933). A rate, not a
/// number of records: a record read ten times counts ten. Process-wide, since start.
///
/// - `legacy_signed` (`document`, `field`): the record's legacy bytes differ from its RFC 8785 bytes and it verified
///   over the legacy ones — its signer signed the legacy form. Every signer does in this release, so this is non-zero
///   wherever a value holds an integral or large float; what matters is its reading after the release that signs JCS
///   (#1104), which must go flat before the release that refuses the legacy form.
/// - `no_jcs_form` (`document_no_jcs_form`, `field_no_jcs_form`): the value holds an integer literal beyond
///   ±(2^53 − 1), which has no JCS form, so only its exact legacy form was tried. No re-signing moves this count: what a
///   signer does with such a value is the next release's decision (#1104).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LegacyFormVerified {
    /// Edge documents ([`SignedFacts::verify`], [`claim`]) whose signer signed the legacy form.
    pub document: u64,
    /// CRDT fields ([`SignedField::verify`], [`read_verified_fields`], [`domain_facts`]) whose signer signed the legacy
    /// form.
    pub field: u64,
    /// Edge documents holding a value with no JCS form.
    pub document_no_jcs_form: u64,
    /// CRDT fields holding a value with no JCS form.
    pub field_no_jcs_form: u64,
}

/// The legacy-form counters ([`LegacyFormVerified`]); also on the `metrics` facade as
/// `mycelium_agentfacts_legacy_form_verified_total{record="document"|"field", reason="legacy_signed"|"no_jcs_form"}`.
pub fn legacy_form_verified() -> LegacyFormVerified {
    let n = |i: usize| LEGACY[i].load(Ordering::Relaxed);
    LegacyFormVerified { document: n(0), document_no_jcs_form: n(1), field: n(2), field_no_jcs_form: n(3) }
}

/// Count one legacy-form verification of a `"document"` or a `"field"`; `no_jcs_form` when the legacy form was the only
/// one tried ([`candidate_forms`]).
pub(crate) fn count_legacy(record: &'static str, no_jcs_form: bool) {
    let i = if record == "document" { 0 } else { 2 } + usize::from(no_jcs_form);
    LEGACY[i].fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    THREAD_LEGACY.with(|c| {
        let mut v = c.get();
        v[i] += 1;
        c.set(v);
    });
    let reason = if no_jcs_form { "no_jcs_form" } else { "legacy_signed" };
    metrics::counter!("mycelium_agentfacts_legacy_form_verified_total", "record" => record, "reason" => reason).increment(1);
}

/// The value a form's verified bytes say. A JCS number beyond ±(2^53 − 1) is read back as the double it is: the exact
/// form refuses an integer literal there, so every such number in JCS bytes was a float (`1e16` is written
/// `10000000000000000`). Read as an integer it would have no JCS form of its own, and a puller re-verifying what the
/// board serves would not reproduce the bytes.
pub(crate) fn parse_verified(form: FactsForm, bytes: &[u8]) -> Option<Value> {
    fn as_doubles(v: &mut Value) {
        match v {
            Value::Number(n) if n.as_u64().is_some_and(|u| u > (1 << 53) - 1) || n.as_i64().is_some_and(|i| i.unsigned_abs() > (1 << 53) - 1) => {
                if let Some(x) = n.as_f64().and_then(serde_json::Number::from_f64) {
                    *n = x;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(as_doubles),
            Value::Object(map) => map.values_mut().for_each(as_doubles),
            _ => {}
        }
    }
    let mut value: Value = serde_json::from_slice(bytes).ok()?;
    if form == FactsForm::Jcs {
        as_doubles(&mut value);
    }
    Some(value)
}

/// The first of `forms` whose bytes `verifies`, counting a legacy-form verification of `record`.
pub(crate) fn first_verified(forms: Vec<(FactsForm, Vec<u8>)>, record: &'static str, verifies: impl Fn(&[u8]) -> bool) -> Option<(FactsForm, Vec<u8>)> {
    let only = forms.len() == 1;
    let (form, bytes) = forms.into_iter().find(|(_, bytes)| verifies(bytes))?;
    if form == FactsForm::Legacy {
        count_legacy(record, only);
    }
    Some((form, bytes))
}

impl SignedFacts {
    /// Verify the self-signature: the signature is a valid Ed25519 signature over the document's canonical bytes,
    /// in either form ([`FactsForm`]), by the embedded public key. (Whether to *trust* that key is the caller's.)
    ///
    /// `true` says the bytes verified, not that `document` is them: JCS writes `2` and `2.0` alike, so a document
    /// rewritten from `2` to `2.0` still verifies. Act on [`verified_document`](Self::verified_document), the document
    /// parsed from the bytes that verified.
    pub fn verify(&self) -> bool {
        self.verified_form().is_some()
    }

    /// The form the self-signature verified over, or `None` if it verifies over neither (#933). A legacy-form
    /// verification is counted ([`legacy_form_verified`]).
    pub fn verified_form(&self) -> Option<FactsForm> {
        self.verified_bytes().map(|(form, _)| form)
    }

    /// The form the self-signature verified over **and the bytes it covers** — what [`claim`] files as the record's
    /// body. `None` if it verifies over neither form.
    pub fn verified_bytes(&self) -> Option<(FactsForm, Vec<u8>)> {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let pk = b64().decode(&self.public_key_b64).ok()?;
        let sig = b64().decode(&self.signature_b64).ok()?;
        let pk = <[u8; 32]>::try_from(pk.as_slice()).ok()?;
        let sig = Signature::from_bytes(&<[u8; 64]>::try_from(sig.as_slice()).ok()?);
        let vk = VerifyingKey::from_bytes(&pk).ok()?;
        first_verified(candidate_forms(&self.document), "document", |bytes| vk.verify(bytes, &sig).is_ok())
    }

    /// The form the self-signature verified over **and the document parsed from the bytes it covers** (#933's review):
    /// what a reader acts on. It equals `document` except where two values share the form's bytes — a signed `2`
    /// presented as `2.0` comes back `2`. `None` if the signature verifies over neither form.
    pub fn verified_document(&self) -> Option<(FactsForm, Value)> {
        let (form, bytes) = self.verified_bytes()?;
        Some((form, parse_verified(form, &bytes)?))
    }

    /// The document serialised as a JSON string (what an edge endpoint serves).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Build **and** self-sign this node's AgentFacts (the one-shot edge document). `None` if the node
/// has no `tls` identity. Run-dark: nothing is published until an operator calls this and serves
/// the result. Signed over the legacy form ([`FactsForm::Legacy`]) in this release, so a reader on 2.44 verifies it;
/// the next release signs JCS (#933, `deprecations.md` §248).
pub fn signed_agent_facts(agent: &GossipAgent, opts: &FactsOptions) -> Option<SignedFacts> {
    let facts = AgentFacts::from_agent(agent, opts)?;
    let document = to_nanda_jsonld(&facts);
    let signature = agent.sign_with_identity(&legacy_canonical(&document))?;
    let public_key = agent.identity_public_key()?;
    Some(SignedFacts {
        document,
        alg: "ed25519",
        public_key_b64: b64().encode(public_key),
        signature_b64: b64().encode(signature),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::{Capability, GossipAgent, GossipConfig, NodeId};
    use std::sync::Arc;
    use std::time::Duration;

    fn alloc_port() -> u16 {
        mycelium::test_util::alloc_port()
    }

    /// **The signed bytes of a large float are pinned, in both forms** (`deprecations.md` §201, §248). The legacy form
    /// is serde_json's own encoding, re-serialised by the verifier: serde_json 1.0.157 writes a positive exponent with a
    /// `+` (zmij); 1.0.143 wrote `1e16` (ryu). A signature made over one rendering fails against the other, so a change
    /// to it is a signature break and must be seen here first. The JCS form is RFC 8785's (#933), which no formatter
    /// change moves.
    #[test]
    fn the_signed_encoding_of_a_large_float_is_pinned() {
        assert_eq!(serde_json::to_string(&1e16f64).unwrap(), "1e+16");
        assert_eq!(serde_json::to_string(&1e-7f64).unwrap(), "1e-7");
        assert_eq!(serde_json::to_string(&1e15f64).unwrap(), "1000000000000000.0");
        let doc = serde_json::json!({"max_tokens": 1e16, "rate": 6.022e23, "small": 0.00001});
        assert_eq!(
            candidate_forms(&doc),
            vec![
                (FactsForm::Jcs, br#"{"max_tokens":10000000000000000,"rate":6.022e+23,"small":0.00001}"#.to_vec()),
                (FactsForm::Legacy, br#"{"max_tokens":1e+16,"rate":6.022e+23,"small":0.00001}"#.to_vec()),
            ],
        );
        assert_eq!(
            crate::crdt::SignedField::candidate_forms("f", &serde_json::json!(1e16), 7),
            vec![(FactsForm::Jcs, br#"{"f":"f","t":7,"v":10000000000000000}"#.to_vec()), (FactsForm::Legacy, br#"{"f":"f","t":7,"v":1e+16}"#.to_vec())],
        );
        // One rendering: verified once, never counted as legacy.
        assert_eq!(candidate_forms(&serde_json::json!({"b": "x", "a": 1})), vec![(FactsForm::Jcs, br#"{"a":1,"b":"x"}"#.to_vec())]);
        // An integer literal JCS would round has only the exact legacy form.
        assert_eq!(candidate_forms(&serde_json::json!(9007199254740993u64)), vec![(FactsForm::Legacy, b"9007199254740993".to_vec())]);
    }

    /// The document of #933's tests: an integral float (`2.0`, `1e15`) and a large one (`1e16`, `1e21`), nested, where
    /// RFC 8785 and `serde_json` write different bytes. (Member order is no source of difference: `serde_json`'s map is
    /// sorted, and the two orders differ only for a key outside the BMP against one in U+E000–U+FFFF.)
    pub(crate) fn divergent_document() -> Value {
        json!({"n": {"y": [1e21, "s"], "x": 2.0}, "mid": 1e15, "big": 1e16, "a": 2.0})
    }

    /// That document's RFC 8785 bytes, written out by hand rather than computed by the code under test.
    pub(crate) const DIVERGENT_DOCUMENT_JCS: &str = r#"{"a":2,"big":10000000000000000,"mid":1000000000000000,"n":{"x":2,"y":[1e+21,"s"]}}"#;

    pub(crate) fn signed_over(seed: u8, document: Value, bytes: &[u8]) -> SignedFacts {
        use ed25519_dalek::Signer;
        let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        SignedFacts {
            document,
            alg: "ed25519",
            public_key_b64: b64().encode(sk.verifying_key().to_bytes()),
            signature_b64: b64().encode(sk.sign(bytes).to_bytes()),
        }
    }

    /// **A document signed over its RFC 8785 form verifies** (#933). A signer that signs JCS — the next release's
    /// signer, or another language's — is read by this one. Seen failing first on 549b7a6b, where `verify` rebuilt only
    /// `serde_json`'s `{"a":2.0,"big":1e+16,…}`.
    #[test]
    fn a_document_signed_over_its_jcs_form_verifies() {
        let doc = divergent_document();
        assert_ne!(serde_json::to_string(&doc).unwrap(), DIVERGENT_DOCUMENT_JCS, "the two forms differ for this document");
        let facts = signed_over(0x07, doc, DIVERGENT_DOCUMENT_JCS.as_bytes());
        assert!(facts.verify(), "a JCS-signed document did not verify");
        let mut tampered = facts.clone();
        tampered.document["n"]["x"] = json!(3.0);
        assert!(!tampered.verify(), "a tampered JCS-signed document verified");
    }

    /// **A document signed over the legacy form still verifies, and is counted** (#933): this release's signers — and
    /// 2.44's — sign `serde_json`'s rendering, so a reader that took only JCS would drop every document holding an
    /// integral float. A JCS-signed one verifies as JCS and is not counted. Seen failing with the legacy branch of
    /// `candidate_forms` planted out (the legacy document read as `None`).
    #[test]
    fn a_document_signed_over_the_legacy_form_still_verifies_and_is_counted() {
        let doc = divergent_document();
        let legacy = serde_json::to_vec(&doc).unwrap();
        let before = thread_legacy_counts();
        let facts = signed_over(0x07, doc.clone(), &legacy);
        assert_eq!(facts.verified_form(), Some(FactsForm::Legacy), "a legacy-signed document did not verify");
        assert_eq!(thread_legacy_counts()[0], before[0] + 1, "a legacy-form verification was not counted as legacy_signed");
        assert_eq!(facts.verified_bytes().map(|(_, b)| b), Some(legacy), "the bytes it verified over");
        let jcs = signed_over(0x07, doc, DIVERGENT_DOCUMENT_JCS.as_bytes());
        let before = thread_legacy_counts();
        assert_eq!(jcs.verified_form(), Some(FactsForm::Jcs));
        assert_eq!(thread_legacy_counts(), before, "a JCS verification was counted as legacy");
        // A schema bound beyond 2^53 has no JCS form here; the legacy form binds it exactly, counted under its own label
        // (#933's review, L1): no re-signing moves it.
        let bound = json!({"capabilities": [{"inputSchema": {"maximum": u64::MAX}}], "rate": 2.0});
        let facts = signed_over(0x07, bound.clone(), &serde_json::to_vec(&bound).unwrap());
        assert_eq!(facts.verified_form(), Some(FactsForm::Legacy), "a u64::MAX schema bound did not verify");
        let after = thread_legacy_counts();
        assert_eq!((after[0], after[1]), (before[0], before[1] + 1), "counted as no_jcs_form, not legacy_signed");
    }

    /// **A signed integer rewritten as a float is read as the integer that was signed** (#933's review, M1). JCS writes
    /// `2` and `2.0` alike, so a document the owner signed as `{"slots":2}` and a member rewrote to `{"slots":2.0}`
    /// still verifies; the reader acts on the document parsed from the bytes that verified. A JCS-signed large float
    /// comes back the double it was, so a puller re-verifying it reproduces the bytes. Seen failing with
    /// `verified_document` planted to return `document` as presented.
    #[test]
    fn a_rewritten_document_is_read_as_the_bytes_that_verified() {
        let signed = signed_over(0x07, json!({"slots": 2.0, "zero": -0.0}), br#"{"slots":2,"zero":0}"#);
        assert!(signed.verify(), "the rewritten document verifies over the bytes the owner signed");
        let (form, doc) = signed.verified_document().expect("verifies");
        assert_eq!(form, FactsForm::Jcs);
        assert_eq!((doc["slots"].as_u64(), doc["zero"].as_u64()), (Some(2), Some(0)), "read the rewritten floats: {doc}");
        let jcs = signed_over(0x07, divergent_document(), DIVERGENT_DOCUMENT_JCS.as_bytes());
        let (_, doc) = jcs.verified_document().expect("verifies");
        assert_eq!(doc["big"], json!(1e16), "a JCS large float came back an integer");
        let served = SignedFacts { document: doc, ..jcs };
        assert_eq!(served.verified_form(), Some(FactsForm::Jcs), "what a reader got does not re-verify");
    }

    /// **A forged document fails under both forms** (#933): signed by another key, or over other bytes.
    #[test]
    fn a_forged_document_fails_under_both_forms() {
        let doc = divergent_document();
        let mut other_key = signed_over(0x07, doc.clone(), DIVERGENT_DOCUMENT_JCS.as_bytes());
        other_key.public_key_b64 = signed_over(0x08, doc.clone(), b"").public_key_b64;
        assert_eq!(other_key.verified_form(), None, "another key's document verified");
        let mut legacy_other_key = signed_over(0x07, doc.clone(), &serde_json::to_vec(&doc).unwrap());
        legacy_other_key.public_key_b64 = other_key.public_key_b64.clone();
        assert_eq!(legacy_other_key.verified_form(), None, "another key's legacy document verified");
        let other_bytes = signed_over(0x07, doc, br#"{"a":3}"#);
        assert_eq!(other_bytes.verified_form(), None, "a signature over other bytes verified");
    }

    /// **A JCS signature does not verify a swapped integer beyond 2^53** (#933). RFC 8785 writes `9007199254740993` as
    /// `9007199254740992`, so a signature over the JCS form of one would verify the other; the exact form refuses such a
    /// value, which then has only its legacy form. A guard, not fail-first (on 549b7a6b no JCS form was tried): seen
    /// failing with `canonical_json_exact` planted to `canonical_json`.
    #[test]
    fn a_jcs_signature_does_not_verify_a_swapped_unsafe_integer() {
        let facts = signed_over(0x07, json!({"id": 9007199254740993u64}), br#"{"id":9007199254740992}"#);
        assert_eq!(facts.verified_form(), None, "a JCS signature verified a swapped integer");
    }

    async fn tls_agent() -> (Arc<GossipAgent>, std::path::PathBuf) {
        let port = alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-af-{port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();
        (agent, cert_dir)
    }

    /// **A stale own advertisement is not reported** (#734's review, finding 3). A node restarted over persisted
    /// `cap/` entries it no longer refreshes would certify a capability it does not serve: the facts read every
    /// `cap/{self}/…` entry and never asked whether it had evaporated (three refresh intervals).
    #[tokio::test]
    async fn a_stale_own_advertisement_is_left_out_of_the_facts() {
        let (agent, cert_dir) = tls_agent().await;
        let _reg = agent.capabilities().advertise_capability(Capability::new("nlp", "summarize"), Duration::from_secs(5));
        let me = agent.node_id().clone();
        let stale = mycelium::CapEntry { capability: Capability::new("nlp", "gone"), refresh_interval_ms: 1_000 };
        let written = mycelium::sim_seam::wall_now_ms() - 60_000;
        mycelium_core::store::apply_and_notify(&agent.kv().core().kv_state, &mycelium_core::framing::make_gossip_update_stamped(
            &me, 5, Arc::from(format!("cap/{me}/nlp/gone").as_str()), stale.encode(), false, mycelium::hlc::pack(written, 0)));

        let opts = FactsOptions::default();
        let mut facts = None;
        for _ in 0..100 {
            if let Some(f) = AgentFacts::from_agent(&agent, &opts)
                && f.capabilities.iter().any(|c| c.name == "summarize")
            {
                facts = Some(f);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let facts = facts.expect("facts built with the advertised capability");
        let names: Vec<&str> = facts.capabilities.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["summarize"], "a stale own advertisement was certified");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// **An own advertisement stamped ahead is certified** (#734's confirm round, C): the facts judge this node's own
    /// entries as the node serves them — staleness only. With its HLC ahead of its wall clock, the symmetric
    /// `is_fresh` left out a skill the node was serving.
    #[tokio::test]
    async fn an_own_advertisement_stamped_ahead_is_certified() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let ahead = mycelium::CapEntry { capability: Capability::new("nlp", "ahead"), refresh_interval_ms: 1_000 };
        let written = mycelium::sim_seam::wall_now_ms() + 60_000;
        mycelium_core::store::apply_and_notify(&agent.kv().core().kv_state, &mycelium_core::framing::make_gossip_update_stamped(
            &me, 5, Arc::from(format!("cap/{me}/nlp/ahead").as_str()), ahead.encode(), false, mycelium::hlc::pack(written, 0)));
        let facts = AgentFacts::from_agent(&agent, &FactsOptions::default()).expect("a tls identity");
        let names: Vec<&str> = facts.capabilities.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["ahead"], "an own advertisement stamped ahead was left out");
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[tokio::test]
    async fn builds_signs_and_verifies_self_certified_facts() {
        let (agent, cert_dir) = tls_agent().await;

        // Advertise a capability so the facts have something to report.
        let _reg = agent.capabilities().advertise_capability(
            Capability::new("nlp", "summarize"),
            Duration::from_secs(5),
        );

        let opts = FactsOptions {
            endpoints: vec!["https://edge.example/.well-known/agent-facts.json".into()],
            locality: Some("eu-west".into()),
            ttl_secs: 300,
            ..Default::default()
        };

        // Poll until the advertised cap is visible, then build the signed document.
        let mut signed = None;
        for _ in 0..100 {
            if let Some(s) = signed_agent_facts(&agent, &opts)
                && s.document["capabilities"].as_array().map(|a| !a.is_empty()).unwrap_or(false)
            {
                signed = Some(s);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let signed = signed.expect("facts built with the advertised capability");

        // Self-signature verifies.
        assert!(signed.verify(), "self-signed facts verify against the embedded key");

        // The NANDA-shaped document carries the mapped fields.
        assert_eq!(signed.document["certification"]["scheme"], "self-certified");
        assert_eq!(signed.document["jurisdiction"], "eu-west");
        assert_eq!(signed.document["ttl"], 300);
        let caps = signed.document["capabilities"].as_array().unwrap();
        assert!(caps.iter().any(|c| c["id"] == "nlp/summarize"));

        // Tampering the document breaks the signature.
        let mut tampered = signed.clone();
        tampered.document["jurisdiction"] = json!("us-east");
        assert!(!tampered.verify(), "a tampered document fails verification");

        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    #[test]
    fn stable_struct_is_decoupled_from_nanda_names() {
        // The mapping is the only place NANDA names appear; the stable struct uses substrate names.
        let facts = AgentFacts {
            node_id: "127.0.0.1:9000".into(),
            identity_pubkey: [3u8; 32],
            capabilities: vec![CapabilityFact {
                namespace: "vision".into(),
                name: "detect".into(),
                schema_id: Some("acme/v1".into()),
                input_schema: None,
                output_schema: None,
            }],
            locality: None,
            endpoints: vec!["https://x/".into()],
            ttl_secs: 60,
            issued_at_ms: 1,
            revocation: None,
            cluster: None,
        };
        let doc = to_nanda_jsonld(&facts);
        assert_eq!(doc["@context"], "https://projectnanda.org/agentfacts/v0");
        assert_eq!(doc["id"], "did:mycelium:127.0.0.1:9000");
        assert_eq!(doc["capabilities"][0]["id"], "vision/detect");
        assert_eq!(doc["capabilities"][0]["schemaId"], "acme/v1");
        assert!(doc.get("jurisdiction").is_none(), "absent locality omits the field");
        assert!(doc["certification"].get("revocation").is_none(), "absent revocation omits the field");
    }

    #[test]
    fn revocation_head_surfaces_in_certification() {
        // WS-D / D3: an operator-supplied revocation head appears under certification.revocation.
        let facts = AgentFacts {
            node_id: "127.0.0.1:9000".into(),
            identity_pubkey: [3u8; 32],
            capabilities: vec![],
            locality: None,
            endpoints: vec![],
            ttl_secs: 60,
            issued_at_ms: 1,
            revocation: Some(RevocationHead { root: "ab12".into(), count: 2 }),
            cluster: Some("prod-eu".into()),
        };
        let doc = to_nanda_jsonld(&facts);
        assert_eq!(doc["certification"]["revocation"]["root"], "ab12");
        assert_eq!(doc["certification"]["revocation"]["count"], 2);
        // The operator cluster/environment name surfaces at the document root.
        assert_eq!(doc["cluster"], "prod-eu");
    }

    #[test]
    fn absent_cluster_is_omitted() {
        let facts = AgentFacts {
            node_id: "n".into(), identity_pubkey: [0u8; 32], capabilities: vec![],
            locality: None, endpoints: vec![], ttl_secs: 1, issued_at_ms: 1,
            revocation: None, cluster: None,
        };
        assert!(to_nanda_jsonld(&facts).get("cluster").is_none(), "no cluster name ⇒ field omitted");
    }
}

/// Ed25519 golden vector (the ed25519-dalek 2 → 3 upgrade, 2026-12-06): a document self-signed from a fixed seed, as
/// [`signed_agent_facts`] signs it, gives the signature ed25519-dalek 2.2.0 gave (pinned in
/// `tests/fixtures/ed25519/vectors.json`) and verifies through [`SignedFacts::verify`].
#[cfg(test)]
mod ed25519_golden {
    use super::*;

    #[test]
    fn a_self_signed_document_signs_the_pinned_bytes() {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[0x07; 32]);
        let document = serde_json::json!({"@context": "https://example.org/agentfacts", "id": "agent:10.0.0.2:7946", "skills": ["weather.forecast"]});
        let sig = mycelium_core::tls::sign_bytes(&sk, &legacy_canonical(&document));
        let facts = SignedFacts {
            document,
            alg: "ed25519",
            public_key_b64: b64().encode(sk.verifying_key().to_bytes()),
            signature_b64: b64().encode(sig),
        };
        assert!(facts.verify());
        let pinned: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/ed25519/vectors.json")).unwrap();
        assert_eq!(pinned["agentfacts.signed_facts"].as_str(), Some(facts.signature_b64.as_str()), "agentfacts.signed_facts: now {}", facts.signature_b64);
        let mine: Vec<&String> = pinned.as_object().unwrap().keys().filter(|k| k.starts_with("agentfacts.")).collect();
        assert_eq!(mine, ["agentfacts.signed_facts"], "an agentfacts.* entry this test does not check");
    }
}
