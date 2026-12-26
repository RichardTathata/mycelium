//! The federation edge — the transport's provider side (item 2 PR 8).
//!
//! PRs 1–7 built the contract and left one sentence standing at the end of every page: *no bytes
//! cross a network*. This module is the first half of retiring it. It decides nothing new; it
//! carries the decisions [`call`](super::call), [`catalog`](super::catalog) and the trust objects
//! already make across an HTTP hop, and it is deliberately thin so that the arguments stay where
//! they were made.
//!
//! # What crosses, and where it is verified
//!
//! Per D5 (`docs/design/federated-domains.md` §5) the call **is** A2A. A federated call is an
//! ordinary `tasks/send` on the partner's `/a2a`, with one addition: the request carries the
//! [`FederatedCaller`] credential and its signature in the [`HEADER_FEDERATED_CALL`] header, as
//! JSON ([`PresentedCall`]). The gateway's auth layer authenticates that header
//! ([`FederationEdge::authenticate`] — signature, destination, lifetime, expiry, skew) before the
//! handler runs, and the handler authorises the export the body names ([`FederationEdge::authorize`]
//! — the export and body bindings and the policy grant) before it dispatches. Two steps because the header is read
//! before the body; one credential because binding *what* to *who* is the whole point of PR 4.
//!
//! Discovery is the same shape with a reserved export: `GET /federation/catalog` carries a
//! credential for [`CATALOG_EXPORT`], and the reply is the *filtered* catalogue for that partner —
//! what it has been granted, never the full export list. A call credential cannot fetch a
//! catalogue and a catalogue credential cannot make a call: both are refused as `WrongExport`.
//!
//! # What this arm does not do
//!
//! It carries no bytes into the gossip medium. Nothing here writes a KV key, joins a peer table,
//! or answers anti-entropy — the two-mesh test in `lib_tests.rs` re-runs the PR 1 harness's
//! `assert_never_merged` *after* a call has crossed, which is when those assertions stop being
//! trivially true.

use super::call::{
    verify_federated_call, verify_federated_credential, AcceptedCall, CallPolicy, CallRefusal,
    FederatedCaller,
};
use super::catalog::filtered_catalog;
use super::{sign_as, DomainId, DomainPolicy, PartnerKeys, TrustBundle};
use mycelium_core::sig::{self, SecretKey, Signature};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// The request header a federated call rides in. Its value is [`PresentedCall`] as JSON.
pub const HEADER_FEDERATED_CALL: &str = "x-mycelium-federation-call";

/// The reserved export a catalogue fetch is credentialed for. Never a real export: a domain that
/// exports a service under this name has made a naming mistake, and the edge refuses to serve it.
pub const CATALOG_EXPORT: &str = "federation.catalog";

/// The route the provider serves its filtered catalogue on.
pub const CATALOG_PATH: &str = "/federation/catalog";

/// The first field of a [`CatalogReply`]'s canonical bytes: which layout they are.
pub const TAG_CATALOG: &str = "mycelium.federation/catalog/1";

/// The wall clock in milliseconds, through the replay seam. Federation deadlines are wall-clock by
/// design — see the module docs of [`call`](super::call) for why the monotonic reasoning stops at
/// the domain edge.
pub fn now_ms() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

fn hex_of(d: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in d {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn bytes_of_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// A [`FederatedCaller`] and its signature, in the form that crosses the wire.
///
/// The signature is [`mycelium_core::sig`]'s, made as `federation/call` over the credential's canonical
/// bytes, in its base64 form. The credential fields are carried verbatim — the verifier rebuilds the canonical form
/// from them, so a field changed in transit is a `BadSignature`, not a different call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresentedCall {
    pub origin: DomainId,
    /// The domain the credential is made for ([`FederatedCaller::destination_domain`]).
    pub destination: DomainId,
    pub principal: String,
    pub export: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub signature: String,
    /// Lowercase hex of the sha256 of the request body this credential authorises.
    ///
    /// **Hex, not base64**, so the header stays ASCII under this module's own content check, and
    /// so a malformed value is obvious rather than merely undecodable.
    ///
    /// Omitted when the request has no body, as the catalogue's has none. See
    /// [`FederatedCaller::body_sha256`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_sha256: Option<String>,
}

impl PresentedCall {
    /// Sign `credential` with the origin domain's key.
    pub fn sign(credential: &FederatedCaller, key: &ed25519_dalek::SigningKey) -> Self {
        Self::sign_with(credential, &SecretKey::ed25519(key))
    }

    /// [`Self::sign`], for a signer that keeps its key in the envelope's form.
    pub(crate) fn sign_with(credential: &FederatedCaller, key: &SecretKey) -> Self {
        Self {
            origin: credential.origin_domain.clone(),
            destination: credential.destination_domain.clone(),
            principal: credential.principal.clone(),
            export: credential.export.clone(),
            issued_at_ms: credential.issued_at_ms,
            expires_at_ms: credential.expires_at_ms,
            signature: credential.sign_with(key).to_base64(),
            body_sha256: credential.body_sha256.as_ref().map(hex_of),
        }
    }

    /// The credential as the verifier sees it.
    pub fn credential(&self) -> FederatedCaller {
        FederatedCaller {
            origin_domain: self.origin.clone(),
            destination_domain: self.destination.clone(),
            principal: self.principal.clone(),
            export: self.export.clone(),
            issued_at_ms: self.issued_at_ms,
            expires_at_ms: self.expires_at_ms,
            // A malformed digest decodes to `None`, which is *not* "no binding was claimed": the
            // signature covers the presence byte, so a credential minted with a binding and
            // arriving with a corrupt one fails as `BadSignature` rather than silently downgrading
            // to unbound. That is the intended outcome — the two states cannot be confused because
            // they sign differently.
            body_sha256: self.body_sha256.as_deref().and_then(bytes_of_hex),
        }
    }

    /// The signature. One that cannot be read is one that cannot verify.
    pub fn read_signature(&self) -> Result<Signature, CallRefusal> {
        Signature::from_base64(&self.signature).map_err(|_| CallRefusal::BadSignature)
    }

    /// The header value: compact JSON. A domain id and a principal are ASCII by construction of
    /// the wire form; a principal that is not is refused at parse time on the other side.
    pub fn to_header_value(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Parse a header value. `None` means the header was absent; a present but malformed header
    /// is an error, never anonymised — a client that tried to present a credential and failed
    /// must not be treated as one that presented nothing.
    pub fn from_header_value(value: Option<&str>) -> Result<Option<Self>, String> {
        let Some(raw) = value else { return Ok(None) };
        if !raw.is_ascii() {
            return Err("federation credential header is not ASCII".to_string());
        }
        let call = serde_json::from_str::<Self>(raw).map_err(|e| {
            // The one malformed header with something to do about it: what 2.x sent, and still would.
            let no_destination = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw)
                .is_ok_and(|fields| fields.contains_key("origin") && !fields.contains_key("destination"));
            if no_destination {
                "the federation credential does not name the domain it is made for (`destination`), as a Mycelium \
                 release before 3.0 did not: upgrade the calling domain to 3.0. Federated partners upgrade together"
                    .to_string()
            } else {
                format!("federation credential header is malformed: {e}")
            }
        })?;

        // **The ASCII rule is about the credential's content, not its encoding.**
        //
        // The check above reads the raw header, and JSON can spell any character in pure ASCII:
        // `"\u0809"` is an ASCII header carrying a non-ASCII principal. So the gate passed an
        // escaped field straight through, and [`Self::to_header_value`]'s promise that "a principal
        // that is not [ASCII] is refused at parse time" was not kept by anything.
        //
        // Two consequences, and the second is why it is a defect rather than a nicety. An identity
        // string that may hold arbitrary Unicode admits confusables — a `principal` that renders
        // like another one. And the accept-set stopped matching the emit-set: `to_header_value`
        // re-emits the character **unescaped**, so a credential this node accepted it could not
        // itself re-parse, and a peer forwarding it would refuse what we had just allowed.
        //
        // `origin` and `destination` need no check: `DomainId` is already restricted to `[a-z0-9.-]` at
        // construction, and its `Deserialize` routes through that constructor.
        //
        // Found by §12.6's `presented_call` fuzz target — the round-trip assertion, not the parse.
        for (field, text) in [
            ("principal", call.principal.as_str()),
            ("export", call.export.as_str()),
            ("signature", call.signature.as_str()),
            ("body_sha256", call.body_sha256.as_deref().unwrap_or("")),
        ] {
            if !text.is_ascii() {
                return Err(format!("federation credential {field} is not ASCII"));
            }
        }

        Ok(Some(call))
    }
}

/// What the catalogue route answers: this domain's identity, **whom the list was filtered for**,
/// the policy revision that filtered it, when it was issued, and the exports that partner has
/// been granted — signed under the domain's key.
///
/// The signature covers `for_partner`, so a reply issued to one partner cannot be replayed to
/// another as its catalogue; and it covers `domain`, so a gateway cannot answer for a domain it
/// does not hold the key of. Freshness is not the signature's job — the resolver's observation
/// window (PR 3) decides how long a catalogue may be relied on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogReply {
    pub domain: DomainId,
    pub for_partner: DomainId,
    pub policy_revision: u64,
    pub issued_at_ms: u64,
    pub exports: Vec<String>,
    /// The base64 form of a [`mycelium_core::sig`] signature, made as `federation/catalogue` over
    /// [`canonical_bytes`](Self::canonical_bytes). `None` is a reply without one, which [`verify`](Self::verify) refuses
    /// by name; every [`FederationEdge`] signs.
    #[serde(default)]
    pub signature: Option<String>,
}

/// Why a client did not rely on a catalogue reply.
///
/// `#[non_exhaustive]`: a later rung may find another way a reply is unacceptable, and a consumer
/// that matched exhaustively would then fail to compile on an upgrade that only *added* a refusal.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogRefusal {
    /// The reply carries no signature.
    Unsigned,
    /// The signature does not verify under the partner's key (or is not decodable).
    BadSignature,
    /// The reply names a domain other than the partner asked.
    WrongDomain { expected: DomainId, got: DomainId },
    /// The reply was filtered for someone else.
    NotForUs { expected: DomainId, got: DomainId },
    /// The reply is signed and genuine, and its issue time is not that of an answer to this request: before the client
    /// asked or after the answer came, by more than the client's clock tolerance
    /// ([`DEFAULT_SKEW_TOLERANCE`](super::call::DEFAULT_SKEW_TOLERANCE) unless set). A catalogue kept from another time,
    /// or two clocks too far apart.
    NotCurrent {
        /// What the reply is dated.
        issued_at_ms: u64,
        /// This client's clock: when it asked, for a date before that, and when the answer came, for one after.
        clock_ms: u64,
        /// How far apart the client allows the two to be.
        tolerance_ms: u64,
    },
    /// The reply carries an **older** policy revision than one this client has already seen.
    ///
    /// `DomainPolicy::revision` is documented as monotonic — *a consumer that has seen a higher
    /// revision must not accept a lower one* — and that rule was stated and implemented nowhere. A
    /// signed reply carries no expiry and no nonce, so a reply captured under revision 3 (which
    /// granted an export) still verifies after the operator withdraws that grant at revision 4.
    /// Replayed, it became a fresh observation and the withdrawn export reappeared in the client's
    /// view. Found by the Phase-C adversarial audit (items 1+2+7).
    ///
    /// **Bounded, and worth saying:** the catalogue confers *visibility*, not authority. The
    /// provider re-authorises at call time against its live policy, so a replay ended in a refusal
    /// at the edge rather than an unauthorised invocation. The damage was a client acting on a view
    /// of the partner it was told it would never have.
    StaleRevision {
        /// The highest revision this client has accepted from this partner.
        seen: u64,
        /// What the replayed reply offered.
        offered: u64,
    },
}

impl std::fmt::Display for CatalogRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StaleRevision { seen, offered } => write!(
                f,
                "catalogue offers policy revision {offered} but revision {seen} has already been \
                 accepted; a revision never goes backwards"
            ),
            Self::Unsigned => write!(f, "catalogue is not signed, so nothing shows it is the partner's own"),
            Self::BadSignature => write!(f, "catalogue signature does not verify under the partner's key"),
            Self::WrongDomain { expected, got } => write!(f, "catalogue is for domain {got}, expected {expected}"),
            Self::NotForUs { expected, got } => write!(f, "catalogue was filtered for {got}, not for {expected}"),
            Self::NotCurrent { issued_at_ms, clock_ms, tolerance_ms } => write!(
                f,
                "catalogue is dated {issued_at_ms}, {} ms {} this client's clock, which allows {tolerance_ms} ms: it answers \
                 another request, or the two domains' clocks are too far apart",
                issued_at_ms.abs_diff(*clock_ms),
                if issued_at_ms < clock_ms { "behind" } else { "ahead of" }
            ),
        }
    }
}

impl std::error::Error for CatalogRefusal {}

impl CatalogReply {
    /// The payload the signature covers: length-prefixed, in field order, beginning with
    /// [`TAG_CATALOG`] — the shape of the descriptor's in the parent module.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        fn put_lp(out: &mut Vec<u8>, bytes: &[u8]) {
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        let mut out = Vec::new();
        put_lp(&mut out, TAG_CATALOG.as_bytes());
        put_lp(&mut out, self.domain.as_str().as_bytes());
        put_lp(&mut out, self.for_partner.as_str().as_bytes());
        out.extend_from_slice(&self.policy_revision.to_le_bytes());
        out.extend_from_slice(&self.issued_at_ms.to_le_bytes());
        out.extend_from_slice(&(self.exports.len() as u32).to_le_bytes());
        for e in &self.exports {
            put_lp(&mut out, e.as_bytes());
        }
        out
    }

    /// Sign under the domain's key.
    pub fn signed(self, key: &ed25519_dalek::SigningKey) -> Self {
        self.signed_with(&SecretKey::ed25519(key))
    }

    /// [`Self::signed`], for a signer that keeps its key in the envelope's form.
    pub(crate) fn signed_with(mut self, key: &SecretKey) -> Self {
        self.signature = Some(sign_as(&sig::domain::FEDERATION_CATALOGUE, key, &self.canonical_bytes()).to_base64());
        self
    }

    /// Was this issued between the asking and the answer, give or take `tolerance`? Only a verified reply's date means
    /// anything.
    #[cfg(feature = "gateway")]
    pub(crate) fn is_answer_to(&self, asked_at_ms: u64, answered_at_ms: u64, tolerance: std::time::Duration) -> Result<(), CatalogRefusal> {
        let tolerance_ms = tolerance.as_millis() as u64;
        let refused = |clock_ms| Err(CatalogRefusal::NotCurrent { issued_at_ms: self.issued_at_ms, clock_ms, tolerance_ms });
        if self.issued_at_ms.saturating_add(tolerance_ms) < asked_at_ms {
            return refused(asked_at_ms);
        }
        if self.issued_at_ms > answered_at_ms.saturating_add(tolerance_ms) {
            return refused(answered_at_ms);
        }
        Ok(())
    }

    /// Is this the catalogue `partner` issued to `us`, signed under a key `trust` accepts for it at `now_ms`: the current
    /// one, or a retiring one inside its window, as for a call? Checks the bindings before the signature so a refusal
    /// names the cheaper reason first.
    pub fn verify(&self, partner: &DomainId, us: &DomainId, trust: &PartnerKeys, now_ms: u64) -> Result<(), CatalogRefusal> {
        if &self.domain != partner {
            return Err(CatalogRefusal::WrongDomain { expected: partner.clone(), got: self.domain.clone() });
        }
        if &self.for_partner != us {
            return Err(CatalogRefusal::NotForUs { expected: us.clone(), got: self.for_partner.clone() });
        }
        let Some(signature) = &self.signature else { return Err(CatalogRefusal::Unsigned) };
        let signature = Signature::from_base64(signature).map_err(|_| CatalogRefusal::BadSignature)?;
        trust
            .verify(&sig::domain::FEDERATION_CATALOGUE, partner, now_ms, &self.canonical_bytes(), &signature)
            .map_err(|_| CatalogRefusal::BadSignature)
    }
}

fn warn_if_of_another_domain(edge: &DomainId, policy: &DomainPolicy) {
    if policy.domain != *edge {
        tracing::warn!(%edge, policy = %policy.domain, "federation: the edge's policy is of another domain; partners must make credentials for the edge's name");
    }
}

struct EdgeTrust {
    policy: DomainPolicy,
    partners: PartnerKeys,
}

/// The provider side of the federation edge: this domain's identity, what it exports, whom it
/// trusts and what it grants. One per node that serves federated calls; attached with
/// `GossipAgent::with_federation_edge`.
///
/// Policy and trust are the two things an operator changes at runtime (a revocation mid-partition
/// is PR 6's first-class transition), so they sit behind one lock; the exports and the call policy
/// are fixed at attach time.
pub struct FederationEdge {
    domain: DomainId,
    exports: Vec<String>,
    call_policy: CallPolicy,
    /// The domain's signing key — the one whose public half partners hold in their trust bundles
    /// (the descriptor's `public_key`). It signs every catalogue reply.
    signing_key: SecretKey,
    /// Lock-order row 38: leaf, µs read on every federated request, never held across an await.
    trust: RwLock<EdgeTrust>,
    /// In-flight calls per partner (item 2, the Phase-C audit's last finding). Empty and untouched
    /// when `max_in_flight_per_partner` is 0.
    ///
    /// Lock-order row 39: leaf, µs, taken twice per call — once to admit and once, on the guard's
    /// drop, to release. **Never held across the dispatch**, which is the whole reason the guard
    /// exists rather than a lock held for the duration.
    in_flight: Mutex<HashMap<DomainId, usize>>,
    /// The credentials this gateway has served, per partner, until they could no longer be served
    /// anyway (the replay guard — #695's review, finding 1).
    ///
    /// Lock-order row 75: leaf, one lock for every partner's window, taken by
    /// [`FederationEdge::claim`] once per federated call and by [`ReplayClaim`]'s spend or drop, which
    /// mark it served or refused; never held across the dispatch or with another lock. Each hold is
    /// one `BTreeMap` insert or state change, an eviction, and at most [`REPLAY_PRUNE_PER_CLAIM`] expired
    /// entries collected — bounded, whatever the window held when a quiet spell ended.
    replay: Mutex<HashMap<DomainId, ReplayWindow>>,
    /// The most entries one partner's window keeps; see [`REPLAY_WINDOW_PER_PARTNER`].
    replay_limit: usize,
    /// Credentials refused as [`CallRefusal::Replayed`]. `GET /stats` `federation_replays_refused`.
    replays_refused: AtomicU64,
    /// Credentials refused as [`CallRefusal::ReplayUndecidable`]. `GET /stats`
    /// `federation_replays_undecidable`.
    replays_undecidable: AtomicU64,
    /// Credentials refused as [`CallRefusal::AlreadyAnswered`] — a refused call presented again with
    /// the same credential, not counted as a replay. `GET /stats` `federation_credentials_already_answered`.
    already_answered: AtomicU64,
    /// Credentials refused as [`CallRefusal::WrongDestination`]. `GET /stats` `federation_wrong_destination_refused`.
    wrong_destination: AtomicU64,
}

/// How many credentials one partner's replay window keeps by default: an entry stays for its
/// lifetime plus the skew tolerance (330 s at the defaults), so about 198 calls a second sustained
/// before the window must forget one, at roughly 40 bytes an entry (2.6 MB a partner when full).
/// [`FederationEdge::with_replay_window_per_partner`] sets another.
pub const REPLAY_WINDOW_PER_PARTNER: usize = 65_536;

/// The most expired entries one [`FederationEdge::claim`] collects, so a claim after a long quiet
/// spell does not hold the window's lock while it empties a full window. An expired entry left for
/// a later claim protects nothing and costs nothing but its place: `authorize` refuses its
/// credential as `Expired`, and an eviction takes the entry expiring first.
const REPLAY_PRUNE_PER_CLAIM: usize = 256;

/// One partner's served credentials, ordered by `(expires_at_ms, digest of the signed bytes)`, and
/// the floor below which a credential is refused because an eviction forgot what was there — the
/// shape of the caller-envelope window (post-360 row E), keyed on expiry rather than issue time
/// because expiry is what decides when a credential can no longer be served.
#[derive(Default)]
struct ReplayWindow {
    seen: BTreeMap<(u64, [u8; 32]), Spent>,
    floor: Option<(u64, [u8; 32])>,
}

/// What became of a credential this gateway has answered. Every state is spent: none is ever served
/// again; the state only names the refusal a second presentation gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spent {
    /// Claimed, and its call not yet dispatched or refused.
    Pending,
    /// Dispatched: a second presentation is [`CallRefusal::Replayed`].
    Served,
    /// Refused before the dispatch: a second presentation is [`CallRefusal::AlreadyAnswered`].
    Refused,
}

impl ReplayWindow {
    /// Forget every entry that expired before `horizon`: [`verify_federated_call`] refuses it as
    /// `Expired` from then on, so remembering it protects nothing. A floor below the horizon goes
    /// for the same reason.
    fn prune(&mut self, horizon: u64) {
        for _ in 0..REPLAY_PRUNE_PER_CLAIM {
            if self.seen.first_key_value().is_none_or(|(&(expires, _), _)| expires >= horizon) {
                break;
            }
            self.seen.pop_first();
        }
        if self.floor.is_some_and(|(expires, _)| expires < horizon) {
            self.floor = None;
        }
    }
}

/// A credential claimed at this gateway ([`FederationEdge::authorize_and_claim`]).
///
/// **Any answer spends it.** [`Self::spend`] it once the call is dispatched, and a second
/// presentation is [`CallRefusal::Replayed`]; dropped unspent — a refusal before the dispatch, or an
/// unwind — it stays spent too, marked refused, and a second presentation is
/// [`CallRefusal::AlreadyAnswered`]: never served. Giving it back would let a captured copy be served
/// after the caller had retried with a fresh credential — the effect twice — and a call its caller was
/// told was refused take effect later (#696's confirmation round). A caller retries with a fresh
/// credential, as `FederationClient` mints one per call.
pub struct ReplayClaim {
    edge: Arc<FederationEdge>,
    partner: DomainId,
    key: (u64, [u8; 32]),
    spent: bool,
}

impl ReplayClaim {
    /// The call was dispatched: keep the credential served.
    pub fn spend(mut self) {
        self.spent = true;
        let mut windows = self.edge.replay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(spent) = windows.get_mut(&self.partner).and_then(|w| w.seen.get_mut(&self.key)) {
            *spent = Spent::Served;
        }
    }
}

/// Hand-written for the reason [`PartnerSlot`]'s is: the claim holds the edge, and the edge its key.
impl std::fmt::Debug for ReplayClaim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReplayClaim").field("partner", &self.partner).field("spent", &self.spent).finish_non_exhaustive()
    }
}

impl Drop for ReplayClaim {
    fn drop(&mut self) {
        if self.spent {
            return;
        }
        let mut windows = self.edge.replay.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(spent) = windows.get_mut(&self.partner).and_then(|w| w.seen.get_mut(&self.key)) {
            *spent = Spent::Refused;
        }
    }
}

/// One admitted call's slot at the edge, released when this is dropped.
///
/// It holds an `Arc` of the edge rather than a borrow so a handler can carry it across the dispatch
/// await without lending the edge's lifetime to the future. Dropping it on **any** path — a reply, a
/// refusal further in, a panic unwinding through the handler — returns the slot; that is why it is a
/// guard and not a pair of calls, because a leaked slot is a partner permanently short of capacity
/// and nothing would ever say so.
pub struct PartnerSlot {
    edge: Arc<FederationEdge>,
    partner: DomainId,
}

/// Hand-written rather than derived: the guard holds the whole edge, and an edge holds the
/// domain's **signing key**. A derived `Debug` would put it one `{:?}` away from a log line.
impl std::fmt::Debug for PartnerSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartnerSlot").field("partner", &self.partner).finish_non_exhaustive()
    }
}

impl Drop for PartnerSlot {
    fn drop(&mut self) {
        let mut in_flight = self.edge.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = in_flight.get_mut(&self.partner) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                // Drop the entry rather than leave a zero: the map is then exactly the set of
                // partners with work in flight, which is what a diagnostic wants to read.
                in_flight.remove(&self.partner);
            }
        }
    }
}

impl FederationEdge {
    /// `domain` is the name partners must make their credentials for: one made for any other is refused. A `policy` that
    /// names another domain is logged: one of the two is a mistake, and `domain` is the one that decides.
    ///
    /// `signing_key` is the domain's, whose public half its partners were given: it signs the catalogues this edge
    /// answers with. There is no edge without one, because no partner relies on an unsigned catalogue.
    pub fn new(
        domain: DomainId,
        signing_key: ed25519_dalek::SigningKey,
        exports: impl IntoIterator<Item = impl Into<String>>,
        policy: DomainPolicy,
        bundle: TrustBundle,
        call_policy: CallPolicy,
    ) -> Self {
        warn_if_of_another_domain(&domain, &policy);
        Self {
            domain,
            exports: exports.into_iter().map(Into::into).collect(),
            call_policy,
            signing_key: SecretKey::ed25519(&signing_key),
            trust: RwLock::new(EdgeTrust { policy, partners: PartnerKeys::read(bundle) }),
            in_flight: Mutex::new(HashMap::new()),
            replay: Mutex::new(HashMap::new()),
            replay_limit: REPLAY_WINDOW_PER_PARTNER,
            replays_refused: AtomicU64::new(0),
            replays_undecidable: AtomicU64::new(0),
            already_answered: AtomicU64::new(0),
            wrong_destination: AtomicU64::new(0),
        }
    }

    /// Keep at most `limit` served credentials per partner (at least one) instead of
    /// [`REPLAY_WINDOW_PER_PARTNER`]. Past it the oldest-expiring entry is forgotten and every
    /// credential expiring no later than it is refused as [`CallRefusal::ReplayUndecidable`] until
    /// that expiry passes — a smaller window costs refusals of late-arriving credentials, never a
    /// replay served.
    pub fn with_replay_window_per_partner(mut self, limit: usize) -> Self {
        self.replay_limit = limit.max(1);
        self
    }

    pub fn domain(&self) -> &DomainId {
        &self.domain
    }

    pub fn exports(&self) -> &[String] {
        &self.exports
    }

    pub fn call_policy(&self) -> &CallPolicy {
        &self.call_policy
    }

    /// The policy revision in force.
    pub fn policy_revision(&self) -> u64 {
        self.trust.read().unwrap_or_else(|e| e.into_inner()).policy.revision
    }

    /// Replace the policy. Takes effect on the next request; a call already authorised under the
    /// old revision carries that revision in its `AcceptedCall`.
    pub fn set_policy(&self, policy: DomainPolicy) {
        warn_if_of_another_domain(&self.domain, &policy);
        self.trust.write().unwrap_or_else(|e| e.into_inner()).policy = policy;
    }

    /// Revoke a partner's identity. Every subsequent credential from it is `UnknownDomain`.
    pub fn revoke(&self, partner: &DomainId) {
        self.trust.write().unwrap_or_else(|e| e.into_inner()).partners.revoke(partner);
    }

    /// Step one, at the auth layer: is this a partner we trust, speaking to this domain, within a
    /// lifetime we honour? Binds no export and consults no policy.
    pub fn authenticate(&self, presented: &PresentedCall, now_ms: u64) -> Result<FederatedCaller, CallRefusal> {
        let credential = presented.credential();
        let signature = presented.read_signature()?;
        let verified = {
            let trust = self.trust.read().unwrap_or_else(|e| e.into_inner());
            verify_federated_credential(&credential, &signature, &self.domain, &trust.partners, &self.call_policy, now_ms)
        };
        self.count_misaddressed(verified)?;
        Ok(credential)
    }

    /// Count a credential made for another domain, and hand the outcome back.
    fn count_misaddressed<T>(&self, outcome: Result<T, CallRefusal>) -> Result<T, CallRefusal> {
        if matches!(outcome, Err(CallRefusal::WrongDestination { .. })) {
            self.wrong_destination.fetch_add(1, Ordering::Relaxed);
        }
        outcome
    }

    /// Step two, at the handler: does the credential name `requested_export`, and does policy
    /// grant it? Re-runs the identity checks — they are cheap, and a handler must not have to
    /// trust that a layer ran before it.
    /// `body` is the request payload **exactly as received**, before parsing. The credential must
    /// bind these bytes; see [`FederatedCaller::digest_of`] for why a re-serialisation will not do.
    ///
    /// **Replay-blind.** This answers whether the credential may make the call, not whether it
    /// already has: the same credential authorises the same way every time it is presented. A door
    /// that dispatches calls [`Self::authorize_and_claim`] instead, as `/a2a` does; a door that only
    /// calls this serves a replay.
    pub fn authorize(
        &self,
        presented: &PresentedCall,
        requested_export: &str,
        body: &[u8],
        now_ms: u64,
    ) -> Result<AcceptedCall, CallRefusal> {
        if requested_export == CATALOG_EXPORT {
            return Err(CallRefusal::WrongExport {
                authorised: presented.export.clone(),
                requested: requested_export.to_string(),
            });
        }
        let credential = presented.credential();
        let signature = presented.read_signature()?;
        let outcome = {
            let trust = self.trust.read().unwrap_or_else(|e| e.into_inner());
            verify_federated_call(
                &credential,
                &signature,
                &self.domain,
                requested_export,
                body,
                &trust.partners,
                &trust.policy,
                &self.call_policy,
                now_ms,
            )
        };
        self.count_misaddressed(outcome)
    }

    /// Authorise `presented` for `requested_export` **and** claim it as served — the path a door
    /// that dispatches takes. [`Self::authorize`] alone is replay-blind.
    ///
    /// Hold the returned [`ReplayClaim`] until the call is dispatched, then [`ReplayClaim::spend`]
    /// it; dropped unspent — a refusal before anything reached a provider — the credential is spent
    /// all the same, and presented again it is refused as [`CallRefusal::AlreadyAnswered`] rather
    /// than counted as a replay. Any answer spends a credential.
    ///
    /// The memory behind it is this gateway's own: N gateways serve one credential up to N times, a restart forgets, and
    /// past [`REPLAY_WINDOW_PER_PARTNER`] it refuses what it can no longer rule out
    /// ([`CallRefusal::ReplayUndecidable`]).
    pub fn authorize_and_claim(
        self: &Arc<Self>,
        presented: &PresentedCall,
        requested_export: &str,
        body: &[u8],
        now_ms: u64,
    ) -> Result<(AcceptedCall, ReplayClaim), CallRefusal> {
        let accepted = self.authorize(presented, requested_export, body, now_ms)?;
        let claim = self.claim(presented, now_ms)?;
        Ok((accepted, claim))
    }

    /// **Claim `presented` as served**, or refuse it as a replay — once per call, after
    /// [`Self::authorize`] has accepted it and before the dispatch ([`Self::authorize_and_claim`]
    /// does both).
    ///
    /// The key is the digest of the credential's signed bytes ([`FederatedCaller::canonical_bytes`]),
    /// so it covers the destination, the principal, the export, both times and the body binding. Not
    /// the signature, which a signer could vary over the same bytes. An honest
    /// [`FederationClient`](super::client::FederationClient) never presents one twice: each call's
    /// body carries a fresh random JSON-RPC `id` (the seam's `nonce` stream), so two calls — from
    /// one client or from two gateways of one domain — bind two bodies.
    ///
    /// **Any answer spends the credential.** The claim is taken when this returns; a concurrent
    /// presentation while it is held is a replay. Spent at the dispatch, a second presentation is
    /// [`CallRefusal::Replayed`]; dropped unspent — the call refused at this gateway before its
    /// dispatch (capacity, the task id, an unresolved skill, the evaluator) — it is
    /// [`CallRefusal::AlreadyAnswered`], counted apart from replays because a caller retrying a
    /// refused call with the same header is not an attacker. Neither is ever served: a refused
    /// credential given back could be served from a captured copy after the caller had retried with
    /// a fresh one, the effect twice, and a call its caller was told was refused could take effect
    /// later (#696's confirmation round). It also means a replay is refused before the evaluator,
    /// so a captured copy writes no second evidence record.
    ///
    /// **What it bounds, and what it does not.**
    /// - Entries are kept until `expires_at_ms` plus the skew tolerance has passed by this
    ///   gateway's clock — after that `authorize` refuses the credential as `Expired` — so the set
    ///   holds at most what one partner can present within one lifetime. A wall clock stepped back
    ///   further than the skew tolerance re-opens what it forgot.
    /// - **Per gateway.** A domain that runs N gateways serves one credential up to N times, once
    ///   at each: there is no shared set, for the reason `max_in_flight_per_partner` has none.
    /// - **In memory.** A restart forgets the set, so a credential captured before a restart can be
    ///   served once more after it, inside its lifetime (at most 300 s by default).
    /// - **Bounded**, [`REPLAY_WINDOW_PER_PARTNER`] entries a partner by default. Full, it forgets
    ///   the entry expiring first and refuses everything expiring no later than it as
    ///   [`CallRefusal::ReplayUndecidable`]: fail closed, counted, never a silent eviction. The
    ///   window is the partner's, not a principal's, so one principal calling fast enough to fill it
    ///   raises the floor for every principal of that partner: another's credential that expires
    ///   sooner is refused as undecidable until the floor passes.
    ///
    /// **It verifies nothing.** [`Self::authorize_and_claim`], its one caller, has authorised the credential first, so a
    /// forger cannot fill a window; that is why it is not public.
    pub(crate) fn claim(self: &Arc<Self>, presented: &PresentedCall, now_ms: u64) -> Result<ReplayClaim, CallRefusal> {
        use sha2::{Digest, Sha256};
        let credential = presented.credential();
        let partner = credential.origin_domain.clone();
        let key = (credential.expires_at_ms, <[u8; 32]>::from(Sha256::digest(credential.canonical_bytes())));
        let horizon = now_ms.saturating_sub(self.call_policy.skew_tolerance.as_millis() as u64);
        let outcome = {
            let mut windows = self.replay.lock().unwrap_or_else(|e| e.into_inner());
            let window = windows.entry(partner.clone()).or_default();
            window.prune(horizon);
            if window.floor.is_some_and(|f| key <= f) {
                Err(CallRefusal::ReplayUndecidable { partner: partner.clone(), limit: self.replay_limit })
            } else if let Some(spent) = window.seen.get(&key) {
                Err(match spent {
                    Spent::Refused => CallRefusal::AlreadyAnswered { partner: partner.clone() },
                    Spent::Pending | Spent::Served => CallRefusal::Replayed { partner: partner.clone() },
                })
            } else {
                window.seen.insert(key, Spent::Pending);
                if window.seen.len() > self.replay_limit
                    && let Some((oldest, _)) = window.seen.pop_first()
                {
                    window.floor = Some(window.floor.map_or(oldest, |f| f.max(oldest)));
                }
                Ok(())
            }
        };
        match outcome {
            Ok(()) => Ok(ReplayClaim { edge: Arc::clone(self), partner, key, spent: false }),
            Err(refusal) => {
                let counter = match refusal {
                    CallRefusal::Replayed { .. } => &self.replays_refused,
                    CallRefusal::AlreadyAnswered { .. } => &self.already_answered,
                    _ => &self.replays_undecidable,
                };
                counter.fetch_add(1, Ordering::Relaxed);
                Err(refusal)
            }
        }
    }

    /// Credentials refused as replayed and as undecidable since start, in that order.
    pub fn replays_refused(&self) -> (u64, u64) {
        (self.replays_refused.load(Ordering::Relaxed), self.replays_undecidable.load(Ordering::Relaxed))
    }

    /// Credentials refused as already answered since start — a refused call retried with the same
    /// credential, which is not counted as a replay.
    pub fn already_answered(&self) -> u64 {
        self.already_answered.load(Ordering::Relaxed)
    }

    /// Credentials refused since start because they were made for another domain
    /// ([`CallRefusal::WrongDestination`]).
    pub fn wrong_destination_refused(&self) -> u64 {
        self.wrong_destination.load(Ordering::Relaxed)
    }

    /// How many served credentials `partner`'s window holds right now (tests, diagnostics).
    pub fn replay_entries_for(&self, partner: &DomainId) -> usize {
        self.replay.lock().unwrap_or_else(|e| e.into_inner()).get(partner).map_or(0, |w| w.seen.len())
    }

    /// **Take a slot for `partner`**, or refuse (item 2, the Phase-C audit's last finding).
    ///
    /// Step three, after the credential has been authenticated and the export authorised: is this
    /// gateway willing to carry another call for that partner *right now*? Hold the returned
    /// [`PartnerSlot`] for the dispatch and drop it when the call is done.
    ///
    /// Ordered **after** authorisation deliberately. A caller we would refuse on authority must not
    /// be able to occupy a slot, or an unauthorised partner could exhaust an authorised one's
    /// allowance — which would turn an access-control refusal into a denial of service against the
    /// partner who was in the right.
    ///
    /// `max_in_flight_per_partner: 0` admits unconditionally and touches no lock, so a deployment
    /// that has not configured a budget pays nothing for this existing.
    pub fn admit(self: &Arc<Self>, partner: &DomainId) -> Result<PartnerSlot, CallRefusal> {
        let limit = self.call_policy.max_in_flight_per_partner;
        if limit == 0 {
            return Ok(PartnerSlot { edge: Arc::clone(self), partner: partner.clone() });
        }
        let mut in_flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let n = in_flight.entry(partner.clone()).or_insert(0);
        if *n >= limit {
            // The refusal path leaves no entry behind that it created: `or_insert(0)` can only
            // insert a *zero*, and a zero is never `>= limit` while `limit >= 1`, which it is here.
            // So the map stays exactly the set of partners with work in flight.
            return Err(CallRefusal::AtCapacity { partner: partner.clone(), limit });
        }
        *n += 1;
        Ok(PartnerSlot { edge: Arc::clone(self), partner: partner.clone() })
    }

    /// How many calls this gateway is carrying for `partner` right now — for diagnostics and for
    /// the tests that assert a slot came back. Zero for a partner with nothing in flight.
    pub fn in_flight_for(&self, partner: &DomainId) -> usize {
        self.in_flight.lock().unwrap_or_else(|e| e.into_inner()).get(partner).copied().unwrap_or(0)
    }

    /// The catalogue for the partner presenting `presented`, which must be credentialed for
    /// [`CATALOG_EXPORT`]. Identity is enough to ask; what comes back is only what policy grants.
    pub fn catalog_for(&self, presented: &PresentedCall, now_ms: u64) -> Result<CatalogReply, CallRefusal> {
        if presented.export != CATALOG_EXPORT {
            return Err(CallRefusal::WrongExport {
                authorised: presented.export.clone(),
                requested: CATALOG_EXPORT.to_string(),
            });
        }
        let credential = self.authenticate(presented, now_ms)?;
        let trust = self.trust.read().unwrap_or_else(|e| e.into_inner());
        let reply = CatalogReply {
            domain: self.domain.clone(),
            for_partner: credential.origin_domain.clone(),
            policy_revision: trust.policy.revision,
            issued_at_ms: now_ms,
            exports: filtered_catalog(&self.exports, &trust.policy, &credential.origin_domain),
            signature: None,
        };
        Ok(reply.signed_with(&self.signing_key))
    }
}

#[cfg(test)]
mod tests {
    /// **A credential this node accepts, it can re-parse.** Regression for the defect §12.6's
    /// `presented_call` fuzz target found on main, 2026-09-21.
    ///
    /// The header gate checked `raw.is_ascii()` on the *encoding*. JSON spells any character in
    /// pure ASCII, so `"\u0809"` is an ASCII header carrying a non-ASCII field — it passed, and
    /// `to_header_value` then re-emitted the character **unescaped**, producing a header this same
    /// parser rejects. The accept-set and the emit-set had come apart.
    ///
    /// Both directions matter, so both are asserted: the escaped credential is refused by name,
    /// and a well-formed one still round-trips.
    #[test]
    fn a_credential_is_ascii_in_its_content_not_merely_its_encoding() {
        use super::PresentedCall;

        // `\u0809` is written here as an ASCII escape, exactly as a partner would send it.
        let escaped = r#"{"origin":"partner.example","destination":"depot.example","principal":"oidc:idp/al\u0809ice","export":"depot.read","issued_at_ms":0,"expires_at_ms":1,"signature":"AAAA"}"#;
        assert!(escaped.is_ascii(), "the header itself is ASCII — that was the whole trap");

        let refused = PresentedCall::from_header_value(Some(escaped));
        assert!(
            refused.as_ref().is_err_and(|e| e.contains("principal") && e.contains("not ASCII")),
            "a non-ASCII principal must be refused by name, got {refused:?}",
        );

        // And the honest case still works, encoding and content both ASCII.
        let plain = r#"{"origin":"partner.example","destination":"depot.example","principal":"oidc:idp/alice","export":"depot.read","issued_at_ms":0,"expires_at_ms":1,"signature":"AAAA"}"#;
        let call = PresentedCall::from_header_value(Some(plain))
            .expect("a well-formed credential parses")
            .expect("present");
        let again = PresentedCall::from_header_value(Some(&call.to_header_value()));
        assert_eq!(
            Ok(Some(call)),
            again,
            "what this node emits, it must be able to read back",
        );
    }

    /// **What a 2.x partner sends is refused, and told what to do.** Its header has every other field and no
    /// destination; a header malformed in another way is not called that.
    #[test]
    fn a_credential_without_a_destination_says_to_upgrade_the_caller() {
        let old = r#"{"origin":"partner.example","principal":"p","export":"depot.read","issued_at_ms":0,"expires_at_ms":1,"signature":"AAAA"}"#;
        let why = PresentedCall::from_header_value(Some(old)).unwrap_err();
        assert!(why.contains("`destination`") && why.contains("upgrade the calling domain to 3.0"), "{why}");
        for other in ["{", "[]", "{}", r#"{"origin":"partner.example","destination":"NOT A DOMAIN"}"#] {
            let why = PresentedCall::from_header_value(Some(other)).unwrap_err();
            assert!(why.contains("malformed") && !why.contains("upgrade"), "{other}: {why}");
        }
    }

    use super::*;

    fn keypair(seed: u8) -> (ed25519_dalek::SigningKey, [u8; 32]) {
        let sk = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let vk = sk.verifying_key().to_bytes();
        (sk, vk)
    }

    fn edge(beta_key: [u8; 32]) -> FederationEdge {
        let alpha = DomainId::new("alpha.example").unwrap();
        let beta = DomainId::new("beta.example").unwrap();
        FederationEdge::new(
            alpha.clone(),
            keypair(8).0,
            ["invoice.submit", "invoice.status", "ledger.audit"],
            DomainPolicy { domain: alpha, revision: 3, grants: vec![(beta.clone(), "invoice.submit".into())] },
            TrustBundle::trusting([(beta, beta_key)]),
            CallPolicy::default(),
        )
    }

    /// The body every `presented` credential in these tests authorises.
    const TEST_BODY: &[u8] = br#"{"jsonrpc":"2.0","method":"tasks/send"}"#;

    fn presented(sk: &ed25519_dalek::SigningKey, export: &str, now: u64) -> PresentedCall {
        PresentedCall::sign(
            &FederatedCaller {
                body_sha256: Some(FederatedCaller::digest_of(TEST_BODY)),
                origin_domain: DomainId::new("beta.example").unwrap(),
                destination_domain: DomainId::new("alpha.example").unwrap(),
                principal: "svc/billing".into(),
                export: export.into(),
                issued_at_ms: now,
                expires_at_ms: now + 60_000,
            },
            sk,
        )
    }

    /// The header form round-trips byte-for-byte, and a field changed in transit is a
    /// `BadSignature` — the verifier rebuilds the canonical form from the carried fields.
    #[test]
    fn the_header_form_round_trips_and_a_changed_field_breaks_the_signature() {
        let (sk, vk) = keypair(7);
        let now = 1_789_000_000_000;
        let p = presented(&sk, "invoice.submit", now);
        let back = PresentedCall::from_header_value(Some(&p.to_header_value())).unwrap().unwrap();
        assert_eq!(back, p);
        assert!(edge(vk).authenticate(&back, now + 1).is_ok());

        let mut tampered = back.clone();
        tampered.principal = "svc/other".into();
        assert_eq!(edge(vk).authenticate(&tampered, now + 1), Err(CallRefusal::BadSignature));
        // A bare Ed25519 signature, which is what 2.x carried in this field, is no signature here.
        let raw = Signature::from_base64(&back.signature).unwrap().to_bytes().split_off(9);
        let bare = PresentedCall { signature: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw), ..back.clone() };
        assert_eq!(edge(vk).authenticate(&bare, now + 1), Err(CallRefusal::BadSignature));

        assert_eq!(PresentedCall::from_header_value(None).unwrap(), None);
        assert!(PresentedCall::from_header_value(Some("{not json")).is_err(), "malformed is an error, never anonymous");
    }

    /// Authentication and authorisation are two steps that agree: an identity that passes step
    /// one is refused at step two for an export it did not name or is not granted, and a
    /// catalogue credential cannot make a call.
    #[test]
    fn authenticate_binds_nothing_and_authorize_binds_export_and_grant() {
        let (sk, vk) = keypair(7);
        let e = edge(vk);
        let now = 1_789_000_000_000;

        let call = presented(&sk, "invoice.submit", now);
        assert!(e.authenticate(&call, now).is_ok());
        let accepted = e.authorize(&call, "invoice.submit", TEST_BODY, now).unwrap();
        assert_eq!(accepted.policy_revision, 3);
        assert_eq!(accepted.principal, "svc/billing");
        assert!(matches!(e.authorize(&call, "invoice.status", TEST_BODY, now), Err(CallRefusal::WrongExport { .. })));

        // Named but not granted: `ledger.audit` is exported, beta has no grant for it.
        let ungranted = presented(&sk, "ledger.audit", now);
        assert!(e.authenticate(&ungranted, now).is_ok(), "identity is not a grant");
        assert_eq!(e.authorize(&ungranted, "ledger.audit", TEST_BODY, now), Err(CallRefusal::NotPermitted));

        // The reserved export is not a call, whichever side names it.
        let cat = presented(&sk, CATALOG_EXPORT, now);
        assert!(matches!(e.authorize(&cat, CATALOG_EXPORT, TEST_BODY, now), Err(CallRefusal::WrongExport { .. })));
        assert!(matches!(e.authorize(&cat, "invoice.submit", TEST_BODY, now), Err(CallRefusal::WrongExport { .. })));
    }

    /// An edge and its policy name one domain. Where they differ, at the start or in a policy set later, the log says so.
    #[test]
    fn a_policy_of_another_domain_is_warned_about() {
        let log = crate::test_util::Warnings::capture();
        let (_, vk) = keypair(7);
        let e = edge(vk);
        assert_eq!(log.take(), Vec::<String>::new());
        e.set_policy(DomainPolicy { domain: DomainId::new("alpha.example.").unwrap(), revision: 4, grants: vec![] });
        let said = log.take();
        assert!(said.iter().any(|w| w.contains("alpha.example.") && w.contains("another domain")), "{said:?}");
        let policy = DomainPolicy { domain: DomainId::new("alhpa.example").unwrap(), revision: 1, grants: vec![] };
        FederationEdge::new(DomainId::new("alpha.example").unwrap(), keypair(8).0, ["x"], policy, TrustBundle::default(), CallPolicy::default());
        let said = log.take();
        assert!(said.iter().any(|w| w.contains("alhpa.example") && w.contains("another domain")), "{said:?}");
    }

    /// **The test vector**: the layout's name, the answering domain, the partner, the policy revision, the issue time and
    /// the exports in the issuer's order.
    #[test]
    fn the_catalogues_canonical_bytes_are_pinned() {
        let reply = CatalogReply {
            domain: DomainId::new("alpha.example").unwrap(),
            for_partner: DomainId::new("beta.example").unwrap(),
            policy_revision: 3,
            issued_at_ms: 1_789_000_000_000,
            exports: vec!["invoice.submit".into(), "invoice.status".into()],
            signature: Some("not covered".into()),
        };
        let hex: String = reply.canonical_bytes().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "1d000000\
6d7963656c69756d2e66656465726174696f6e2f636174616c6f672f31\
0d000000616c7068612e6578616d706c65\
0c000000626574612e6578616d706c65\
0300000000000000\
00a2b588a0010000\
02000000\
0e000000696e766f6963652e7375626d6974\
0e000000696e766f6963652e737461747573",
            "a partner's client builds these bytes: a change is a break between domains, and gives `TAG_CATALOG` a new number"
        );
    }

    /// **The bound, to the millisecond.** A catalogue may be dated as far before the asking, or after the answer, as the
    /// client allows, and no further; between the two, however long the answer took. The refusal states the difference.
    #[cfg(feature = "gateway")]
    #[test]
    fn a_catalogue_is_dated_within_the_tolerance_of_its_request() {
        let (asked, answered) = (1_789_000_000_000, 1_789_000_050_000); // an answer that took 50 s
        let dated = |issued_at_ms, tolerance| CatalogReply {
            domain: DomainId::new("alpha.example").unwrap(),
            for_partner: DomainId::new("beta.example").unwrap(),
            policy_revision: 1, issued_at_ms, exports: vec![], signature: None,
        }.is_answer_to(asked, answered, std::time::Duration::from_secs(tolerance));
        for good in [asked - 30_000, asked - 29_000, asked, asked + 25_000, answered, answered + 29_000, answered + 30_000] {
            assert_eq!(dated(good, 30), Ok(()), "{good}");
        }
        for (bad, clock_ms, says) in [
            (asked - 30_001, asked, "30001 ms behind"), (asked - 31_000, asked, "31000 ms behind"),
            (answered + 30_001, answered, "30001 ms ahead of"), (answered + 31_000, answered, "31000 ms ahead of"),
        ] {
            let refusal = dated(bad, 30).unwrap_err();
            assert_eq!(refusal, CatalogRefusal::NotCurrent { issued_at_ms: bad, clock_ms, tolerance_ms: 30_000 });
            assert!(refusal.to_string().contains(says) && refusal.to_string().contains("allows 30000 ms"), "{refusal}");
            assert_eq!(dated(bad, 59), Ok(()), "a client that allows more");
        }
    }

    /// **Every door of the edge asks whom the credential is for**: the auth layer's, the handler's, the combined one and
    /// the catalogue's. Each refusal is counted, and nothing enters the replay window.
    #[test]
    fn every_door_refuses_a_credential_made_for_another_domain() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk));
        let now = 1_789_000_000_000;
        let made_for = |to: &str, export: &str| {
            let c = FederatedCaller { destination_domain: DomainId::new(to).unwrap(), ..presented(&sk, export, now).credential() };
            PresentedCall::sign(&c, &sk)
        };
        let refusal = CallRefusal::WrongDestination {
            made_for: DomainId::new("gamma.example").unwrap(),
            this_domain: DomainId::new("alpha.example").unwrap(),
        };
        let call = made_for("gamma.example", "invoice.submit");
        assert_eq!(e.authenticate(&call, now), Err(refusal.clone()));
        assert_eq!(e.authorize(&call, "invoice.submit", TEST_BODY, now), Err(refusal.clone()));
        assert_eq!(e.authorize_and_claim(&call, "invoice.submit", TEST_BODY, now).map(|_| ()), Err(refusal.clone()));
        assert_eq!(e.catalog_for(&made_for("gamma.example", CATALOG_EXPORT), now), Err(refusal));
        assert_eq!((e.wrong_destination_refused(), e.replay_entries_for(&DomainId::new("beta.example").unwrap())), (4, 0));

        // The control: the same credential made for this domain passes the same doors.
        assert!(e.authorize_and_claim(&made_for("alpha.example", "invoice.submit"), "invoice.submit", TEST_BODY, now).is_ok());
        assert!(e.catalog_for(&made_for("alpha.example", CATALOG_EXPORT), now).is_ok());
        assert_eq!(e.wrong_destination_refused(), 4);
    }

    /// The catalogue is filtered to the grant, needs the reserved export, and follows a policy
    /// change and a revocation without a restart.
    #[test]
    fn the_catalogue_is_the_grant_and_tracks_policy_and_revocation() {
        let (sk, vk) = keypair(7);
        let e = edge(vk);
        let now = 1_789_000_000_000;
        let beta = DomainId::new("beta.example").unwrap();

        let cat = presented(&sk, CATALOG_EXPORT, now);
        let reply = e.catalog_for(&cat, now).unwrap();
        assert_eq!(reply.exports, vec!["invoice.submit".to_string()]);
        assert_eq!(reply.policy_revision, 3);

        // A call credential cannot ask for the catalogue.
        let call = presented(&sk, "invoice.submit", now);
        assert!(matches!(e.catalog_for(&call, now), Err(CallRefusal::WrongExport { .. })));

        // Policy revision 4 grants a second export; the next fetch sees it.
        e.set_policy(DomainPolicy {
            domain: e.domain().clone(),
            revision: 4,
            grants: vec![(beta.clone(), "invoice.submit".into()), (beta.clone(), "invoice.status".into())],
        });
        let reply = e.catalog_for(&cat, now).unwrap();
        assert_eq!(reply.exports, vec!["invoice.submit".to_string(), "invoice.status".to_string()]);
        assert_eq!(reply.policy_revision, 4);

        // Revoked: the partner is unknown to every path.
        e.revoke(&beta);
        assert_eq!(e.catalog_for(&cat, now), Err(CallRefusal::UnknownDomain));
        assert_eq!(e.authorize(&call, "invoice.submit", TEST_BODY, now), Err(CallRefusal::UnknownDomain));
    }

    /// A signed catalogue verifies under the domain's key and is bound to the domain and the
    /// partner it was filtered for; a changed export, another partner, another domain and the
    /// wrong key are each refused for their own reason, and so is one with its signature taken off.
    #[test]
    fn a_signed_catalogue_is_bound_to_the_domain_and_the_asker() {
        let (beta_sk, beta_vk) = keypair(7);
        let (_, alpha_vk) = keypair(8);
        let (_, other_vk) = keypair(9);
        let key = |raw: &[u8; 32]| PartnerKeys::read(TrustBundle::trusting([(DomainId::new("alpha.example").unwrap(), *raw)]));
        let (alpha_vk, other_vk) = (key(&alpha_vk), key(&other_vk));
        let now = 1_789_000_000_000;
        let alpha = DomainId::new("alpha.example").unwrap();
        let beta = DomainId::new("beta.example").unwrap();
        let gamma = DomainId::new("gamma.example").unwrap();

        let reply = edge(beta_vk).catalog_for(&presented(&beta_sk, CATALOG_EXPORT, now), now).unwrap();
        assert_eq!((&reply.for_partner, reply.issued_at_ms), (&beta, now));
        assert_eq!(reply.verify(&alpha, &beta, &alpha_vk, now), Ok(()));
        assert_eq!(reply.verify(&alpha, &beta, &other_vk, now), Err(CatalogRefusal::BadSignature));
        assert_eq!(CatalogReply { signature: None, ..reply.clone() }.verify(&alpha, &beta, &alpha_vk, now), Err(CatalogRefusal::Unsigned));
        assert!(matches!(reply.verify(&gamma, &beta, &alpha_vk, now), Err(CatalogRefusal::WrongDomain { .. })));
        assert!(matches!(reply.verify(&alpha, &gamma, &alpha_vk, now), Err(CatalogRefusal::NotForUs { .. })));

        let mut tampered = reply.clone();
        tampered.exports.push("ledger.audit".into());
        assert_eq!(tampered.verify(&alpha, &beta, &alpha_vk, now), Err(CatalogRefusal::BadSignature));
        let mut readdressed = reply.clone();
        readdressed.for_partner = gamma.clone();
        assert!(matches!(readdressed.verify(&alpha, &gamma, &alpha_vk, now), Err(CatalogRefusal::BadSignature)), "re-addressing a reply breaks its signature");

        // The same bytes signed by the same key as another record are no catalogue signature.
        let (alpha_sk, _) = keypair(8);
        let elsewhere = sign_as(&sig::domain::FEDERATION_CALL, &SecretKey::ed25519(&alpha_sk), &reply.canonical_bytes());
        let relabelled = CatalogReply { signature: Some(elsewhere.to_base64()), ..reply.clone() };
        assert_eq!(relabelled.verify(&alpha, &beta, &alpha_vk, now), Err(CatalogRefusal::BadSignature));
    }


    /// An edge that trusts **two** partners and grants them different exports — the configuration
    /// every claim below needs, and the one a single-partner test cannot express.
    fn edge_two_partners(beta_key: [u8; 32], gamma_key: [u8; 32]) -> FederationEdge {
        let alpha = DomainId::new("alpha.example").unwrap();
        let beta = DomainId::new("beta.example").unwrap();
        let gamma = DomainId::new("gamma.example").unwrap();
        FederationEdge::new(
            alpha.clone(),
            keypair(8).0,
            ["invoice.submit", "invoice.status", "ledger.audit"],
            DomainPolicy {
                domain: alpha,
                revision: 3,
                grants: vec![
                    (beta.clone(), "invoice.submit".into()),
                    (gamma.clone(), "ledger.audit".into()),
                ],
            },
            TrustBundle::trusting([(beta, beta_key), (gamma, gamma_key)]),
            CallPolicy::default(),
        )
    }

    fn presented_as(
        sk: &ed25519_dalek::SigningKey,
        origin: &str,
        export: &str,
        now: u64,
    ) -> PresentedCall {
        PresentedCall::sign(
            &FederatedCaller {
                body_sha256: Some(FederatedCaller::digest_of(TEST_BODY)),
                origin_domain: DomainId::new(origin).unwrap(),
                destination_domain: DomainId::new("alpha.example").unwrap(),
                principal: "svc/billing".into(),
                export: export.into(),
                issued_at_ms: now,
                expires_at_ms: now + 60_000,
            },
            sk,
        )
    }

    /// **A trusted partner cannot speak for another trusted partner** (item 2 row 11, more than two
    /// domains).
    ///
    /// The module's rule is *the bundle decides which key* — and with **one** partner in the bundle
    /// that rule is unfalsifiable, because the only acceptable key is the only key there is. The
    /// existing `an_untrusted_key_is_refused_before_anything_else` covers a key belonging to nobody.
    /// Neither notices the failure that matters here: a verifier that tried **every** key in the
    /// bundle rather than the keys for the *claimed origin* would pass both, and would let any
    /// partner mint credentials in any other partner's name — a total authentication bypass between
    /// partners, from an edge whose every existing test is green.
    ///
    /// So: beta is fully trusted, gamma is fully trusted, and beta signs a credential claiming to be
    /// gamma. It must be refused, and refused as `BadSignature` — *someone is forging* — rather than
    /// `UnknownDomain`, because gamma **is** known. The refusal names the right problem.
    #[test]
    fn a_trusted_partner_cannot_speak_for_another_trusted_partner() {
        let (beta_sk, beta_vk) = keypair(7);
        let (gamma_sk, gamma_vk) = keypair(11);
        let e = edge_two_partners(beta_vk, gamma_vk);
        let now = 1_789_000_000_000;

        // The control: each partner authenticates as itself, so the bundle really does trust both.
        assert!(e.authenticate(&presented_as(&beta_sk, "beta.example", "invoice.submit", now), now).is_ok());
        assert!(e.authenticate(&presented_as(&gamma_sk, "gamma.example", "ledger.audit", now), now).is_ok());

        // Beta's key, gamma's name. Both domains are trusted; only the pairing is wrong.
        let impersonation = presented_as(&beta_sk, "gamma.example", "ledger.audit", now);
        assert_eq!(
            e.authenticate(&impersonation, now),
            Err(CallRefusal::BadSignature),
            "a trusted key must not authenticate a credential claiming a different trusted domain",
        );

        // And the other direction, so this is not an artefact of which key was listed first.
        let other_way = presented_as(&gamma_sk, "beta.example", "invoice.submit", now);
        assert_eq!(e.authenticate(&other_way, now), Err(CallRefusal::BadSignature));
    }

    /// Each partner's catalogue is **its own grants**, not the union and not the export list.
    ///
    /// `filtered_catalog` is unit-tested per partner; what is checked here is the join — that the
    /// edge filters with the **authenticated** origin of the asker rather than with anything
    /// configured, which is only observable once two partners ask the same edge and get different
    /// answers. The reply also names who it was filtered for, so a catalogue cannot be replayed to
    /// the other partner.
    #[test]
    fn two_partners_asking_one_edge_get_their_own_catalogues() {
        let (beta_sk, beta_vk) = keypair(7);
        let (gamma_sk, gamma_vk) = keypair(11);
        let e = edge_two_partners(beta_vk, gamma_vk);
        let now = 1_789_000_000_000;

        let for_beta = e
            .catalog_for(&presented_as(&beta_sk, "beta.example", CATALOG_EXPORT, now), now)
            .expect("beta may ask");
        let for_gamma = e
            .catalog_for(&presented_as(&gamma_sk, "gamma.example", CATALOG_EXPORT, now), now)
            .expect("gamma may ask");

        assert_eq!(for_beta.exports, vec!["invoice.submit".to_string()]);
        assert_eq!(for_gamma.exports, vec!["ledger.audit".to_string()]);
        assert_eq!(for_beta.for_partner, DomainId::new("beta.example").unwrap());
        assert_eq!(for_gamma.for_partner, DomainId::new("gamma.example").unwrap());
        assert!(
            !for_beta.exports.contains(&"ledger.audit".to_string()),
            "beta must not learn that ledger.audit exists — enumerating what you may not call is \
             already being told something",
        );
    }

    /// An export granted to the **other** partner is refused, and refused as a policy decision.
    ///
    /// The partner is authentic, the credential is for the export it names, and the export exists —
    /// every step but the grant succeeds, which is what makes this worth a test rather than an
    /// assumption. Refused as `NotPermitted` and not as `UnknownExport`: the difference is whether
    /// an operator goes looking for a missing service or for a missing grant.
    #[test]
    fn one_partners_grant_is_not_anothers() {
        let (beta_sk, beta_vk) = keypair(7);
        let (_, gamma_vk) = keypair(11);
        let e = edge_two_partners(beta_vk, gamma_vk);
        let now = 1_789_000_000_000;

        let refusal = e
            .authorize(&presented_as(&beta_sk, "beta.example", "ledger.audit", now), "ledger.audit", TEST_BODY, now)
            .expect_err("gamma's grant must not serve beta");
        assert!(
            matches!(refusal, CallRefusal::NotPermitted),
            "refused as a grant decision, not as a missing export: {refusal:?}",
        );
    }

    /// Revoking one partner leaves the other working. A shared bundle is one object, and revocation
    /// is the operation most likely to be written against the wrong scope.
    #[test]
    fn revoking_one_partner_does_not_revoke_the_other() {
        let (beta_sk, beta_vk) = keypair(7);
        let (gamma_sk, gamma_vk) = keypair(11);
        let e = edge_two_partners(beta_vk, gamma_vk);
        let now = 1_789_000_000_000;
        let gamma = DomainId::new("gamma.example").unwrap();

        e.revoke(&gamma);

        assert_eq!(
            e.authenticate(&presented_as(&gamma_sk, "gamma.example", "ledger.audit", now), now),
            Err(CallRefusal::UnknownDomain),
            "a revoked partner has no acceptable keys at all",
        );
        assert!(
            e.authenticate(&presented_as(&beta_sk, "beta.example", "invoice.submit", now), now).is_ok(),
            "revoking gamma must not touch beta",
        );
    }

    /// A key the bundle does not trust signs a well-formed credential: refused as
    /// `UnknownDomain` for an unlisted domain, `BadSignature` for a listed domain under the wrong
    /// key. Both before any export or grant is consulted.
    #[test]
    fn an_untrusted_key_is_refused_before_anything_else() {
        let (_, vk) = keypair(7);
        let (wrong, _) = keypair(9);
        let e = edge(vk);
        let now = 1_789_000_000_000;
        let p = presented(&wrong, "invoice.submit", now);
        assert_eq!(e.authenticate(&p, now), Err(CallRefusal::BadSignature));

        let gamma = PresentedCall::sign(
            &FederatedCaller {
                body_sha256: None,
                origin_domain: DomainId::new("gamma.example").unwrap(),
                destination_domain: DomainId::new("alpha.example").unwrap(),
                principal: "x".into(),
                export: "invoice.submit".into(),
                issued_at_ms: now,
                expires_at_ms: now + 1_000,
            },
            &wrong,
        );
        assert_eq!(e.authenticate(&gamma, now), Err(CallRefusal::UnknownDomain));
    }

    /// **A credential is one call** (#695's review, finding 1). The same signed bytes presented a
    /// second time are refused as a replay, by name and counted; a freshly minted credential for the
    /// same call is served.
    #[test]
    fn the_same_credential_is_served_once_and_a_fresh_one_is_served() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk));
        let beta = DomainId::new("beta.example").unwrap();
        let now = 1_789_000_000_000;

        let call = presented(&sk, "invoice.submit", now);
        let (_, claim) = e.authorize_and_claim(&call, "invoice.submit", TEST_BODY, now).unwrap();
        claim.spend();
        // The copy authorises exactly as the original did — a body binding cannot tell them apart.
        e.authorize(&call, "invoice.submit", TEST_BODY, now + 5).unwrap();
        assert_eq!(e.claim(&call, now + 5).map(ReplayClaim::spend), Err(CallRefusal::Replayed { partner: beta.clone() }));
        assert_eq!(
            e.authorize_and_claim(&call, "invoice.submit", TEST_BODY, now + 5).map(|(_, c)| c.spend()),
            Err(CallRefusal::Replayed { partner: beta.clone() }),
            "the combined path refuses it too"
        );
        assert_eq!(e.replays_refused(), (2, 0));

        // A fresh credential for the same export and body — one millisecond later — is another call.
        let fresh = presented(&sk, "invoice.submit", now + 1);
        assert_eq!(e.claim(&fresh, now + 5).map(ReplayClaim::spend), Ok(()));
        assert_eq!(e.replay_entries_for(&beta), 2);
    }

    /// The window forgets a credential only once it could not be served anyway: past its expiry
    /// plus the skew tolerance, when `authorize` refuses it as `Expired`.
    #[test]
    fn a_served_credential_is_forgotten_only_after_it_has_expired() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk));
        let beta = DomainId::new("beta.example").unwrap();
        let now = 1_789_000_000_000;
        let call = presented(&sk, "invoice.submit", now);
        let expires = now + 60_000;
        let skew = CallPolicy::default().skew_tolerance.as_millis() as u64;
        e.claim(&call, now).unwrap().spend();

        // Still inside expiry + skew: remembered, and still refused.
        let other = presented(&sk, "invoice.submit", now + 1);
        e.claim(&other, expires + skew).unwrap().spend();
        assert_eq!(e.replay_entries_for(&beta), 2);
        assert!(matches!(e.claim(&call, expires + skew).map(ReplayClaim::spend), Err(CallRefusal::Replayed { .. })));

        // Past it: `authorize` refuses the credential as expired, so the window lets it go.
        assert!(matches!(
            e.authorize(&call, "invoice.submit", TEST_BODY, expires + skew + 2),
            Err(CallRefusal::Expired { .. })
        ));
        let later = presented(&sk, "invoice.submit", expires + skew + 2);
        e.claim(&later, expires + skew + 2).unwrap().spend();
        assert_eq!(e.replay_entries_for(&beta), 1, "both expired entries collected, only the new one kept");
    }

    /// **Full, it fails closed.** Past its limit a partner's window forgets the entry expiring first
    /// and refuses everything expiring no later than it as undecidable — the evicted credential
    /// itself included — while a credential expiring later is served.
    #[test]
    fn a_full_window_refuses_what_it_can_no_longer_rule_out() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk).with_replay_window_per_partner(3));
        let beta = DomainId::new("beta.example").unwrap();
        let now = 1_789_000_000_000;
        let calls: Vec<_> = (0..4).map(|i| presented(&sk, "invoice.submit", now + i)).collect();
        for c in &calls {
            e.claim(c, now + 10).unwrap().spend();
        }
        assert_eq!(e.replay_entries_for(&beta), 3, "bounded at its limit");

        // The forgotten one is not served again: it is at the floor, so it cannot be ruled out.
        assert_eq!(
            e.claim(&calls[0], now + 10).map(ReplayClaim::spend),
            Err(CallRefusal::ReplayUndecidable { partner: beta.clone(), limit: 3 })
        );
        // Nor a credential the partner minted earlier still, arriving late.
        let late = presented(&sk, "invoice.submit", now - 5);
        assert!(matches!(e.claim(&late, now + 10).map(ReplayClaim::spend), Err(CallRefusal::ReplayUndecidable { .. })));
        // The kept ones are still replays, by name.
        assert!(matches!(e.claim(&calls[3], now + 10).map(ReplayClaim::spend), Err(CallRefusal::Replayed { .. })));
        // And a credential expiring later than the floor is served.
        e.claim(&presented(&sk, "invoice.submit", now + 9), now + 10).unwrap().spend();
        assert_eq!(e.replays_refused(), (1, 2));
    }

    /// **Two presentations racing, one call.** The claim is one critical section, so of sixteen
    /// threads presenting the same credential at once exactly one is served.
    #[test]
    fn concurrent_presentations_of_one_credential_serve_exactly_one() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk));
        let now = 1_789_000_000_000;
        let call = presented(&sk, "invoice.submit", now);
        let barrier = Arc::new(std::sync::Barrier::new(16));
        let served: usize = (0..16)
            .map(|_| {
                let (e, call, barrier) = (Arc::clone(&e), call.clone(), Arc::clone(&barrier));
                std::thread::spawn(move || {
                    barrier.wait();
                    e.claim(&call, now).map(ReplayClaim::spend).is_ok()
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum();
        assert_eq!(served, 1);
        assert_eq!(e.replays_refused(), (15, 0));
    }

    /// **Any answer spends a credential** (#696's confirmation round). A claim dropped before the
    /// dispatch leaves the credential spent and marked refused: presented again it is
    /// `AlreadyAnswered`, never served and not counted as a replay. A claim spent at the dispatch
    /// makes the next presentation `Replayed`. And while a claim is held, a concurrent presentation
    /// is a replay.
    #[test]
    fn any_answer_spends_the_credential() {
        let (sk, vk) = keypair(7);
        let e = Arc::new(edge(vk));
        let beta = DomainId::new("beta.example").unwrap();
        let now = 1_789_000_000_000;

        let refused = presented(&sk, "invoice.submit", now);
        let held = e.claim(&refused, now).expect("first presentation");
        assert_eq!(e.claim(&refused, now).map(ReplayClaim::spend), Err(CallRefusal::Replayed { partner: beta.clone() }), "while held");
        drop(held); // refused before the dispatch
        assert_eq!(e.replay_entries_for(&beta), 1, "still spent");
        assert_eq!(
            e.authorize_and_claim(&refused, "invoice.submit", TEST_BODY, now + 1).map(|(_, c)| c.spend()),
            Err(CallRefusal::AlreadyAnswered { partner: beta.clone() })
        );
        assert_eq!((e.replays_refused(), e.already_answered()), ((1, 0), 1), "a retry is not counted as a replay");

        let served = presented(&sk, "invoice.submit", now + 2);
        e.claim(&served, now + 2).unwrap().spend();
        assert_eq!(e.claim(&served, now + 3).map(ReplayClaim::spend), Err(CallRefusal::Replayed { partner: beta }));
        assert_eq!((e.replays_refused(), e.already_answered()), ((2, 0), 1));
    }
}
