//! `mycelium-agentfacts` — WS-F **M16-A**: self-certified AgentFacts emission for a Mycelium
//! domain, the "sovereign patch" a NANDA-style discovery quilt **pulls** at the edge.
//!
//! A domain self-elects to publish (run-dark by default); a [`SignedFacts`] document is built from
//! **live substrate state** (this node's capabilities, locality, identity) and **self-signed by
//! the node Ed25519 identity** — no issuer/TRS authority (Core Principle 1; trust is the fetcher's
//! to decide). It is a superset of the A2A Agent Card Mycelium already serves.
//!
//! A document and a [`SignedField`] are signed in Mycelium's signing envelope ([`mycelium::sig`]), as two kinds of record
//! (`facts/document`, `facts/field`), each stating the fleet it comes from. How a fetcher that does not use this crate
//! checks one: `docs/reference/signatures.md`, *Checking AgentFacts from outside the fleet*.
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
use mycelium::sig::{self, domain, FleetId, OriginFleet, PublicKey};
use mycelium::GossipAgent;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

mod crdt;
mod http;
mod knowledge;
mod refused;
pub use crdt::{
    domain_facts, read_verified_fields, try_publish_field, NodeFacts, SignedField, FACTS_PREFIX,
};
pub use http::{agent_facts_routes, mount_agent_facts, AGENT_FACTS_PATH, DOMAIN_FACTS_PATH};
pub use knowledge::{ClaimError, claim, subject_for};
pub use refused::FactsRefused;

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
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `FactsOptions::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FactsOptions {
    pub endpoints: Vec<String>,
    pub locality:  Option<String>,
    /// The `max-age` of both routes, the `ttl` this node's document states, and the age past which a field is left off
    /// the domain board: publish each field again within it. Default [`DEFAULT_TTL_SECS`]. `0` is an empty board.
    pub ttl_secs:  u64,
    /// WS-D / D3: the revocation head from `GossipAgent::revocation_head()`, if the operator wants
    /// to surface it in the federation edge. Decouples this crate from the `compliance` feature.
    pub revocation: Option<RevocationHead>,
}

/// [`FactsOptions::ttl_secs`]'s default: five minutes.
pub const DEFAULT_TTL_SECS: u64 = 300;

impl Default for FactsOptions {
    fn default() -> Self {
        Self { endpoints: Vec::new(), locality: None, ttl_secs: DEFAULT_TTL_SECS, revocation: None }
    }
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

/// Would a reader's `serde_json` parse `body`? It stops at a nesting depth its writer does not, so a value that was
/// written is not always one that can be read back.
pub(crate) fn parses_back(body: &Value) -> bool {
    serde_json::from_str::<Value>(&body.to_string()).is_ok()
}

/// A capability schema as the document carries it: parsed, or as its **source text** where it does not parse, holds a
/// number of magnitude 2^53 or more, which has no RFC 8785 form a signature can bind (#1104), or nests too deeply for the
/// served body to be parsed back. The node composes this
/// document, so it writes one capability's schema as text rather than leave the whole document unsigned; counted
/// ([`unsafe_numbers`]).
fn embedded_schema(text: &str) -> Value {
    // Where a served body holds a schema: the depth above it is what matters.
    let served = |schema: &Value| json!({ "document": { "capabilities": [{ "inputSchema": schema }] } });
    let refused = match serde_json::from_str::<Value>(text) {
        Ok(v) if !mycelium::holds_unsafe_integer(&v) && parses_back(&served(&v)) => return v,
        Ok(_) => true,
        // `serde_json` names this error in its message only.
        Err(e) => e.to_string().starts_with("recursion limit exceeded"),
    };
    if refused {
        count_unsafe(Unsafe::SchemaAsText);
    }
    json!(text)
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

/// A self-signed AgentFacts document ready to publish at the edge. The signature is the node identity's, in the signing
/// envelope ([`mycelium::sig`]) as a `facts/document` of the fleet it states, over the document's RFC 8785 (JCS) bytes
/// ([`mycelium::canonical_json`]); a fetcher verifies it against `public_key_b64` (self-certified — trust is the
/// fetcher's decision). A fetcher rebuilds one from what it pulled with [`from_served`](Self::from_served).
#[non_exhaustive]
#[derive(Clone, Debug, Serialize)]
pub struct SignedFacts {
    pub document:       Value,
    /// The kind of record the signature is for: `facts/document`.
    pub domain:         &'static str,
    /// The id of the fleet the signer says it is of, 64 lowercase hex digits. The signature covers it: a document presented
    /// with another does not verify. **It is the signer's claim**, which anyone with a key of its own can make.
    pub fleet:          String,
    pub public_key_b64: String,
    /// The envelope's carried signature, base64: suite, key hint, signature (`docs/reference/signatures.md`).
    pub signature_b64:  String,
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
    /// The value nests too deeply for a puller to parse the domain board that would carry it (`serde_json` parses 127
    /// levels, five of them the board's): send it as a string. Counted ([`unsafe_numbers`]).
    TooDeep,
    /// The field was signed but not queued for gossip (`KvHandle::set` answered `false`). Either nothing was stored (over
    /// the size limit, or the store's entry cap refused it), or it **is** stored here and the gossip queue was full, and
    /// peers get it by anti-entropy. Publishing again is safe in both.
    NotQueued,
    /// The node's identity key changed while the document was built, at each of three tries: build it again.
    KeyChanged,
}

impl std::fmt::Display for FactsSignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FactsSignError::NoIdentity => "this node has no tls identity to sign with",
            FactsSignError::UnsafeNumber => "a number of magnitude 2^53 or more cannot be signed exactly: send it as a string",
            FactsSignError::TooDeep => "a value nested too deeply for a reader to parse: send it as a string",
            FactsSignError::NotQueued => "not queued for gossip: refused by the store, or stored on this node only until anti-entropy spreads it",
            FactsSignError::KeyChanged => "this node's identity key changed while the document was signed: try again",
        })
    }
}

impl std::error::Error for FactsSignError {}

/// The RFC 8785 bytes a signature covers, or `None` for a value holding a number of magnitude 2^53 or more, integer or
/// integral float — the client signature's line (#1104). A signer refuses such a value and a verifier refuses a record
/// holding one, so JCS bytes that verified never write a bare integer that large: how one would read does not arise.
///
/// Two values can still share these bytes (JCS writes `2` and `2.0` alike), so whoever reads a verified record acts on
/// the value **parsed from the bytes that verified** ([`SignedFacts::verified_as_stated`],
/// [`SignedField::verified_as_stated`]), never on the value presented beside the signature.
pub(crate) fn jcs_canonical(value: &Value) -> Option<Vec<u8>> {
    (!mycelium::holds_unsafe_integer(value)).then(|| mycelium::canonical_json(value).into_bytes())
}

/// What [`refused_records`] counts.
#[derive(Clone, Copy)]
pub(crate) enum Refused { Document = 0, Field = 1 }

static REFUSED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

#[cfg(test)]
thread_local! {
    /// The same counts, for this thread only: a test asserts a delta no other test can cause.
    static THREAD_REFUSED: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(crate) fn thread_refused_counts() -> [u64; 2] {
    THREAD_REFUSED.with(|c| c.get())
}

pub(crate) fn count_refused(record: Refused, why: FactsRefused) {
    REFUSED[record as usize].fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    THREAD_REFUSED.with(|c| {
        let mut v = c.get();
        v[record as usize] += 1;
        c.set(v);
    });
    let record = match record {
        Refused::Document => "document",
        Refused::Field => "field",
    };
    metrics::counter!("mycelium_agentfacts_records_refused_total", "record" => record, "reason" => why.code()).increment(1);
}

/// How many times this process read an AgentFacts record as absent because it did not verify, for any reason
/// [`FactsRefused`] names, or because it was too deep for the board's puller to parse. Process-wide, since start, and
/// a rate of reads, not a number of records: a refused field counts at each rendering of the board, at most about one a second. Not counted: a stale
/// field, and a field of a node whose keys this node does not know, which is not judged.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefusedRecords {
    /// Edge documents ([`SignedFacts::from_served`], [`verified_as_stated`](SignedFacts::verified_as_stated), [`claim`]).
    pub documents: u64,
    /// CRDT fields ([`SignedField::verified_as_stated`], [`verified_in`](SignedField::verified_in), [`read_verified_fields`], [`domain_facts`]).
    pub fields: u64,
}

/// The refused-record counters ([`RefusedRecords`]); also on the `metrics` facade as
/// `mycelium_agentfacts_records_refused_total{record="document"|"field",reason}`, the reason being [`FactsRefused::code`].
pub fn refused_records() -> RefusedRecords {
    let n = |r: Refused| REFUSED[r as usize].load(Ordering::Relaxed);
    RefusedRecords { documents: n(Refused::Document), fields: n(Refused::Field) }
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

/// How often this process met, while signing, a number of magnitude 2^53 or more or a value nested too deeply to be read
/// back, and what it did (#1104). Since start; a
/// document is built on every pull, so its two counts are rates of builds.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnsafeNumbers {
    /// Fields [`try_publish_field`] refused.
    pub field_refused: u64,
    /// Documents [`try_signed_agent_facts`] refused: a number outside a schema, such as a `ttl_secs` of `u64::MAX`.
    pub document_refused: u64,
    /// Capability schemas a document carried as their source text because they hold such a number or nest too deeply (one that is not JSON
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

/// The text form of a fleet id: 64 lowercase hex digits, the one spelling read.
pub(crate) fn fleet_of(text: &str) -> Option<FleetId> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut id = [0; 32];
    for (byte, pair) in id.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    FleetId::from_bytes(id)
}

impl SignedFacts {
    /// Rebuild a document from the JSON an edge endpoint served, for a fetcher to [verify](Self::verified_as_stated). Refused, saying
    /// what to do, when a member is missing or is not a string, when it is another kind of record, and when it is in the form
    /// a 2.x node signs. A body with a `document` that is refused is counted ([`refused_records`]); one without is not a
    /// record.
    pub fn from_served(body: &Value) -> Result<Self, FactsRefused> {
        let Some(document) = body.get("document") else { return Err(FactsRefused::Malformed) };
        let read = || {
            if body.get("fleet").is_none() && body.get("domain").is_none() {
                return Err(FactsRefused::NotThisForm);
            }
            let text = |k: &str| body.get(k).and_then(Value::as_str).ok_or(FactsRefused::Malformed);
            let domain = domain::FACTS_DOCUMENT.info().name;
            if text("domain")? != domain {
                return Err(FactsRefused::AnotherKind);
            }
            let (fleet, public_key_b64, signature_b64) = (text("fleet")?.into(), text("public_key_b64")?.into(), text("signature_b64")?.into());
            Ok(Self { document: document.clone(), domain, fleet, public_key_b64, signature_b64 })
        };
        read().inspect_err(|why| count_refused(Refused::Document, *why))
    }

    /// The document, if `public_key_b64`, the key served beside it, signed it **in the fleet it states**. The document's own
    /// `certification.publicKey`, where present, must be that key. Counted once a call if refused ([`refused_records`]).
    ///
    /// **It says that a holder of that key signed this, and no more.** Whoever makes a key can write any node and any fleet, so
    /// a reader that must know whose document this is compares `public_key_b64` with the key its operator gave it. The fleet id
    /// is not such a check. The document's age is the reader's to judge: `issuedAt`, in milliseconds, and `ttl`, in seconds.
    ///
    /// What comes back is parsed from the bytes the signature covers (#933's review), which is what a reader acts on. It equals
    /// `document` except where two values share those bytes: JCS writes `2` and `2.0` alike, so a signed `2` presented as `2.0`
    /// comes back `2`.
    pub fn verified_as_stated(&self) -> Result<Value, FactsRefused> {
        self.verified().map(|(_, document)| document)
    }

    /// The document's RFC 8785 bytes, once the signature over them holds as
    /// [`verified_as_stated`](Self::verified_as_stated) has it — what [`claim`] files as the record's body.
    pub fn verified_bytes_as_stated(&self) -> Result<Vec<u8>, FactsRefused> {
        self.verified().map(|(bytes, _)| bytes)
    }

    /// The signed bytes and the document they parse to: the one place a refusal is counted.
    fn verified(&self) -> Result<(Vec<u8>, Value), FactsRefused> {
        self.check().inspect_err(|why| count_refused(Refused::Document, *why))
    }

    fn check(&self) -> Result<(Vec<u8>, Value), FactsRefused> {
        let fleet = fleet_of(&self.fleet).ok_or(FactsRefused::Malformed)?;
        let key = b64().decode(&self.public_key_b64).map_err(|_| FactsRefused::Malformed)?;
        let key = PublicKey::from_bytes(sig::Suite::Ed25519, &key).map_err(FactsRefused::Key)?;
        let signature = sig::Signature::from_base64(&self.signature_b64).map_err(FactsRefused::Signature)?;
        let bytes = jcs_canonical(&self.document).ok_or(FactsRefused::UnsafeNumber)?;
        sig::verify(&domain::FACTS_DOCUMENT, OriginFleet(fleet), &[key], &bytes, &signature).map_err(FactsRefused::Signature)?;
        let document: Value = serde_json::from_slice(&bytes).map_err(|_| FactsRefused::TooDeep)?;
        // Whoever signs can write any key inside: a copy signed by another key must not still name its first owner's.
        let named = document.get("certification").and_then(|c| c.get("publicKey"));
        if named.is_some_and(|k| k.as_str() != Some(self.public_key_b64.as_str())) {
            return Err(FactsRefused::AnotherKeyNamed);
        }
        Ok((bytes, document))
    }

    /// The document serialised as a JSON string (what an edge endpoint serves).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Build **and** self-sign this node's AgentFacts (the one-shot edge document). Run-dark: nothing is published until an
/// operator calls this and serves the result. Signed over the document's RFC 8785 bytes, in the signing envelope. A capability schema
/// holding a number of magnitude 2^53 or more, or nested too deeply to be read back, is carried as its source text; such a
/// number anywhere else refuses the document ([`FactsSignError::UnsafeNumber`]).
///
/// The identity key is read more than once on the way, so a rotation in between would name one key inside and serve
/// another, which every reader refuses: the result is checked as a reader checks it, and built again if it fails.
pub fn try_signed_agent_facts(agent: &GossipAgent, opts: &FactsOptions) -> Result<SignedFacts, FactsSignError> {
    readable(|| sign_facts_once(agent, opts))
}

/// The first of three builds that a reader would accept, or the build's own error.
fn readable(mut build: impl FnMut() -> Result<SignedFacts, FactsSignError>) -> Result<SignedFacts, FactsSignError> {
    for _ in 0..3 {
        let signed = build()?;
        if signed.check().is_ok() {
            return Ok(signed);
        }
    }
    Err(FactsSignError::KeyChanged)
}

fn sign_facts_once(agent: &GossipAgent, opts: &FactsOptions) -> Result<SignedFacts, FactsSignError> {
    let facts = AgentFacts::from_agent(agent, opts).ok_or(FactsSignError::NoIdentity)?;
    let document = to_nanda_jsonld(&facts);
    let Some(jcs) = jcs_canonical(&document) else {
        count_unsafe(Unsafe::DocumentRefused);
        return Err(FactsSignError::UnsafeNumber);
    };
    let signature = agent.sign_origin(&domain::FACTS_DOCUMENT, &jcs).ok_or(FactsSignError::NoIdentity)?;
    let fleet = agent.fleet_id().ok_or(FactsSignError::NoIdentity)?;
    let public_key = agent.identity_public_key().ok_or(FactsSignError::NoIdentity)?;
    Ok(SignedFacts {
        signature_b64: signature.to_base64(),
        document,
        domain: domain::FACTS_DOCUMENT.info().name,
        fleet: fleet.to_string(),
        public_key_b64: b64().encode(public_key),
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

    /// **The signed bytes are RFC 8785's, pinned as literals** (`deprecations.md` §201, §265), so no change of
    /// `serde_json`'s number formatter moves a signature; a number of 2^53 or more, float or integer, has none.
    #[test]
    fn the_signed_encoding_of_a_large_float_is_pinned() {
        let doc = json!({"max_tokens": 1e15, "rate": 2.5, "small": 0.000001});
        assert_eq!(jcs_canonical(&doc).unwrap(), br#"{"max_tokens":1000000000000000,"rate":2.5,"small":0.000001}"#);
        assert_eq!(jcs_canonical(&json!({"b": "x", "a": 1})).unwrap(), br#"{"a":1,"b":"x"}"#);
        for unsafe_number in [json!(1e16), json!(9007199254740993u64), json!(9007199254740992.0)] {
            assert_eq!(jcs_canonical(&unsafe_number), None, "{unsafe_number}");
        }
    }

    /// **A bare integer of 2^53 or more never appears in bytes that verified** (the question #1104 left open: would it
    /// read as an integer or as a double?). For every number a record can present, either it has no signed form, or its
    /// signed bytes parse to a value without such an integer, which signs to the same bytes again. And a signature made
    /// over bytes that do write one verifies for no presentation of it. Seen failing with `jcs_canonical` planted to
    /// refuse integer literals only (`canonical_json_exact`): `1e16` verified and read back as an integer.
    #[test]
    fn a_bare_integer_beyond_2_53_never_appears_in_verified_bytes() {
        let round_trips = |v: &Value| {
            if let Some(bytes) = jcs_canonical(v) {
                let read: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(!mycelium::holds_unsafe_integer(&read), "{v} reads back as {read}");
                assert_eq!(jcs_canonical(&read), Some(bytes), "{v} does not sign to the same bytes again");
            }
        };
        const LIMIT: u64 = 1 << 53;
        for n in [0, 1, LIMIT - 1, LIMIT, LIMIT + 1, i64::MAX as u64, 10_000_000_000_000_000_000, u64::MAX] {
            round_trips(&json!(n));
            round_trips(&json!(n as f64));
            round_trips(&json!(-(n as f64)));
            round_trips(&json!((n as i64).wrapping_neg()));
        }
        // Doubles over the whole range, by bit pattern, from a fixed seed.
        let mut bits = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..50_000 {
            bits = bits.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let f = f64::from_bits(bits);
            if f.is_finite() {
                round_trips(&json!(f));
                round_trips(&json!((f % 1e17).trunc()));
            }
        }
        for (written, presented) in [
            ("9007199254740992", vec![json!(LIMIT), json!(9007199254740992.0), json!(LIMIT + 1)]),
            ("10000000000000000", vec![json!(10_000_000_000_000_000u64), json!(1e16)]),
            ("10000000000000000000", vec![json!(10_000_000_000_000_000_000u64), json!(1e19)]),
            ("-9007199254740992", vec![json!(-(LIMIT as i64)), json!(-9007199254740992.0)]),
        ] {
            for value in presented {
                let facts = signed_over(0x07, json!({ "n": value }), format!(r#"{{"n":{written}}}"#).as_bytes());
                assert_eq!(facts.verified_as_stated(), Err(FactsRefused::UnsafeNumber), "bytes writing {written} verified for {}", facts.document);
            }
        }
    }

    /// The document of #933's tests: an integral float (`2.0`, `1e15`, `9e15`) and a small one (`1e-6`), nested, where
    /// RFC 8785 and `serde_json` write different bytes. (Member order is no source of difference: `serde_json`'s map is
    /// sorted, and the two orders differ only for a key outside the BMP against one in U+E000–U+FFFF.)
    pub(crate) fn divergent_document() -> Value {
        json!({"n": {"y": [1e-6, "s"], "x": 2.0}, "mid": 1e15, "big": 9e15, "a": 2.0})
    }

    /// That document's RFC 8785 bytes, written out by hand rather than computed by the code under test.
    pub(crate) const DIVERGENT_DOCUMENT_JCS: &str = r#"{"a":2,"big":9000000000000000,"mid":1000000000000000,"n":{"x":2,"y":[0.000001,"s"]}}"#;

    /// The fleet of the records signed without an agent.
    pub(crate) fn origin() -> OriginFleet {
        OriginFleet(FleetId::from_bytes([0xf1; 32]).unwrap())
    }

    /// `document`, with a document's signature over `bytes`, whatever they say.
    pub(crate) fn signed_over(seed: u8, document: Value, bytes: &[u8]) -> SignedFacts {
        let key = sig::SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[seed; 32]));
        SignedFacts {
            document,
            domain: domain::FACTS_DOCUMENT.info().name,
            fleet: origin().0.to_string(),
            public_key_b64: b64().encode(key.public().as_bytes()),
            signature_b64: sig::sign(&domain::FACTS_DOCUMENT, origin(), &key, bytes).unwrap().to_base64(),
        }
    }

    /// The vectors the SDKs' suites read too.
    pub(crate) fn vector() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/agentfacts/vector.json")).unwrap()
    }

    /// **A document signed over its RFC 8785 form verifies** (#933). A signer that signs JCS — the next release's
    /// signer, or another language's — is read by this one. Seen failing first on 549b7a6b, where `verify` rebuilt only
    /// `serde_json`'s `{"a":2.0,"big":1e+16,…}`.
    #[test]
    fn a_document_signed_over_its_jcs_form_verifies() {
        let doc = divergent_document();
        assert_ne!(serde_json::to_string(&doc).unwrap(), DIVERGENT_DOCUMENT_JCS, "the two forms differ for this document");
        let facts = signed_over(0x07, doc, DIVERGENT_DOCUMENT_JCS.as_bytes());
        assert!(facts.verified_as_stated().is_ok(), "a JCS-signed document did not verify");
        let mut tampered = facts.clone();
        tampered.document["n"]["x"] = json!(3.0);
        assert!(!tampered.verified_as_stated().is_ok(), "a tampered JCS-signed document verified");
    }

    /// **A document signed over `serde_json`'s rendering alone does not verify** (#1104, `deprecations.md` §265). RFC 8785
    /// is the one signed form, and the refusal is counted; one that verifies is not. Seen failing first on f2f12ccf,
    /// where the legacy form was a second candidate.
    #[test]
    fn a_document_signed_over_the_serde_json_form_is_refused() {
        let doc = divergent_document();
        let facts = signed_over(0x07, doc.clone(), &serde_json::to_vec(&doc).unwrap());
        let before = thread_refused_counts();
        assert!(!facts.verified_as_stated().is_ok(), "a legacy-signed document verified");
        assert_eq!(thread_refused_counts(), [before[0] + 1, before[1]], "a refused document was not counted once");
        // An integer beyond 2^53 has no RFC 8785 form: the exact bytes under the signer's own key are refused too.
        let bound = json!({"capabilities": [{"inputSchema": {"maximum": u64::MAX}}]});
        let facts = signed_over(0x07, bound.clone(), &serde_json::to_vec(&bound).unwrap());
        assert!(!facts.verified_as_stated().is_ok(), "a document holding a number with no RFC 8785 form verified");
        let before = thread_refused_counts();
        assert!(signed_over(0x07, doc, DIVERGENT_DOCUMENT_JCS.as_bytes()).verified_as_stated().is_ok());
        assert_eq!(thread_refused_counts(), before, "a verified document was counted as refused");
    }

    /// **A signed integer rewritten as a float is read as the integer that was signed** (#933's review, M1). JCS writes
    /// `2` and `2.0` alike, so a document the owner signed as `{"slots":2}` and a member rewrote to `{"slots":2.0}`
    /// still verifies; the reader acts on the document parsed from the bytes that verified, and what a reader got still
    /// verifies. Seen failing with the verifier planted to return `document` as presented.
    #[test]
    fn a_rewritten_document_is_read_as_the_bytes_that_verified() {
        let signed = signed_over(0x07, json!({"slots": 2.0, "zero": -0.0}), br#"{"slots":2,"zero":0}"#);
        assert!(signed.verified_as_stated().is_ok(), "the rewritten document verifies over the bytes the owner signed");
        let doc = signed.verified_as_stated().expect("verifies");
        assert_eq!((doc["slots"].as_u64(), doc["zero"].as_u64()), (Some(2), Some(0)), "read the rewritten floats: {doc}");
        let jcs = signed_over(0x07, divergent_document(), DIVERGENT_DOCUMENT_JCS.as_bytes());
        let doc = jcs.verified_as_stated().expect("verifies");
        assert_eq!(doc["big"].as_u64(), Some(9_000_000_000_000_000), "read as the integer the verified bytes write");
        let served = SignedFacts { document: doc, ..jcs };
        assert!(served.verified_as_stated().is_ok(), "what a reader got does not re-verify");
    }

    /// **A forged document fails** (#933): signed by another key, or over other bytes.
    #[test]
    fn a_forged_document_fails() {
        let doc = divergent_document();
        let mut other_key = signed_over(0x07, doc.clone(), DIVERGENT_DOCUMENT_JCS.as_bytes());
        other_key.public_key_b64 = signed_over(0x08, doc.clone(), b"").public_key_b64;
        assert!(!other_key.verified_as_stated().is_ok(), "another key's document verified");
        assert!(!signed_over(0x07, doc, br#"{"a":3}"#).verified_as_stated().is_ok(), "a signature over other bytes verified");
    }

    /// **A JCS signature does not verify a swapped integer beyond 2^53** (#933). RFC 8785 writes `9007199254740993` as
    /// `9007199254740992`, so a signature over the JCS form of one would verify the other; such a value has no signed
    /// form. Seen failing with `jcs_canonical`'s refusal planted out.
    #[test]
    fn a_jcs_signature_does_not_verify_a_swapped_unsafe_integer() {
        let facts = signed_over(0x07, json!({"id": 9007199254740993u64}), br#"{"id":9007199254740992}"#);
        assert!(!facts.verified_as_stated().is_ok(), "a JCS signature verified a swapped integer");
    }

    /// **A document is read in one form, and what is not in it says what to do** (`deprecations.md` §279): the fleet it states
    /// is covered by the signature, one without a member is not read, and a genuine one a 2.x node served is refused by that
    /// name. Its key verifies the plain Ed25519 signature it carries, which is what makes it genuine.
    #[test]
    fn a_document_in_another_form_is_refused_by_name() {
        let facts = signed_over(0x07, divergent_document(), DIVERGENT_DOCUMENT_JCS.as_bytes());
        let body: Value = serde_json::from_str(&facts.to_json()).unwrap();
        let members: Vec<&str> = body.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(members, ["document", "domain", "fleet", "public_key_b64", "signature_b64"]);
        let read = |edit: &dyn Fn(&mut Value)| {
            let mut body = body.clone();
            edit(&mut body);
            SignedFacts::from_served(&body).and_then(|f| f.verified_as_stated()).err().map(FactsRefused::code)
        };
        assert_eq!(read(&|_| ()), None);
        assert_eq!(read(&|b| b["fleet"] = json!("ab".repeat(32))), Some("signature"), "the fleet is not signed");
        assert_eq!(read(&|b| b["fleet"] = json!("AB".repeat(32))), Some("malformed"));
        assert_eq!(read(&|b| b["domain"] = json!("facts/field")), Some("another_kind"));
        for member in ["domain", "fleet", "public_key_b64", "signature_b64"] {
            assert_eq!(read(&|b| { b.as_object_mut().unwrap().remove(member); }), Some("malformed"), "without {member}");
            assert_eq!(read(&|b| b[member] = json!(7)), Some("malformed"), "{member} not a string");
        }
        assert_eq!(read(&|b| *b = vector()["document_of_2x"].clone()), Some("not_this_form"));
        // Dressed as this form, its plain signature is still not one.
        assert_eq!(read(&|b| { *b = vector()["document_of_2x"].clone(); b["domain"] = json!("facts/document"); b["fleet"] = json!(facts.fleet); }), Some("suite_unknown"));
        assert!(FactsRefused::NotThisForm.to_string().contains("upgrade that node to 3.0"));
    }

    /// `depth` nested arrays: `[[…]]`.
    pub(crate) fn nested(depth: usize) -> Value {
        (1..depth).fold(json!([]), |v, _| json!([v]))
    }

    /// **A schema too deep to be read back is carried as its source text, counted, and the served document parses and
    /// verifies** (`deprecations.md` §265). At the exact boundary: `serde_json` parses 127 levels, and a schema sits four
    /// below the top of the served body, so 123 is embedded parsed and 124 as text; one it cannot parse at all (128) is
    /// counted too. Seen failing first on b57ef057: at 124 the body did not parse, at 125 it did not verify.
    #[tokio::test]
    async fn a_schema_too_deep_to_be_read_back_is_carried_as_text() {
        let (agent, cert_dir) = tls_agent().await;
        let mut seen = Vec::new();
        for depth in [123, 124, 125, 127, 128] {
            let schema = nested(depth).to_string();
            let reg = agent.capabilities().advertise_capability(
                Capability::new("nlp", format!("d{depth}")).with_input_schema(schema.clone()), Duration::from_secs(5));
            let mut found = None;
            for _ in 0..100 {
                let before = thread_unsafe_counts()[2];
                let facts = try_signed_agent_facts(&agent, &FactsOptions { ttl_secs: 60, ..Default::default() }).expect("signed");
                let counted = thread_unsafe_counts()[2] - before;
                let caps = facts.document["capabilities"].as_array().unwrap();
                if caps.len() == 1 && caps[0]["id"] == format!("nlp/d{depth}") { found = Some((facts, counted)); break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            drop(reg);
            let (facts, counted) = found.expect("advertised");
            let as_text = facts.document["capabilities"][0]["inputSchema"] == json!(schema);
            let served = serde_json::from_str::<Value>(&facts.to_json()).ok().map(|b| SignedFacts::from_served(&b).and_then(|f| f.verified_as_stated()));
            seen.push((depth, as_text, counted, matches!(served, Some(Ok(_)))));
        }
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(seen, [(123, false, 0, true), (124, true, 1, true), (125, true, 1, true), (127, true, 1, true), (128, true, 1, true)], "(depth, as text, counted, read back)");
    }

    /// **A key rotation while a document is built never serves one that readers refuse**: a build naming the old key
    /// inside and served under the new one is built again, and three such in a row are an error, never a document.
    #[test]
    fn a_document_built_across_a_key_rotation_is_built_again() {
        let naming = |inner: u8, signer: u8| {
            let key = |s: u8| b64().encode(ed25519_dalek::SigningKey::from_bytes(&[s; 32]).verifying_key().to_bytes());
            let doc = json!({"id": "did:mycelium:127.0.0.1:9000", "certification": {"publicKey": key(inner)}});
            let bytes = jcs_canonical(&doc).unwrap();
            signed_over(signer, doc, &bytes)
        };
        let mut builds = 0;
        let served = readable(|| { builds += 1; Ok(if builds == 1 { naming(1, 2) } else { naming(2, 2) }) }).expect("the second build");
        assert!(builds == 2 && served.verified_as_stated().is_ok(), "{builds} builds");
        assert_eq!(readable(|| Ok(naming(1, 2))).err(), Some(FactsSignError::KeyChanged));
        assert_eq!(readable(|| Err(FactsSignError::NoIdentity)).err(), Some(FactsSignError::NoIdentity), "a build's own error is not retried");
    }

    /// **A document that names another key inside is refused** (`deprecations.md` §265): `certification.publicKey`, where
    /// present, must be the key the signature is verified under, or a copy signed by someone else still names the
    /// original owner's key. One that names none is not affected. Seen failing first on b57ef057: the copy verified.
    #[test]
    fn a_document_naming_another_key_inside_is_refused() {
        let with = |inner: Option<Value>| {
            let mut doc = json!({"id": "did:mycelium:127.0.0.1:9000", "certification": {"scheme": "self-certified"}});
            if let Some(k) = inner { doc["certification"]["publicKey"] = k; }
            let bytes = jcs_canonical(&doc).unwrap();
            signed_over(0x07, doc, &bytes)
        };
        let key = |seed| json!(signed_over(seed, json!({}), b"").public_key_b64);
        assert!(with(None).verified_as_stated().is_ok() && with(Some(key(0x07))).verified_as_stated().is_ok());
        for inner in [key(0x08), json!(null), json!(7), json!("")] {
            let before = thread_refused_counts()[0];
            let f = with(Some(inner.clone()));
            assert!(!f.verified_as_stated().is_ok(), "verified while naming {inner} inside");
            assert_eq!((f.verified_as_stated(), claim(&f, 1).err()), (Err(FactsRefused::AnotherKeyNamed), Some(ClaimError::BadSignature)));
            assert_eq!(thread_refused_counts()[0], before + 3, "each of the three reads counts once");
        }
    }

    /// **Every served document that is not read is counted, once** (`deprecations.md` §265): one with no signature or key,
    /// or one that is not a string, by `from_served`; one whose signature is good and which does not parse, by the
    /// verifier. A body with no `document` is not a record. Seen failing first on b57ef057: none was counted, and the
    /// last answered `true` to `verify`.
    #[test]
    fn a_served_document_that_is_not_read_is_counted_once() {
        let good: Value = serde_json::from_str(&signed_over(0x07, json!({"a": 1}), br#"{"a":1}"#).to_json()).unwrap();
        let read = |edit: &dyn Fn(&mut Value)| {
            let mut body = good.clone();
            edit(&mut body);
            let before = thread_refused_counts()[0];
            let read = SignedFacts::from_served(&body).and_then(|f| f.verified_as_stated()).is_ok();
            (read, thread_refused_counts()[0] - before)
        };
        let drop_member = |v: &mut Value, k: &str| { v.as_object_mut().unwrap().remove(k); };
        assert_eq!(read(&|_| ()), (true, 0));
        assert_eq!(read(&|b| drop_member(b, "signature_b64")), (false, 1), "no signature");
        assert_eq!(read(&|b| b["signature_b64"] = json!(7)), (false, 1), "a signature that is not a string");
        assert_eq!(read(&|b| drop_member(b, "public_key_b64")), (false, 1), "no key");
        assert_eq!(read(&|b| b["signature_b64"] = json!("AAAA")), (false, 1), "a signature that is not one");
        assert_eq!(read(&|b| drop_member(b, "document")), (false, 0), "not a document");
        let deep = nested(128);
        let facts = signed_over(0x07, deep.clone(), &jcs_canonical(&deep).unwrap());
        let before = thread_refused_counts()[0];
        assert!(!facts.verified_as_stated().is_ok(), "a document no reader can parse verified");
        assert_eq!(facts.verified_as_stated(), Err(FactsRefused::TooDeep));
        assert_eq!(thread_refused_counts()[0], before + 2, "counted once a call");
    }

    /// **One capability's unsignable schema does not take the document offline, and any other such number refuses it by
    /// name** (#1104). The schema is carried as its source text, counted; the document verifies.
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
        assert!(signed.verified_as_stated().is_ok());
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
        assert!(signed.verified_as_stated().is_ok(), "self-signed facts verify against the embedded key");

        // The NANDA-shaped document carries the mapped fields.
        assert_eq!(signed.document["certification"]["scheme"], "self-certified");
        assert_eq!(signed.document["jurisdiction"], "eu-west");
        assert_eq!(signed.document["ttl"], 300);
        let caps = signed.document["capabilities"].as_array().unwrap();
        assert!(caps.iter().any(|c| c["id"] == "nlp/summarize"));

        // Tampering the document breaks the signature.
        let mut tampered = signed.clone();
        tampered.document["jurisdiction"] = json!("us-east");
        assert!(!tampered.verified_as_stated().is_ok(), "a tampered document fails verification");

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
