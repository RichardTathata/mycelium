//! **A signed grant decision** (identity-and-lifecycle I3, D3 and D5): a supervisor holding a client certificate signs
//! its answer to a grant request — issue, refuse or revoke — and any gateway carrying it under `grant:relay` delivers
//! it to the node it is addressed to, which verifies it and records **the signer** as the decision's actor.
//!
//! The signed bytes name the decider, the node the decision is addressed to, the request's holder and id, the decision
//! and its terms (an issue's `ttl_secs`, a refusal's or revocation's reason), and the decider's clock
//! ([`grant_decision_message`]). The addressed node verifies, in order: the signature under the key it carries, that
//! key the decider's current client key here (`client_cert::client_key_standing`) — else `not_the_decider`; the
//! holder and request the same as the route's path — else `decision_retargeted`; the addressed node itself — else
//! `not_addressed_here`; the clock inside the caller envelope's window — else `stale`. The decision routes take one
//! claim per request on this node (`http/grants.rs`), so concurrent copies are answered once, and a replay of a signed
//! decision inside its window finds the request already answered or already revoked — in this node's own record of
//! its answers (`grant_spent`, I7-S's second PR), whatever the KV holds.
//!
//! **What the signature names** (identity-and-lifecycle I7-S, PR 1; the maintainer's decisions of 2026-11-20). Since
//! I7-S a decision names **what its decider saw**: the request's tool, resource, arguments digest and expiry, in one
//! block ([`Shown`]) signed after the grade ([`grant_decision_message_shown`]). The addressed node compares the block
//! with its own copy of the request record, field by field, and refuses a difference by name
//! (`decision_names_another_request`, `http/grants.rs`): a member who rewrites the record after the decider read it
//! no longer moves the decision onto another request. A consent decider's decision names the block or is refused
//! (`decision_shown_missing`); a service's that names nothing is refused by default (`decision_names_nothing`;
//! `gateway_accept_unnamed_decisions`, one release, counted, `deprecations.md` §123). A decision with no block has
//! exactly the bytes it had before, so every earlier signature stands.
//!
//! **The replay** (#813's review, F1, 2026-11-19; open from I3 until I7-S's second PR): the answer a replay "found"
//! was `…/issued`, a KV record any member can tombstone — with it gone, the same signed body was admitted again within
//! the freshness window (up to 900 s of node time at the default drift: 300 s plus drift behind, the drift ahead).
//! Since I7-S's second PR the addressed node answers from its own record of the answers it gave
//! ([`grant_spent`](super::grant_spent): a journal under `[persistence]`, never gossiped, folded at start), so a
//! tombstone re-opens nothing; a node with no journal fences its start (`decision_predates_start`), and
//! `mycelium_core::tls::CONSENT_DECISION_DOES_NOT_NAME_WHAT_WAS_SHOWN` is `false`.
//!
//! ## The grade (identity-and-lifecycle I7: P1, P2, P4 as H2 revised it, P7)
//!
//! A decider is one of two kinds, told apart by its principal and bound to its key's kind:
//!
//! - a **service**, `token:{issuer}/{name}`, signing with its client certificate's Ed25519 key (`k` 32 bytes, `sig`
//!   64). Its decision is recorded `signed_with.grade = "service"`. Its body names no grade (a pre-I7 SDK's body, which
//!   verifies unchanged) or names `service`; any other grade is refused;
//! - a **consent principal**, `consent:{issuer}/{name}`, signing with the P-256 key its consent certificate names
//!   (`k` the 65-byte uncompressed point, `sig` an ASN.1 DER ECDSA signature over SHA-256). Its body **names its
//!   grade** — a body without one is refused before anything else is checked — and the grade must be the one in the
//!   **certificate at the principal's mark**, or the decision is refused. A key of the other kind under either
//!   principal is refused: a service key is never a consent key.
//!
//! The grade is inside the signed message ([`grant_decision_message_graded`]), so a relay cannot alter it.
//!
//! **What the grade says.** A consent grade is *what the operator who issued the certificate was told* about where
//! the key lives; the fleet CA signed that statement, and no verifier can observe it (S-presence: a software key and
//! an Enclave key verify alike). So [`SignedWith`] carries `grade_source: "operator"` beside a consent grade, and this
//! node's promise is only what it checked itself: the signature, the certificate's chain and standing, and that the
//! body's grade is the certificate's. `service` is read from the kind of certificate the key is in
//! (`grade_source: "certificate_scheme"`).
//!
//! **The provisional gate.** While the grade extension's OID is provisional — it is not since the registered PEN
//! 67762, so the gate is open in every build, closed only by a test's switch —
//! (`mycelium_core::tls::consent_grade_oid_open`), a build that is not a test build refuses a consent decider's
//! decision by name (`consent_grade_oid_provisional`) before it reads a key or checks a signature, and
//! `mycelium_core::tls::verify_consent_p256` verifies nothing.
//!
//! `recording` is accepted only in a `sim` build.
//!
//! **The grade is bound outside the KV** (the maintainer's decision of 2026-11-17; #810's review, finding 1). The
//! decision routes admit a consent decision only when three statements agree: the grade the signed body names, the
//! grade of the certificate this node read (both checked here), and the grade the gateway's own
//! `gateway_consent_principals` entry accepts for the principal (`http/grants.rs`, `decision_grade_not_accepted`,
//! counted). The certificate is a KV record: a member can write an older, genuine one back, and a node that never
//! read the newer one would take its grade. The entry is the operator's configuration, which no member writes — so a
//! node never relies on which certificate reached it first.

use serde::{Deserialize, Serialize};

/// Domain tag of the signed message.
pub const GRANT_DECISION_TAG: &[u8] = b"mycelium.gateway/grant-decision/1";

/// A decision's signature, sent as the decision body's `signed` field.
///
/// `#[non_exhaustive]` (#810's review, finding 6; as critique plan CR12 did for the configuration structs): outside
/// this crate, build one with [`sign_grant_decision`], [`sign_grant_decision_graded`] or [`SignedDecision::from_parts`]
/// (a signer this crate does not hold the key of — a consent key's), so a field added later breaks no caller. A
/// struct literal is refused (`docs/guide/deprecations.md` §118).
///
/// ```
/// let d = mycelium::SignedDecision::from_parts("consent:fleet/richard", "127.0.0.1:7946", "token:fleet/forecaster", "r1", 1, "a2V5", "c2ln", Some("tty"))
///     .naming(mycelium::Shown::new("weather.forecast", "tool:weather.forecast@127.0.0.1:7946", "ab12", 2));
/// assert_eq!((d.grade.as_deref(), d.shown.as_ref().map(|s| s.tool.as_str())), (Some("tty"), Some("weather.forecast")));
/// ```
///
/// The same fields as a literal do not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let d = mycelium::SignedDecision { decider: "consent:fleet/richard".into(), node: "127.0.0.1:7946".into(), agent: "token:fleet/forecaster".into(), request: "r1".into(), t: 1, k: "a2V5".into(), sig: "c2ln".into(), grade: Some("tty".into()) };
/// # let _ = d;
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SignedDecision {
    /// The principal who decided, as its client certificate names it (`token:{issuer}/{name}`).
    pub decider: String,
    /// The node the decision is addressed to: its node id, as `GET /health` reports it.
    pub node: String,
    /// The request's holder, as a principal (`node:…` or a client principal), never its hex key segment.
    pub agent: String,
    /// The request id.
    pub request: String,
    /// The decider's wall clock (ms) when it signed.
    pub t: u64,
    /// Base64 of the decider's key: a service's client-certificate Ed25519 key (32 bytes), or a consent principal's
    /// P-256 point (65 bytes, uncompressed X9.63 — identity-and-lifecycle I7).
    pub k: String,
    /// Base64 of the signature over [`grant_decision_message_graded`]: Ed25519 (64 bytes) under a service key, ASN.1
    /// DER ECDSA over SHA-256 under a consent key.
    pub sig: String,
    /// The grade the signer names, inside the signature (identity-and-lifecycle I7). Absent from a service's body (a
    /// pre-I7 body), or `service` there; **required** of a consent principal, and equal to its certificate's. Never
    /// empty. Serialised only when present, so a pre-I7 body is byte-for-byte what it was — and a node before I7
    /// refuses a body that carries it (unknown field), so verifiers are upgraded before a signer names a grade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<String>,
    /// **What the decider saw** (identity-and-lifecycle I7-S): the request's tool, resource, arguments digest and
    /// expiry, inside the signature after the grade — so a block requires a grade. The addressed node compares it
    /// with its own copy of the request record and refuses a difference by name. Serialised only when present, so a
    /// body without it is byte-for-byte what it was — and a node before I7-S refuses a body that carries it (unknown
    /// field), so the gateways are upgraded before a signer names the block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<Shown>,
}

/// **What a decider saw of a grant request** (identity-and-lifecycle I7-S, D1): the four fields of the request record
/// a grant is issued from. Signed inside a decision ([`SignedDecision::shown`]) or, for a bearer's unsigned decision,
/// sent beside it (`shown` in the decision body, D4); either way the addressed node compares each field with its own
/// record and refuses a difference, naming the field.
///
/// The digest is the record's **string**, compared byte for byte: a node never recomputes it (it may hold no
/// arguments), and a request recorded under the pre-I3 digest form (`deprecations.md` §93) is named in that form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Shown {
    /// The tool the request names.
    pub tool: String,
    /// The resource, `tool:{tool}@{node}`.
    pub resource: String,
    /// The arguments digest, as the record writes it.
    pub arguments_digest: String,
    /// When the request lapses (the record's `expires_at_ms`): the node refuses the decision as `expired` from this
    /// value too.
    pub request_expires_at_ms: u64,
}

impl Shown {
    /// The block's marker in the signed message: room for later fields under another version.
    pub const MARKER: &'static str = "shown/1";

    /// A block from its fields.
    pub fn new(tool: impl Into<String>, resource: impl Into<String>, arguments_digest: impl Into<String>, request_expires_at_ms: u64) -> Self {
        Self { tool: tool.into(), resource: resource.into(), arguments_digest: arguments_digest.into(), request_expires_at_ms }
    }

    /// The block a request record names — a row of `GET /gateway/grants/pending` or a `grant_request` event: its
    /// `tool`, `resource`, `arguments_digest` and `expires_at_ms`. `None` when one is absent or not of its type.
    pub fn from_record(record: &serde_json::Value) -> Option<Self> {
        Some(Self::new(record["tool"].as_str()?, record["resource"].as_str()?, record["arguments_digest"].as_str()?, record["expires_at_ms"].as_u64()?))
    }

    /// The first field in which `self` and `other` differ, by its name in the block, or `None` when they are equal.
    pub fn differs_from(&self, other: &Self) -> Option<&'static str> {
        if self.tool != other.tool {
            Some("tool")
        } else if self.resource != other.resource {
            Some("resource")
        } else if self.arguments_digest != other.arguments_digest {
            Some("arguments_digest")
        } else if self.request_expires_at_ms != other.request_expires_at_ms {
            Some("request_expires_at_ms")
        } else {
            None
        }
    }
}

/// The grade a service's decision is recorded with (identity-and-lifecycle I7): a `token:` decider signing with its
/// client certificate's Ed25519 key. Not a consent grade — no consent certificate carries it.
pub const GRADE_SERVICE: &str = "service";

/// Every grade a decision can be recorded with (identity-and-lifecycle I7): [`GRADE_SERVICE`] and the consent grades
/// (`mycelium_core::tls::ConsentGrade`, as literals: this is read in every build). A rule's `signed_with` names
/// some of these; any other string is refused, since such a rule would apply to no decision.
pub const KNOWN_GRADES: [&str; 4] = [GRADE_SERVICE, "os_presence(macos, unbound)", "tty", "recording"];

/// **Which key signed a decision, and the grade recorded with it** (identity-and-lifecycle I7) — on the answer's
/// record and the evidence record (`signed_with`), and on the [`ActionEnvelope`](crate::ActionEnvelope) the decision
/// is evaluated with.
///
/// `grade` is never an observation of how the decision was made. For a consent key it is **what the operator who
/// issued the consent certificate was told** about where the key lives (`grade_source: "operator"`): the fleet CA
/// signed that statement, the node that verified the decision checked that the signed body names the same grade, and
/// nobody in the fleet can check the statement itself (P1, H2) — a `tty` decision may have been signed by any process
/// running as the user, the agent whose request it approves included (P7's residual), and an `os_presence(macos,
/// unbound)` one proves at most that a person was present, not what they were shown (P5). For a service key the grade
/// is `service`, read from the kind of certificate the key is in (`grade_source: "certificate_scheme"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SignedWith {
    /// The signing key's kind: `ed25519` (a service's client-certificate key) or `p256` (a consent key).
    pub key: String,
    /// `service`, or the consent certificate's grade (`os_presence(macos, unbound)`, `tty`, `recording`).
    pub grade: String,
    /// Who the grade is the statement of: `operator` (a consent certificate's grade: the issuer's host was told it)
    /// or `certificate_scheme` (`service`: the key is in a client certificate).
    pub grade_source: String,
    /// **Which certificate the grade was read from**: its issuance (ms, the certificate's serial) — the principal's
    /// mark when the decision was verified (#810's review, finding 2). After a re-issue over the same key the record
    /// path holds only the newer certificate, so this is what lets an auditor tell which of the key's certificates
    /// the node's statement was about. `None` only where the node no longer held the mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_issued_ms: Option<u64>,
    /// The SHA-256 of that certificate's DER, lower-case hex, for a consent key (the certificate was read to take its
    /// grade). `None` for a service key, whose certificate is not read at the decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_sha256: Option<String>,
}

impl SignedWith {
    /// `key` value: a service's Ed25519 client-certificate key.
    pub const KEY_ED25519: &'static str = "ed25519";
    /// `key` value: a consent principal's P-256 key.
    pub const KEY_P256: &'static str = "p256";
    /// `grade_source` value: the grade is the certificate issuer's statement of what it was told.
    pub const SOURCE_OPERATOR: &'static str = "operator";
    /// `grade_source` value: the grade follows from the kind of certificate the key is in.
    pub const SOURCE_CERTIFICATE_SCHEME: &'static str = "certificate_scheme";

    /// A service decider's: Ed25519, `service`.
    pub fn service() -> Self {
        Self { key: Self::KEY_ED25519.into(), grade: GRADE_SERVICE.into(), grade_source: Self::SOURCE_CERTIFICATE_SCHEME.into(), certificate_issued_ms: None, certificate_sha256: None }
    }

    /// A consent decider's: P-256, the grade its certificate carries — the operator's statement.
    pub fn consent(grade: impl Into<String>) -> Self {
        Self { key: Self::KEY_P256.into(), grade: grade.into(), grade_source: Self::SOURCE_OPERATOR.into(), certificate_issued_ms: None, certificate_sha256: None }
    }

    /// Naming the certificate the grade was read from: its issuance and, when it was read, its digest.
    pub fn from_certificate(mut self, issued_ms: Option<u64>, sha256: Option<String>) -> Self {
        self.certificate_issued_ms = issued_ms;
        self.certificate_sha256 = sha256;
        self
    }

    /// The key's kind, the grade and whose statement it is — without the certificate it was read from.
    pub fn same_grade_as(&self, other: &Self) -> bool {
        (&self.key, &self.grade, &self.grade_source) == (&other.key, &other.grade, &other.grade_source)
    }
}

/// Whether `principal` is a consent principal (`consent:{issuer}/{name}`, identity-and-lifecycle I7).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn is_consent_principal(principal: &str) -> bool {
    principal.starts_with("consent:")
}

/// Whether a `recording` consent grade is accepted by a build: only a `sim` build's (identity-and-lifecycle I7).
pub fn recording_grade_accepted_when(sim_build: bool) -> bool {
    sim_build
}

/// A decision's key, decoded by its kind (identity-and-lifecycle I7, P2).
#[cfg(feature = "tls")]
enum DeciderKey {
    Ed25519([u8; 32], [u8; 64]),
    P256(Box<[u8; 65]>, Vec<u8>),
}

/// The longest ASN.1 DER ECDSA P-256 signature: a SEQUENCE of two 33-byte INTEGERs.
#[cfg(feature = "tls")]
const P256_DER_SIG_MAX: usize = 72;

#[cfg(feature = "tls")]
impl DeciderKey {
    /// `k` and `sig` decoded by `k`'s length: 32 bytes is an Ed25519 key with a 64-byte signature, 65 a P-256 point
    /// with a DER signature. Anything else is `None`.
    fn decode(signed: &SignedDecision) -> Option<Self> {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let (k, sig) = (b64.decode(&signed.k).ok()?, b64.decode(&signed.sig).ok()?);
        match k.len() {
            32 => Some(Self::Ed25519(k.try_into().ok()?, sig.try_into().ok()?)),
            65 if !sig.is_empty() && sig.len() <= P256_DER_SIG_MAX => Some(Self::P256(Box::new(k.try_into().ok()?), sig)),
            _ => None,
        }
    }

    fn verifies(&self, msg: &[u8]) -> bool {
        match self {
            Self::Ed25519(key, sig) => crate::tls::verify_bytes(key, msg, sig),
            // Gated: `false` in a build that reads no consent certificate.
            Self::P256(point, sig) => mycelium_core::tls::verify_consent_p256(point, msg, sig),
        }
    }
}

/// The bytes a decider signs: [`GRANT_DECISION_TAG`], then the decider, the addressed node, the holder, the request,
/// the decision (`issue`, `refuse` or `revoke`), an issue's `ttl_secs` in decimal (empty when absent) and the reason
/// (empty when absent) — each as a `u32` little-endian length and its bytes — then `issued_at_ms` as a `u64`
/// little-endian. **Published format**: the SDKs compute it, and `tests/fixtures/decision/vector.json` pins it in all
/// three languages. This is the message of a decision naming **no grade**; [`grant_decision_message_graded`] is the
/// whole format.
#[allow(clippy::too_many_arguments)]
pub fn grant_decision_message(
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
) -> Vec<u8> {
    grant_decision_message_shown(decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, None, None)
}

/// [`grant_decision_message`] with the signer's **grade** (identity-and-lifecycle I7): when `grade` is `Some`, a `u32`
/// little-endian length and the grade's bytes follow `issued_at_ms`; when it is `None` nothing follows, so a decision
/// naming no grade has exactly the message it had before I7 and every signature over it stands. An empty grade is no
/// grade a verifier accepts (a signed decision naming `""` is refused), and this writes it as its zero length.
/// **Published format**, pinned with and without a grade in `tests/fixtures/decision/vector.json`.
#[allow(clippy::too_many_arguments)]
pub fn grant_decision_message_graded(
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
    grade: Option<&str>,
) -> Vec<u8> {
    grant_decision_message_shown(decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, grade, None)
}

/// [`grant_decision_message_graded`] with **what the decider saw** (identity-and-lifecycle I7-S, D1): when `shown` is
/// `Some`, after the grade come [`Shown::MARKER`], the tool, the resource and the arguments digest — each a `u32`
/// little-endian length and its bytes — then the request's `expires_at_ms` as a `u64` little-endian. When it is
/// `None` nothing follows the grade, so every earlier signature stands. **A block requires a grade**: a verifier
/// refuses a body naming the block without one (`decision_shown_ungraded`). **Published format**, pinned in
/// `tests/fixtures/decision/vector.json` (`shown`).
#[allow(clippy::too_many_arguments)]
pub fn grant_decision_message_shown(
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
    grade: Option<&str>,
    shown: Option<&Shown>,
) -> Vec<u8> {
    let ttl = ttl_secs.map(|t| t.to_string()).unwrap_or_default();
    let mut out = GRANT_DECISION_TAG.to_vec();
    for part in [decider, node, agent, request, decision, ttl.as_str(), reason.unwrap_or("")] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part.as_bytes());
    }
    out.extend_from_slice(&issued_at_ms.to_le_bytes());
    if let Some(grade) = grade {
        out.extend_from_slice(&(grade.len() as u32).to_le_bytes());
        out.extend_from_slice(grade.as_bytes());
    }
    if let Some(shown) = shown {
        for part in [Shown::MARKER, shown.tool.as_str(), shown.resource.as_str(), shown.arguments_digest.as_str()] {
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
            out.extend_from_slice(part.as_bytes());
        }
        out.extend_from_slice(&shown.request_expires_at_ms.to_le_bytes());
    }
    out
}

impl SignedDecision {
    /// A signed decision from its parts, as a signer outside this crate assembles one: `k` and `sig` base64 (see the
    /// fields), `grade` the grade named inside the signature, if any. Nothing is checked here; the node the decision
    /// is addressed to verifies it.
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        decider: impl Into<String>,
        node: impl Into<String>,
        agent: impl Into<String>,
        request: impl Into<String>,
        t: u64,
        k: impl Into<String>,
        sig: impl Into<String>,
        grade: Option<&str>,
    ) -> Self {
        Self { decider: decider.into(), node: node.into(), agent: agent.into(), request: request.into(), t, k: k.into(), sig: sig.into(), grade: grade.map(str::to_string), shown: None }
    }

    /// The same decision naming what its decider saw (identity-and-lifecycle I7-S): `sig` must be over the message
    /// with the block ([`grant_decision_message_shown`]).
    pub fn naming(mut self, shown: Shown) -> Self {
        self.shown = Some(shown);
        self
    }

    /// Whether `sig` is a signature under `k` over this decision — the signed fields, the decision's terms and the
    /// grade the body names — for re-verifying a record afterwards (an evidence record's `signed_decision`, a
    /// refusal's or revocation's `signed`). It checks the signature only, under the key's kind (Ed25519, or P-256 for
    /// a consent key): whether `k` was the decider's current key at `t`, and whether the grade is its certificate's,
    /// are read from the decider's `sys/client-cert/` records. `false` for a body naming an empty grade, and for a
    /// consent key's signature in a build that reads no consent certificate (the provisional gate).
    #[cfg(feature = "tls")]
    pub fn verify_signature(&self, decision: &str, ttl_secs: Option<u64>, reason: Option<&str>) -> bool {
        if self.grade.as_deref() == Some("") || (self.shown.is_some() && self.grade.is_none()) {
            return false;
        }
        let Some(key) = DeciderKey::decode(self) else { return false };
        key.verifies(&self.message(decision, ttl_secs, reason))
    }

    /// The bytes this decision's signature is over, for `decision` and its terms.
    pub fn message(&self, decision: &str, ttl_secs: Option<u64>, reason: Option<&str>) -> Vec<u8> {
        grant_decision_message_shown(&self.decider, &self.node, &self.agent, &self.request, decision, ttl_secs, reason, self.t, self.grade.as_deref(), self.shown.as_ref())
    }
}

/// Sign a decision with `key` as `decider`, at `issued_at_ms`, naming no grade (a service's decision is recorded
/// `service` either way).
#[cfg(feature = "tls")]
#[allow(clippy::too_many_arguments)]
pub fn sign_grant_decision(
    key: &ed25519_dalek::SigningKey,
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
) -> SignedDecision {
    sign_grant_decision_graded(key, decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, None)
}

/// [`sign_grant_decision`] naming `grade` inside the signature (identity-and-lifecycle I7). An Ed25519 key is a
/// service's, whose only grade is [`GRADE_SERVICE`]: a verifier refuses any other from it. A consent key's signer is
/// `dev`'s (I7's later PR), not this function.
#[cfg(feature = "tls")]
#[allow(clippy::too_many_arguments)]
pub fn sign_grant_decision_graded(
    key: &ed25519_dalek::SigningKey,
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
    grade: Option<&str>,
) -> SignedDecision {
    sign_with(key, decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, grade, None)
}

/// [`sign_grant_decision`] **naming what the decider saw** (identity-and-lifecycle I7-S): the block `shown`, after the
/// grade [`GRADE_SERVICE`] — a block requires a grade, and an Ed25519 key is a service's. What a gateway after I7-S
/// admits by default from a service decider.
#[cfg(feature = "tls")]
#[allow(clippy::too_many_arguments)]
pub fn sign_grant_decision_naming(
    key: &ed25519_dalek::SigningKey,
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
    shown: &Shown,
) -> SignedDecision {
    sign_with(key, decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, Some(GRADE_SERVICE), Some(shown))
}

#[cfg(feature = "tls")]
#[allow(clippy::too_many_arguments)]
fn sign_with(
    key: &ed25519_dalek::SigningKey,
    decider: &str,
    node: &str,
    agent: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    issued_at_ms: u64,
    grade: Option<&str>,
    shown: Option<&Shown>,
) -> SignedDecision {
    use base64::Engine as _;
    use ed25519_dalek::Signer as _;
    let msg = grant_decision_message_shown(decider, node, agent, request, decision, ttl_secs, reason, issued_at_ms, grade, shown);
    let b64 = base64::engine::general_purpose::STANDARD;
    SignedDecision {
        decider: decider.to_string(),
        node: node.to_string(),
        agent: agent.to_string(),
        request: request.to_string(),
        t: issued_at_ms,
        k: b64.encode(key.verifying_key().to_bytes()),
        sig: b64.encode(key.sign(&msg).to_bytes()),
        grade: grade.map(str::to_string),
        shown: shown.cloned(),
    }
}

/// Why a decision body was refused at the decision routes.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DecisionRefusal {
    /// `signed` does not decode: a key or signature of the wrong length or not base64.
    Malformed,
    /// The signature does not verify under the key it carries, or that key is not the decider's current client key
    /// here (unknown, superseded, or no certificate on record) — the detail says which.
    NotTheDecider(String),
    /// A current consent key whose certificate — the one its principal's mark names — is not on record here, so the
    /// grade it carries cannot be read. Answered `not_the_decider`, as before (#911); apart from [`Self::NotTheDecider`]
    /// only in its evidence record's verdict: this node could not establish the decision's grade, rather than
    /// establishing that the key is not the decider's.
    CertificateUnread(String),
    /// A key this node holds no certificate for under the decider — unknown here, or its record not yet arrived or
    /// tombstoned. Answered `not_the_decider`, as before; recorded `Indeterminate`, because it rests on a KV record's
    /// absence, which any member can cause (#1078's review, round 3). The refusal stands: absence fails closed.
    KeyNotOnRecord(String),
    /// The signed holder or request is not the route's: the decision was presented for another request.
    Retargeted,
    /// The signed node is not this one (the node it names, in the detail).
    NotAddressedHere(String),
    /// The decider's clock is outside the caller envelope's window.
    Stale,
    /// The decider does not hold `grant:issue` at this gateway.
    DeciderLacksScope,
    /// A body without `signed`, carried by a bearer holding only `grant:relay`.
    Unsigned,
    /// This node has no identity (`[tls]` unset), so it judges no client certificate.
    Unverifiable,
    /// This gateway has no `gateway_identity_issuer`: its principals are qualified by its node id, which no client
    /// certificate names, so no decider can be one of them (as I1's doors refuse a signed call).
    IssuerUnset,
    /// A consent decider's decision at a build that reads no consent certificate: the grade extension's OID is
    /// provisional and this is no test build (identity-and-lifecycle I7). Refused before a key is read.
    ConsentUnread,
    /// The body names an empty grade.
    GradeEmpty,
    /// A consent decider's body names no grade.
    GradeMissing,
    /// The body's grade is not the one recorded for the key: a service naming any grade but `service`, or a consent
    /// principal naming a grade other than its certificate's (the detail says which).
    GradeMismatch(String),
    /// A `recording` consent grade outside a `sim` build.
    RecordingOutsideSim,
    /// The decision's grade — the signed body's and the certificate's, which agree — is not the one this gateway's
    /// `gateway_consent_principals` entry accepts for the principal (the maintainer's decision of 2026-11-17).
    GradeNotAccepted(String),
    /// A body naming what its decider saw ([`Shown`]) with no grade: the block follows the grade (I7-S).
    ShownUngraded,
    /// A consent decider's issue or refusal names nothing of what it was shown (I7-S, D1).
    ShownMissing,
    /// A service decider's or a bearer's issue or refusal names nothing of what it saw, at a gateway that does not
    /// accept such a decision (`gateway_accept_unnamed_decisions` unset, the default — I7-S, D2 and D4).
    NamesNothing,
    /// A revocation naming a block: a revocation names the grant at its path, not a request's content.
    ShownOnRevoke,
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl DecisionRefusal {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Malformed => "decision_signature_malformed",
            Self::NotTheDecider(_) | Self::CertificateUnread(_) | Self::KeyNotOnRecord(_) => "not_the_decider",
            Self::Retargeted => "decision_retargeted",
            Self::NotAddressedHere(_) => "not_addressed_here",
            Self::Stale => "stale",
            Self::DeciderLacksScope => "decider_lacks_scope",
            Self::Unsigned => "decision_unsigned",
            Self::Unverifiable => "decision_unverifiable",
            Self::IssuerUnset => "gateway_identity_issuer_unset",
            Self::ConsentUnread => "consent_grade_oid_provisional",
            Self::GradeEmpty => "decision_grade_empty",
            Self::GradeMissing => "decision_grade_missing",
            Self::GradeMismatch(_) => "decision_grade_mismatch",
            Self::RecordingOutsideSim => "recording_grade_outside_sim",
            Self::GradeNotAccepted(_) => "decision_grade_not_accepted",
            Self::ShownUngraded => "decision_shown_ungraded",
            Self::ShownMissing => "decision_shown_missing",
            Self::NamesNothing => "decision_names_nothing",
            Self::ShownOnRevoke => "decision_shown_on_revoke",
        }
    }

    pub(crate) fn status(&self) -> axum::http::StatusCode {
        use axum::http::StatusCode;
        match self {
            Self::Malformed | Self::GradeEmpty | Self::ShownUngraded | Self::ShownOnRevoke => StatusCode::BAD_REQUEST,
            Self::NotAddressedHere(_) | Self::IssuerUnset => StatusCode::CONFLICT,
            Self::ConsentUnread => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::FORBIDDEN,
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Self::Malformed => "signed.k is not a base64 32-byte Ed25519 key with a base64 64-byte signature, nor a base64 65-byte P-256 point with a base64 DER signature".into(),
            Self::NotTheDecider(why) | Self::CertificateUnread(why) | Self::KeyNotOnRecord(why) => why.clone(),
            Self::Retargeted => "the signed agent or request is not this route's: a decision is signed for one request".into(),
            Self::NotAddressedHere(node) => format!("the decision is addressed to {node}, not this node; deliver it there"),
            Self::Stale => "the decider's clock is outside the caller envelope's window".into(),
            Self::DeciderLacksScope => "the decider holds no grant:issue at this gateway".into(),
            Self::Unsigned => "a bearer holding only grant:relay carries a decision a decider signed (`signed`)".into(),
            Self::Unverifiable => "this node has no identity ([tls]) and cannot judge a client certificate".into(),
            Self::IssuerUnset => "a signed decision needs this gateway's gateway_identity_issuer set: without it principals are qualified by the node id, which no client certificate names".into(),
            Self::ConsentUnread => "consent decisions are not read by this build: its gate for the grade extension's OID 1.3.6.1.4.1.67762.7.1 is closed, as for a provisional OID (identity-and-lifecycle I7)".into(),
            Self::GradeEmpty => "signed.grade is empty: a decision names a grade or leaves the field out".into(),
            Self::GradeMissing => "a consent principal's decision names its grade (signed.grade), inside the signature".into(),
            Self::GradeMismatch(why) => why.clone(),
            Self::RecordingOutsideSim => "a `recording` consent grade is accepted only by a `sim` build".into(),
            Self::GradeNotAccepted(why) => why.clone(),
            Self::ShownUngraded => "signed.shown follows a grade: a decision naming what its decider saw names its grade too (a service's is `service`)".into(),
            Self::ShownMissing => "a consent principal's decision names what it was shown (signed.shown: tool, resource, arguments_digest, request_expires_at_ms), inside the signature".into(),
            Self::NamesNothing => "the decision names nothing of what its decider saw: sign it naming the request record's tool, resource, arguments_digest and expires_at_ms (signed.shown), or send them as `shown` beside a bearer's decision; gateway_accept_unnamed_decisions admits such a decision, counted, for one release (deprecations.md §123)".into(),
            Self::ShownOnRevoke => "a revocation names the grant at its path; it carries no `shown`".into(),
        }
    }

    /// The verdict this refusal's evidence record carries (#911), by AE0 §9's rule: `Indeterminate` where this node
    /// could not establish whether the decision carries authority — a body it cannot read (the `400`s), a build or a
    /// configuration that judges no such decision, a certificate it does not hold — and `Deny` where it established
    /// that the decision does not: another's signature, another request or node, a stale clock, a decider without the
    /// scope or the accepted grade, a decision the gateway's rules refuse.
    pub(crate) fn verdict(&self) -> crate::agent::action_evaluator::Verdict {
        use crate::agent::action_evaluator::Verdict;
        match self {
            Self::Malformed
            | Self::GradeEmpty
            | Self::ShownUngraded
            | Self::ShownOnRevoke
            | Self::Unverifiable
            | Self::IssuerUnset
            | Self::ConsentUnread
            | Self::CertificateUnread(_)
            | Self::KeyNotOnRecord(_) => Verdict::Indeterminate,
            Self::NotTheDecider(_)
            | Self::Retargeted
            | Self::NotAddressedHere(_)
            | Self::Stale
            | Self::DeciderLacksScope
            | Self::Unsigned
            | Self::GradeMissing
            | Self::GradeMismatch(_)
            | Self::RecordingOutsideSim
            | Self::GradeNotAccepted(_)
            | Self::ShownMissing
            | Self::NamesNothing => Verdict::Deny,
        }
    }
}

/// **The grant decisions the decision routes refused on authority grounds before the evaluator ran** (#911), by
/// refusal code — every such refusal, each also recorded in the evidence journal where an action evaluator is attached
/// (`http/grants.rs`, `record_refusal`). `GET /stats` `grant_decisions_refused`; the metric
/// `mycelium_grant_decision_refusals_total{code}`. The codes are a closed set of `&'static str`s. A papaya map, no lock
/// (no lock-order row); in memory, so zero again after a restart.
#[cfg(all(feature = "gateway", feature = "tls"))]
#[derive(Default)]
pub(crate) struct DecisionRefusals {
    by_code: papaya::HashMap<&'static str, u64>,
}

#[cfg(all(feature = "gateway", feature = "tls"))]
impl DecisionRefusals {
    /// Count one refusal under `code`. The closure is pure, so papaya's retry is safe.
    pub(crate) fn note(&self, code: &'static str) {
        self.by_code.pin().update_or_insert(code, |n| n + 1, 1);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_grant_decision_refusals_total", "code" => code).increment(1);
    }

    /// Every code counted, with its count, as `/stats` serves it.
    pub(crate) fn snapshot(&self) -> serde_json::Map<String, serde_json::Value> {
        self.by_code.pin().iter().map(|(k, v)| (k.to_string(), serde_json::json!(*v))).collect()
    }
}

/// What a decision's block refuses, before any key is used (identity-and-lifecycle I7-S): `shown` and `graded` say
/// whether the body names a block and a grade, `consent` whether the decider is a consent principal; an unsigned
/// bearer's decision is `graded`, `consent` false. A revocation names none; an issue or refusal naming a block names a
/// grade; a consent decider's issue or refusal names one; a service's or a bearer's that names none is refused unless
/// this gateway accepts unnamed decisions (`gateway_accept_unnamed_decisions`, D2, counted where it is answered).
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn shown_refusal(ctx: &super::TaskCtx, shown: bool, graded: bool, consent: bool, decision: &str) -> Option<DecisionRefusal> {
    match (decision == "revoke", shown) {
        (true, true) => Some(DecisionRefusal::ShownOnRevoke),
        (true, false) => None,
        (false, true) if !graded => Some(DecisionRefusal::ShownUngraded),
        (false, true) => None,
        (false, false) if consent => Some(DecisionRefusal::ShownMissing),
        (false, false) if !ctx.config.gateway_accept_unnamed_decisions => Some(DecisionRefusal::NamesNothing),
        (false, false) => None,
    }
}

/// Verify `signed`'s key and grade for the decision a route holds — `decision`, `ttl_secs` and `reason` its body —
/// in the module's order; `Ok` means the decider signed exactly these terms, and names which key signed and the grade
/// recorded with it ([`SignedWith`]). Whether it is this route's holder and request, this node, and now is
/// [`verify_targets`]'s, checked after.
///
/// The grade's order (identity-and-lifecycle I7): a consent decider at a build that reads no consent certificate is
/// refused first, by name; then the body's grade as written (empty; absent from a consent decider; a service naming
/// anything but `service`), before any key is used; then the key's kind against the principal's; the signature; the
/// key's standing; and, for a consent key, the grade of **the certificate at the principal's mark** against the
/// body's.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn verify_key(
    ctx: &super::TaskCtx,
    signed: &SignedDecision,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
) -> Result<SignedWith, DecisionRefusal> {
    use super::client_cert::ClientKeyStanding;
    let consent = is_consent_principal(&signed.decider);
    // A shipped build reads no consent certificate, so it judges no consent decision: by name, before a key is read.
    if consent && !mycelium_core::tls::consent_grade_oid_open() {
        return Err(DecisionRefusal::ConsentUnread);
    }
    let key = DeciderKey::decode(signed).ok_or(DecisionRefusal::Malformed)?;
    if matches!(key, DeciderKey::P256(..)) && !mycelium_core::tls::consent_grade_oid_open() {
        return Err(DecisionRefusal::ConsentUnread);
    }
    // The grade as the body writes it, before any key is used.
    match signed.grade.as_deref() {
        Some("") => return Err(DecisionRefusal::GradeEmpty),
        None if consent => return Err(DecisionRefusal::GradeMissing),
        Some(g) if !consent && g != GRADE_SERVICE => {
            return Err(DecisionRefusal::GradeMismatch(format!("{} is a service principal, whose decisions are recorded `{GRADE_SERVICE}`: it names `{g}`", signed.decider)))
        }
        _ => {}
    }
    // What the decider saw (I7-S), as the body writes it, before any key is used.
    if let Some(refusal) = shown_refusal(ctx, signed.shown.is_some(), signed.grade.is_some(), consent, decision) {
        return Err(refusal);
    }
    if ctx.tls.get().is_none() {
        return Err(DecisionRefusal::Unverifiable);
    }
    // The key's kind is the principal's: a service key is never a consent key, nor the reverse (H1).
    match (&key, consent) {
        (DeciderKey::Ed25519(..), true) => {
            return Err(DecisionRefusal::NotTheDecider(format!("{} is a consent principal, whose key is a P-256 point: an Ed25519 key is a service's, never a consent key", signed.decider)))
        }
        (DeciderKey::P256(..), false) => {
            return Err(DecisionRefusal::NotTheDecider(format!("{} is not a consent principal: a P-256 key decides only as consent:{{issuer}}/{{name}}", signed.decider)))
        }
        _ => {}
    }
    let msg = signed.message(decision, ttl_secs, reason);
    if !key.verifies(&msg) {
        return Err(DecisionRefusal::NotTheDecider(format!("the signature is not {}'s over this decision", signed.decider)));
    }
    // After the signature, so a forgery answers as one.
    let superseded = || DecisionRefusal::NotTheDecider(format!("the key is one {} held before a newer certificate", signed.decider));
    let signed_with = match &key {
        DeciderKey::Ed25519(key, _) => match super::client_cert::client_key_standing(ctx, &signed.decider, key) {
            ClientKeyStanding::Current => {
                SignedWith::service().from_certificate(ctx.client_certs.mark(&signed.decider).filter(|m| m.key == *key).map(|m| m.issued), None)
            }
            ClientKeyStanding::Superseded => return Err(superseded()),
            _ => return Err(DecisionRefusal::KeyNotOnRecord(format!("the key is not {}'s client key on record here", signed.decider))),
        },
        DeciderKey::P256(point, _) => match super::client_cert::consent_key_grade(ctx, &signed.decider, point) {
            (ClientKeyStanding::Current, Some(read)) => {
                let certified = read.grade;
                // `GradeMissing` returned above, so the body names one.
                let named = signed.grade.as_deref().unwrap_or_default();
                if named != certified.as_str() {
                    return Err(DecisionRefusal::GradeMismatch(format!(
                        "the decision names the grade `{named}`; {}'s consent certificate carries `{certified}`, the grade its issuer was told",
                        signed.decider
                    )));
                }
                if certified == mycelium_core::tls::ConsentGrade::Recording && !recording_grade_accepted_when(cfg!(feature = "sim")) {
                    return Err(DecisionRefusal::RecordingOutsideSim);
                }
                SignedWith::consent(certified.as_str()).from_certificate(Some(read.issued_ms), Some(read.sha256))
            }
            (ClientKeyStanding::Current, None) => {
                return Err(DecisionRefusal::CertificateUnread(format!(
                    "the consent certificate at {}'s mark is not on record here, so its grade cannot be read",
                    signed.decider
                )))
            }
            (ClientKeyStanding::Superseded, _) => return Err(superseded()),
            _ => return Err(DecisionRefusal::KeyNotOnRecord(format!("the key is not {}'s consent key on record here", signed.decider))),
        },
    };
    Ok(signed_with)
}

/// The whole check: the key and grade ([`verify_key`]), then the targets ([`verify_targets`]). The route calls the two
/// apart, so a refusal of the targets — after the signature verified — keeps the `signed_with` it established (#1078's
/// review, L1); the tests drive both at once here.
#[cfg(all(test, feature = "gateway", feature = "tls", feature = "compliance"))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn verify(
    ctx: &super::TaskCtx,
    signed: &SignedDecision,
    holder: &str,
    request: &str,
    decision: &str,
    ttl_secs: Option<u64>,
    reason: Option<&str>,
    now_ms: u64,
) -> Result<SignedWith, DecisionRefusal> {
    let signed_with = verify_key(ctx, signed, decision, ttl_secs, reason)?;
    verify_targets(ctx, signed, holder, request, now_ms)?;
    Ok(signed_with)
}

/// What [`verify`] checks once the signature and the key's standing are established: the route's holder and request,
/// this node, the decider's clock.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn verify_targets(ctx: &super::TaskCtx, signed: &SignedDecision, holder: &str, request: &str, now_ms: u64) -> Result<(), DecisionRefusal> {
    if signed.agent != holder || signed.request != request {
        return Err(DecisionRefusal::Retargeted);
    }
    if signed.node != ctx.node_id.to_string() {
        return Err(DecisionRefusal::NotAddressedHere(signed.node.clone()));
    }
    if !super::gateway_caller::client_issue_time_fresh(ctx, signed.t, now_ms) {
        return Err(DecisionRefusal::Stale);
    }
    Ok(())
}
