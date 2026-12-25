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
#[allow(deprecated)] // re-exported until 3.0
pub use crdt::publish_field;
pub use crdt::{
    domain_facts, read_verified_fields, try_publish_field, NodeFacts, SignedField, FACTS_PREFIX,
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

/// A capability schema as the document carries it: parsed, or as its **source text** where it does not parse or holds a
/// number of magnitude 2^53 or more, which has no RFC 8785 form a signature can bind (#1104). The node composes this
/// document, so it writes one capability's schema as text rather than leave the whole document unsigned; counted
/// ([`unsafe_numbers`]).
fn embedded_schema(text: &str) -> Value {
    match serde_json::from_str(text) {
        Ok(v) if mycelium::holds_unsafe_integer(&v) => {
            count_unsafe(Unsafe::SchemaAsText);
            json!(text)
        }
        Ok(v) => v,
        Err(_) => json!(text),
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
                o["inputSchema"] = embedded_schema(s);
            }
            if let Some(s) = &c.output_schema {
                o["outputSchema"] = embedded_schema(s);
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

/// A self-signed AgentFacts document ready to publish at the edge. Each signature is Ed25519 over
/// the canonical JSON bytes of `document`, by the node identity; a fetcher verifies it against
/// `public_key_b64` (self-certified — trust is the fetcher's decision). A fetcher rebuilds one from
/// what it pulled with [`from_served`](Self::from_served).
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct SignedFacts {
    pub document:       Value,
    pub alg:            &'static str,
    pub public_key_b64: String,
    /// Over the legacy form ([`FactsForm::Legacy`]), so a fetcher on 2.45 or older keeps verifying, for one release.
    pub signature_b64:  String,
    /// Over the RFC 8785 form ([`FactsForm::Jcs`]), tried first (#1104). `None` on a document an older node signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature_jcs_b64: Option<String>,
}

/// Why this node did not sign and publish an AgentFacts record ([`try_signed_agent_facts`], [`try_publish_field`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactsSignError {
    /// The node has no `tls` identity to sign with.
    NoIdentity,
    /// The value holds a number of magnitude 2^53 or more, which RFC 8785 cannot bind exactly: send it as a string.
    /// The rule is the client signature's ([`mycelium::holds_unsafe_integer`]). Counted ([`unsafe_numbers`]).
    UnsafeNumber,
    /// The field was signed but not queued for gossip (`KvHandle::set` answered `false`). Either nothing was stored (over
    /// the size limit, or the store's entry cap refused it), or it **is** stored here and the gossip queue was full, and
    /// peers get it by anti-entropy. Publishing again is safe in both.
    NotQueued,
}

impl std::fmt::Display for FactsSignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FactsSignError::NoIdentity => "this node has no tls identity to sign with",
            FactsSignError::UnsafeNumber => "a number of magnitude 2^53 or more cannot be signed exactly: send it as a string",
            FactsSignError::NotQueued => "not queued for gossip: refused by the store, or stored on this node only until anti-entropy spreads it",
        })
    }
}

impl std::error::Error for FactsSignError {}

/// **The form a signature verified over** (#933, `deprecations.md` §248). An AgentFacts signature — the edge document's
/// and each CRDT field's — was made over `serde_json`'s rendering of the value, which a verifier rebuilds with its own
/// `serde_json`; that rendering is not a standard and changed in 1.0.157 (§201). RFC 8785 (JCS,
/// [`mycelium::canonical_json`], the client signature's form) is. This release verifies both — JCS first, the legacy
/// form where its bytes differ, counted ([`legacy_form_verified`]) — and **signs both**, a JCS signature beside the
/// legacy one, so a reader on 2.45 or older keeps verifying what this node signs (#1104). The next release refuses the
/// legacy form.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactsForm {
    /// RFC 8785, with any number of magnitude 2^53 or more refused ([`mycelium::holds_unsafe_integer`]).
    Jcs,
    /// `serde_json::to_vec` of the value: what every signer up to 2.45 signed alone.
    Legacy,
}

/// The legacy-form bytes: `serde_json`'s deterministic (sorted-key) serialization, signed beside the JCS form for one
/// release.
pub(crate) fn legacy_canonical(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// The RFC 8785 bytes a signer signs and a verifier tries, or `None` for a value holding a number of magnitude 2^53 or
/// more, integer or integral float — the client signature's line (#1104). JCS writes `1e19` and `10000000000000000000`
/// alike; with both refused, a bare large integer in verified bytes can only be one a legacy signer meant.
pub(crate) fn jcs_canonical(value: &Value) -> Option<Vec<u8>> {
    (!mycelium::holds_unsafe_integer(value)).then(|| mycelium::canonical_json(value).into_bytes())
}

/// The forms a verifier tries, in order, with their bytes: JCS, then the legacy form **only where its bytes differ**
/// — a value without an integral or large float (strings, booleans, safe integers) has one rendering, so it is verified
/// once and is not counted as legacy. A value [`jcs_canonical`] refuses has only the legacy form.
///
/// Two values can share a form's bytes (JCS writes `2` and `2.0` alike), so whoever reads a verified record acts on the
/// value **parsed from the bytes that verified** ([`SignedFacts::verified_document`],
/// [`SignedField::verified_value`]), never on the value presented beside the signature.
pub(crate) fn candidate_forms(value: &Value) -> Vec<(FactsForm, Vec<u8>)> {
    let legacy = legacy_canonical(value);
    match jcs_canonical(value) {
        Some(jcs) if jcs == legacy => vec![(FactsForm::Jcs, legacy)],
        Some(jcs) => vec![(FactsForm::Jcs, jcs), (FactsForm::Legacy, legacy)],
        None => vec![(FactsForm::Legacy, legacy)],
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
///   over the legacy ones alone: it carried no JCS signature. Its signer is on 2.45 or older, **or a board served by a
///   node on 2.45 or older relayed it**, which drops the member it does not know. So this goes flat once every signer and
///   every node serving a board is upgraded, and must before the release that refuses the legacy form. Flat is necessary,
///   not proof: a record whose two forms are the same bytes verifies as JCS and is never counted, whoever signed it.
/// - `no_jcs_form` (`document_no_jcs_form`, `field_no_jcs_form`): the value holds a number of magnitude 2^53 or more,
///   which has no JCS form here, so only its legacy form was tried. An older signer's: this release refuses to sign one
///   ([`FactsSignError::UnsafeNumber`]).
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

/// What [`unsafe_numbers`] counts.
#[derive(Clone, Copy)]
pub(crate) enum Unsafe { FieldRefused = 0, DocumentRefused = 1, SchemaAsText = 2 }

static UNSAFE: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

#[cfg(test)]
thread_local! {
    static THREAD_UNSAFE: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

#[cfg(test)]
pub(crate) fn thread_unsafe_counts() -> [u64; 3] {
    THREAD_UNSAFE.with(|c| c.get())
}

pub(crate) fn count_unsafe(what: Unsafe) {
    UNSAFE[what as usize].fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    THREAD_UNSAFE.with(|c| {
        let mut v = c.get();
        v[what as usize] += 1;
        c.set(v);
    });
    let outcome = match what {
        Unsafe::FieldRefused => "field_refused",
        Unsafe::DocumentRefused => "document_refused",
        Unsafe::SchemaAsText => "schema_as_text",
    };
    metrics::counter!("mycelium_agentfacts_unsafe_number_total", "outcome" => outcome).increment(1);
}

/// How often this process met a number of magnitude 2^53 or more while signing, and what it did (#1104). Since start; a
/// document is built on every pull, so its two counts are rates of builds.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnsafeNumbers {
    /// Fields [`try_publish_field`] refused.
    pub field_refused: u64,
    /// Documents [`try_signed_agent_facts`] refused: a number outside a schema, such as a `ttl_secs` of `u64::MAX`.
    pub document_refused: u64,
    /// Capability schemas a document carried as their source text because they hold such a number (one that does not parse
    /// is carried as text too, and not counted).
    pub schema_as_text: u64,
}

/// The unsafe-number counters ([`UnsafeNumbers`]); also on the `metrics` facade as
/// `mycelium_agentfacts_unsafe_number_total{outcome="field_refused"|"document_refused"|"schema_as_text"}`.
pub fn unsafe_numbers() -> UnsafeNumbers {
    let n = |i: Unsafe| UNSAFE[i as usize].load(Ordering::Relaxed);
    UnsafeNumbers {
        field_refused: n(Unsafe::FieldRefused), document_refused: n(Unsafe::DocumentRefused), schema_as_text: n(Unsafe::SchemaAsText),
    }
}

/// The value the verified bytes say, parsed as they are. A number beyond ±(2^53 − 1) written as an integer reads back
/// as the integer: the only reading its signer can have meant, since only a legacy signer signs one ([`jcs_canonical`]).
pub(crate) fn parse_verified(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes).ok()
}

/// The first of `forms` whose bytes verify, counting a legacy-form verification of `record`: `verifies_jcs` is the
/// record's JCS signature, asked over the JCS form alone; `verifies` its first signature, asked over every form.
pub(crate) fn first_verified(
    forms: Vec<(FactsForm, Vec<u8>)>, record: &'static str, verifies_jcs: impl Fn(&[u8]) -> bool, verifies: impl Fn(&[u8]) -> bool,
) -> Option<(FactsForm, Vec<u8>)> {
    let only = forms.len() == 1;
    let (form, bytes) = forms.into_iter().find(|(form, bytes)| (*form == FactsForm::Jcs && verifies_jcs(bytes)) || verifies(bytes))?;
    if form == FactsForm::Legacy {
        count_legacy(record, only);
    }
    Some((form, bytes))
}

impl SignedFacts {
    /// Rebuild a document from the JSON an edge endpoint served, for a fetcher to [`verify`](Self::verify). `None` if it
    /// has no `document`, no `public_key_b64` or neither signature. One signature is enough, so a fetcher that uses this
    /// needs no change when a signer stops sending the legacy one; a signature that is not a string is read as absent.
    pub fn from_served(body: &Value) -> Option<Self> {
        let text = |k: &str| body.get(k)?.as_str().map(str::to_string);
        let (signature_b64, signature_jcs_b64) = (text("signature_b64"), text("signature_jcs_b64"));
        if signature_b64.is_none() && signature_jcs_b64.is_none() {
            return None;
        }
        Some(Self {
            document: body.get("document")?.clone(),
            alg: "ed25519",
            public_key_b64: text("public_key_b64")?,
            signature_b64: signature_b64.unwrap_or_default(),
            signature_jcs_b64,
        })
    }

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
        let pk = <[u8; 32]>::try_from(pk.as_slice()).ok()?;
        let vk = VerifyingKey::from_bytes(&pk).ok()?;
        let signature = |text: &str| {
            Some(Signature::from_bytes(&<[u8; 64]>::try_from(b64().decode(text).ok()?.as_slice()).ok()?))
        };
        let sig = signature(&self.signature_b64);
        let jcs = self.signature_jcs_b64.as_deref().and_then(signature);
        let over = |sig: &Option<Signature>, bytes: &[u8]| sig.as_ref().is_some_and(|s| vk.verify(bytes, s).is_ok());
        first_verified(candidate_forms(&self.document), "document", |bytes| over(&jcs, bytes), |bytes| over(&sig, bytes))
    }

    /// The form the self-signature verified over **and the document parsed from the bytes it covers** (#933's review):
    /// what a reader acts on. It equals `document` except where two values share the form's bytes — a signed `2`
    /// presented as `2.0` comes back `2`. `None` if the signature verifies over neither form.
    pub fn verified_document(&self) -> Option<(FactsForm, Value)> {
        let (form, bytes) = self.verified_bytes()?;
        Some((form, parse_verified(&bytes)?))
    }

    /// The document serialised as a JSON string (what an edge endpoint serves).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Build **and** self-sign this node's AgentFacts (the one-shot edge document). Run-dark: nothing is published until an
/// operator calls this and serves the result. Signed over both forms ([`FactsForm`]), so a fetcher on 2.45 or older
/// verifies it too (#1104). A capability schema holding a number of magnitude 2^53 or more is carried as its source
/// text; such a number anywhere else refuses the document ([`FactsSignError::UnsafeNumber`]).
pub fn try_signed_agent_facts(agent: &GossipAgent, opts: &FactsOptions) -> Result<SignedFacts, FactsSignError> {
    let facts = AgentFacts::from_agent(agent, opts).ok_or(FactsSignError::NoIdentity)?;
    let document = to_nanda_jsonld(&facts);
    let Some(jcs) = jcs_canonical(&document) else {
        count_unsafe(Unsafe::DocumentRefused);
        return Err(FactsSignError::UnsafeNumber);
    };
    let sign = |bytes: &[u8]| agent.sign_with_identity(bytes).map(|s| b64().encode(s)).ok_or(FactsSignError::NoIdentity);
    let public_key = agent.identity_public_key().ok_or(FactsSignError::NoIdentity)?;
    Ok(SignedFacts {
        signature_b64: sign(&legacy_canonical(&document))?,
        signature_jcs_b64: Some(sign(&jcs)?),
        document,
        alg: "ed25519",
        public_key_b64: b64().encode(public_key),
    })
}

/// [`try_signed_agent_facts`], with every refusal read as `None`.
#[deprecated(since = "2.46.0", note = "use try_signed_agent_facts, which says why a document was not signed")]
pub fn signed_agent_facts(agent: &GossipAgent, opts: &FactsOptions) -> Option<SignedFacts> {
    try_signed_agent_facts(agent, opts).ok()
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
        let doc = serde_json::json!({"max_tokens": 1e15, "rate": 2.5, "small": 0.000001});
        assert_eq!(
            candidate_forms(&doc),
            vec![
                (FactsForm::Jcs, br#"{"max_tokens":1000000000000000,"rate":2.5,"small":0.000001}"#.to_vec()),
                (FactsForm::Legacy, br#"{"max_tokens":1000000000000000.0,"rate":2.5,"small":1e-6}"#.to_vec()),
            ],
        );
        // A float of 2^53 or more has only the legacy form (#1104): JCS would write it as an integer's bytes.
        assert_eq!(
            crate::crdt::SignedField::candidate_forms("f", &serde_json::json!(1e16), 7),
            vec![(FactsForm::Legacy, br#"{"f":"f","t":7,"v":1e+16}"#.to_vec())],
        );
        // One rendering: verified once, never counted as legacy.
        assert_eq!(candidate_forms(&serde_json::json!({"b": "x", "a": 1})), vec![(FactsForm::Jcs, br#"{"a":1,"b":"x"}"#.to_vec())]);
        // An integer literal JCS would round has only the exact legacy form.
        assert_eq!(candidate_forms(&serde_json::json!(9007199254740993u64)), vec![(FactsForm::Legacy, b"9007199254740993".to_vec())]);
    }

    /// The document of #933's tests: an integral float (`2.0`, `1e15`, `9e15`) and a small one (`1e-6`), nested, where
    /// RFC 8785 and `serde_json` write different bytes. (Member order is no source of difference: `serde_json`'s map is
    /// sorted, and the two orders differ only for a key outside the BMP against one in U+E000–U+FFFF.)
    pub(crate) fn divergent_document() -> Value {
        json!({"n": {"y": [1e-6, "s"], "x": 2.0}, "mid": 1e15, "big": 9e15, "a": 2.0})
    }

    /// That document's RFC 8785 bytes, written out by hand rather than computed by the code under test.
    pub(crate) const DIVERGENT_DOCUMENT_JCS: &str = r#"{"a":2,"big":9000000000000000,"mid":1000000000000000,"n":{"x":2,"y":[0.000001,"s"]}}"#;

    pub(crate) fn signed_over(seed: u8, document: Value, bytes: &[u8]) -> SignedFacts {
        use ed25519_dalek::Signer;
        let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        SignedFacts {
            document,
            alg: "ed25519",
            public_key_b64: b64().encode(sk.verifying_key().to_bytes()),
            signature_b64: b64().encode(sk.sign(bytes).to_bytes()),
            signature_jcs_b64: None,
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
    /// still verifies; the reader acts on the document parsed from the bytes that verified. A number beyond 2^53 in them
    /// reads back as the integer they write, and what a reader got still verifies. Seen failing with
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
        assert_eq!(doc["big"].as_u64(), Some(9_000_000_000_000_000), "read as the integer the verified bytes write");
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

    /// **A document signed twice verifies over JCS, and over the legacy signature alone** (#1104).
    #[test]
    fn a_dual_signed_document_verifies_over_jcs_and_for_an_older_fetcher() {
        let doc = divergent_document();
        let legacy = signed_over(0x07, doc.clone(), &serde_json::to_vec(&doc).unwrap());
        let jcs = signed_over(0x07, doc, DIVERGENT_DOCUMENT_JCS.as_bytes()).signature_b64;
        let dual = SignedFacts { signature_jcs_b64: Some(jcs), ..legacy.clone() };
        let before = thread_legacy_counts();
        assert_eq!(dual.verified_form(), Some(FactsForm::Jcs));
        assert_eq!(thread_legacy_counts(), before, "a dual-signed document was counted as legacy");
        assert_eq!(legacy.verified_form(), Some(FactsForm::Legacy));
        let served = SignedFacts::from_served(&serde_json::from_str(&dual.to_json()).unwrap()).expect("round-trips");
        assert_eq!(served.verified_form(), Some(FactsForm::Jcs), "the served JSON lost the JCS signature");
        let older = SignedFacts::from_served(&serde_json::from_str(&legacy.to_json()).unwrap()).expect("an older node's document");
        assert_eq!((older.signature_jcs_b64.is_none(), older.verified_form()), (true, Some(FactsForm::Legacy)));
        // A signer that has stopped sending the legacy signature is read by this release's fetcher unchanged.
        let mut body: Value = serde_json::from_str(&dual.to_json()).unwrap();
        body.as_object_mut().unwrap().remove("signature_b64");
        let jcs_only = SignedFacts::from_served(&body).expect("one signature is enough");
        assert_eq!(jcs_only.verified_form(), Some(FactsForm::Jcs));
        body["signature_jcs_b64"] = json!(7);
        assert!(SignedFacts::from_served(&body).is_none(), "no signature at all was read as a document");
        let mut tampered = dual;
        tampered.document["a"] = json!(3.0);
        assert_eq!(tampered.verified_form(), None);
    }

    /// **One capability's unsignable schema does not take the document offline, and any other such number refuses it by
    /// name** (#1104). The schema is carried as its source text, counted; both signatures verify.
    #[tokio::test]
    async fn an_unsafe_schema_is_embedded_as_text_and_an_unsafe_ttl_refuses_the_document() {
        let (agent, cert_dir) = tls_agent().await;
        let schema = r#"{"maximum":18446744073709551615}"#;
        let _reg = agent.capabilities().advertise_capability(
            Capability::new("nlp", "count").with_input_schema(schema).with_output_schema(r#"{"maximum":2.0}"#), Duration::from_secs(5));
        let mut signed = None;
        for _ in 0..100 {
            if let Ok(s) = try_signed_agent_facts(&agent, &FactsOptions { ttl_secs: 60, ..Default::default() })
                && s.document["capabilities"].as_array().is_some_and(|c| !c.is_empty()) { signed = Some(s); break; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let before = thread_unsafe_counts();
        let refused = try_signed_agent_facts(&agent, &FactsOptions { ttl_secs: u64::MAX, ..Default::default() });
        let after = thread_unsafe_counts();
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let signed = signed.expect("the document was not signed");
        assert_eq!(signed.document["capabilities"][0]["inputSchema"], json!(schema), "not its source text");
        assert_eq!(signed.document["capabilities"][0]["outputSchema"], json!({"maximum": 2.0}), "a signable schema is embedded parsed");
        assert_eq!(signed.verified_form(), Some(FactsForm::Jcs));
        assert_eq!(SignedFacts { signature_jcs_b64: None, ..signed }.verified_form(), Some(FactsForm::Legacy), "an older fetcher drops it");
        assert_eq!(refused.err(), Some(FactsSignError::UnsafeNumber));
        assert_eq!((after[1], after[2]), (before[1] + 1, before[2] + 1), "the refusal and the schema are both counted");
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
            if let Ok(s) = try_signed_agent_facts(&agent, &opts)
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
/// [`try_signed_agent_facts`] signs its legacy form, gives the signature ed25519-dalek 2.2.0 gave (pinned in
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
            signature_jcs_b64: None,
        };
        assert!(facts.verify());
        let pinned: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/ed25519/vectors.json")).unwrap();
        assert_eq!(pinned["agentfacts.signed_facts"].as_str(), Some(facts.signature_b64.as_str()), "agentfacts.signed_facts: now {}", facts.signature_b64);
        let mine: Vec<&String> = pinned.as_object().unwrap().keys().filter(|k| k.starts_with("agentfacts.")).collect();
        assert_eq!(mine, ["agentfacts.signed_facts"], "an agentfacts.* entry this test does not check");
    }
}
