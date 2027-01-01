//! Federation identity and policy objects (v3 contracts axis, item 2 PR 2).
//!
//! The record is [`docs/design/federated-domains.md`](../../docs/design/federated-domains.md); this
//! module is its identity half — `DomainId`, the signed [`DomainDescriptor`], the revisioned
//! [`DomainPolicy`], and the bilateral [`TrustBundle`] — plus the canonical byte encoding of what is
//! signed.
//!
//! # What is here and what is deliberately not
//!
//! **The contract is types and bytes.** This file and `catalog`/`call`/`gateway`/`session` decide;
//! none of them touches the wire. The transport's first arm (PR 8) is `edge` (provider side, `tls`)
//! and `client` (consumer side, `gateway` + `tls`), which carry those decisions over HTTP and add
//! none of their own. There is no `federation/` KV prefix (§8 of the record forbids one, and
//! `scripts/check-kv-namespaces.sh` enforces the absence). The invocation edge is A2A (§5).
//!
//! # Why a length-prefixed canonical form and not canonical JSON
//!
//! A signature is only meaningful if two implementations agree, byte for byte, on what was signed.
//! Canonical JSON *can* provide that and is a known foot-gun while doing it: key ordering,
//! non-ASCII escaping, surrogate pairs above the BMP, and number formatting all have to match
//! exactly, and each is a place where two correct-looking implementations differ. (This repository
//! has a canonical-JSON encoder precisely because a consumer required one, and it needed a
//! character-by-character reimplementation of another language's escaping rules to be correct.)
//!
//! Here we own both ends, so the encoding is chosen to have no such freedom: every field is
//! length-prefixed, every integer is little-endian fixed width, and every structure begins with the
//! name and version of its layout. There is exactly one way to encode a given value and no way to
//! encode two different values identically.
//!
//! # Every signature is made in the signing envelope
//!
//! The canonical bytes are the *payload* of [`mycelium_core::sig`]'s envelope, never signed by
//! themselves. A credential, a catalogue and a descriptor are each signed under a name of their own
//! (`federation/call`, `federation/catalogue`, `federation/descriptor`), so a signature over one can
//! never verify as another. This is the same rule the record states for reusing the OIDC verifier
//! (D6): *reuse the code, never the trust* — an object valid for one purpose must not be valid for
//! another merely because the same key signed it.
//!
//! The envelope's fleet field is empty for all three: two domains are two fleets, and a partner is
//! known by its domain name and key. What an object is *for* is therefore in its own bytes: a
//! credential names the domain it is made for, a catalogue the partner it was filtered for. A
//! descriptor is for whoever reads it. A [`DomainPolicy`] is this operator's own configuration: it
//! never leaves the domain, and nobody signs it.

pub mod call;
pub mod catalog;
pub mod gateway;
pub mod session;
// The transport's provider side (item 2 PR 8): the credential's wire form, the edge that
// authenticates and authorises it, the catalogue reply.
#[cfg(feature = "tls")]
pub mod edge;
// What a partner's answer says about whether a call ran.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) mod answer;
// The transport's consumer side (item 2 PR 8): link, resolver and pool driven by HTTP.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub mod client;
// The transport's **confidentiality** half (item 2 row 11): TLS anchored on a key pinned in the
// trust bundle, because there is no CA in this design to anchor it on.
#[cfg(feature = "tls")]
pub mod pinning;

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The first field of a [`DomainDescriptor`]'s canonical bytes: which layout they are.
pub const TAG_DESCRIPTOR: &str = "mycelium.federation/descriptor/1";

/// The stable name of a domain.
///
/// A domain is one independently admitted gossip mesh (§1 of the record). `DomainId` names it;
/// `cluster_name` remains a cosmetic label with no isolation meaning and is **not** this.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct DomainId(Arc<str>);

/// Deserialization goes through [`DomainId::new`], so the charset and length rules hold for a
/// value that arrived over the wire and not merely for one built in process.
///
/// A derived `Deserialize` on a newtype writes the inner field directly and validates nothing,
/// which made the invariant above true only of ids this process constructed — and **most `DomainId`s
/// are parsed, not constructed**: the origin on a presented credential, the two domains on a
/// catalogue reply, the subject of a descriptor, the partners in a policy's grants. Each is read
/// from partner-controlled bytes *before* anything about them is verified.
///
/// This does not forge authority — an id that no trust bundle holds a key for is refused whatever
/// its spelling. What it prevented is narrower and worth stating exactly: `Depot` and `depot` are
/// one domain to an operator reading an evidence record and two to a `HashMap`; an id carrying `/`
/// makes [`federation_principal`](crate::agent::federation_principal)'s
/// `federation:{domain}/{principal}` ambiguous about where the domain ends; an id carrying a
/// newline reaches a log line before it is authenticated; and an unbounded id reaches all three
/// with no 253-byte cap. Found by the §12.6 trust-edge fuzz work.
impl<'de> Deserialize<'de> for DomainId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Self::new(&raw).map_err(serde::de::Error::custom)
    }
}

/// Why a candidate string is not a usable `DomainId`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainIdError {
    /// Empty, or longer than 253 bytes.
    Length(usize),
    /// Contains a byte outside `[a-z0-9.-]`.
    ///
    /// Lowercase-only by construction rather than by normalisation: two ids differing only in case
    /// would be one domain to a human and two to a `HashMap`, and the place that difference would
    /// surface is a trust decision.
    Charset(char),
}

impl std::fmt::Display for DomainIdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Length(n) => write!(f, "domain id must be 1..=253 bytes, got {n}"),
            Self::Charset(c) => write!(f, "domain id may contain only [a-z0-9.-], found {c:?}"),
        }
    }
}

impl std::error::Error for DomainIdError {}

impl DomainId {
    /// Validate and construct.
    pub fn new(s: impl AsRef<str>) -> Result<Self, DomainIdError> {
        let s = s.as_ref();
        if s.is_empty() || s.len() > 253 {
            return Err(DomainIdError::Length(s.len()));
        }
        if let Some(c) = s.chars().find(|c| !matches!(c, 'a'..='z' | '0'..='9' | '.' | '-')) {
            return Err(DomainIdError::Charset(c));
        }
        Ok(Self(Arc::from(s)))
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DomainId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a domain says about itself and what it exports.
///
/// Signed by the domain's key. Its **public subset** is an AgentFacts profile through the existing
/// serializer (§7, D25) — there is no second well-known document, and this type is not one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainDescriptor {
    /// Which domain this describes.
    pub domain: DomainId,
    /// The domain's Ed25519 verifying key.
    pub public_key: [u8; 32],
    /// When it was issued, in epoch milliseconds.
    pub issued_at_ms: u64,
    /// The policy revision in force when it was issued — so "which rules applied" is answerable
    /// after the fact rather than inferred.
    pub policy_revision: u64,
    /// The **explicitly exported** service names. Nothing not listed here is offered, and the list
    /// is part of the signed bytes so it cannot be widened in transit.
    pub exports: Vec<String>,
}

/// A revisioned statement of who may invoke what.
///
/// Revisioned rather than versionless because a policy revision is the unit an evidence record
/// names: *"under which rules was this allowed"* has to have an answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainPolicy {
    /// Whose policy this is.
    pub domain: DomainId,
    /// Monotonic revision. A consumer that has seen a higher revision must not accept a lower one.
    pub revision: u64,
    /// `(partner, export)` pairs this revision permits. Absence is denial — there is no wildcard,
    /// because a wildcard is how an export nobody reviewed becomes reachable.
    pub grants: Vec<(DomainId, String)>,
}

impl DomainPolicy {
    /// Does this revision permit `partner` to invoke `export`?
    ///
    /// Absence is denial. This is the whole evaluation: there is no inheritance, no wildcard and no
    /// default-allow, because each of those is a way for a grant to exist that nobody wrote down.
    pub fn permits(&self, partner: &DomainId, export: &str) -> bool {
        self.grants.iter().any(|(p, e)| p == partner && e == export)
    }
}

/// One partner, its current key, and anything in transition (item 2 PR 6).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `PartnerTrust::new(domain, key)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PartnerTrust {
    /// Whose entry this is.
    pub domain: DomainId,
    /// The key currently in force. Its credentials verify under it, and so do its catalogues.
    pub key: [u8; 32],
    /// A key being **retired**, still accepted until the given epoch-millisecond deadline.
    ///
    /// Rotation without a flag day: for a bounded window both keys verify, so a partner can start
    /// signing with the new one before every counterparty has finished updating. **Bounded**
    /// because an unbounded overlap is not a rotation, it is two keys — and the compromised one is
    /// still among them.
    pub retiring: Option<([u8; 32], u64)>,
    /// **Revoked.** Nothing from this partner is accepted, under any key, ignoring every other
    /// field. Kept as a tombstone rather than deleted, so *"we used to trust them and stopped"* is
    /// distinguishable from *"we never heard of them"* — the two mean different things to an
    /// operator reading a refusal.
    pub revoked: bool,
    /// sha256 of each `SubjectPublicKeyInfo` this domain will accept when it dials the partner
    /// over TLS (item 2 row 11) — the transport's anchor, not the credential's.
    ///
    /// **Empty means no pinning, and therefore no confidentiality guarantee**: the client talks
    /// over whatever the endpoint URL says, and an `http://` endpoint is read by anyone on the
    /// path. Absence is not safety, it is the absence of a check.
    ///
    /// A **list** because one pin makes key rotation a flag day; see
    /// [`crate::federation::pinning`] for what the value is and how to compute it. It is deliberately
    /// *not* the same key as [`Self::key`]: that one signs credentials, this one terminates TLS, and
    /// an operator may well hold them in different places.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tls_spki_sha256: Vec<[u8; 32]>,
}

impl PartnerTrust {
    /// `domain`, trusted under `key`: nothing retiring, not revoked, and **no TLS pin**
    /// ([`tls_spki_sha256`](Self::tls_spki_sha256) says what that leaves open).
    pub fn new(domain: DomainId, key: [u8; 32]) -> Self {
        Self { domain, key, retiring: None, revoked: false, tls_spki_sha256: Vec::new() }
    }
}

/// The partners this operator has chosen to trust, and their keys.
///
/// **Bilateral operator configuration** — no registry, no trust-registry service (D25). A bundle is
/// a local decision about who this domain will talk to, and there is deliberately no mechanism by
/// which a third party can add an entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustBundle {
    /// One entry per partner.
    pub partners: Vec<PartnerTrust>,
}

impl TrustBundle {
    /// A bundle trusting each `(domain, key)` outright — the common case, and what tests want.
    pub fn trusting(entries: impl IntoIterator<Item = (DomainId, [u8; 32])>) -> Self {
        Self {
            partners: entries
                .into_iter()
                .map(|(domain, key)| PartnerTrust::new(domain, key))
                .collect(),
        }
    }

    fn entry(&self, domain: &DomainId) -> Option<&PartnerTrust> {
        self.partners.iter().find(|p| &p.domain == domain)
    }

    /// The key currently in force for `domain`, if it is trusted at all.
    ///
    /// Returns `None` for a revoked partner: a revoked entry is not a key that happens to fail, it
    /// is an absence of trust.
    pub fn key_for(&self, domain: &DomainId) -> Option<&[u8; 32]> {
        self.entry(domain).filter(|p| !p.revoked).map(|p| &p.key)
    }

    /// Every key acceptable for `domain` at `now_ms` — current first, then a retiring key whose
    /// window has not closed.
    ///
    /// Callers try them in order. Current-first matters: after a rotation the overwhelming majority
    /// of traffic is signed with the new key, and checking the old one first would spend a
    /// signature verification on the unlikely case for the whole overlap window.
    pub fn acceptable_keys(&self, domain: &DomainId, now_ms: u64) -> Vec<[u8; 32]> {
        let Some(p) = self.entry(domain) else { return Vec::new() };
        if p.revoked {
            return Vec::new();
        }
        let mut keys = vec![p.key];
        if let Some((old, until_ms)) = p.retiring
            && now_ms <= until_ms
        {
            keys.push(old);
        }
        keys
    }

    /// The TLS pins acceptable for `domain` when dialling it, empty if it is unknown, revoked, or
    /// has none configured.
    ///
    /// **Revoked returns empty, and empty means "install no pinned verifier"** — which would leave
    /// a client dialling a revoked partner over unpinned TLS. That is not a hole, because the link
    /// itself is refused before any byte is sent (`PartnerLink::admit`), and it is the reason this
    /// returns the same emptiness for *unknown*, *revoked* and *unpinned*: a transport anchor is
    /// not the place to express revocation, and a second place to express it is a second place to
    /// get it wrong. A [`FederationClient`](crate::federation::client::FederationClient) takes its pins from the partner's
    /// entry, not from here, and there is none for a revoked one.
    pub fn tls_pins_for(&self, domain: &DomainId) -> &[[u8; 32]] {
        match self.entry(domain) {
            Some(p) if !p.revoked => &p.tls_spki_sha256,
            _ => &[],
        }
    }

    /// Add a TLS pin for `domain`, keeping any it already has.
    ///
    /// Additive on purpose: replacing the list is how a rotation becomes a flag day. Adding the
    /// same pin twice is a no-op rather than a duplicate. Returns whether the partner is known —
    /// `false` means nothing was recorded, because a pin for a partner this domain does not trust
    /// would be a trust decision made by the wrong document.
    pub fn pin_tls(&mut self, domain: &DomainId, spki_sha256: [u8; 32]) -> bool {
        match self.partners.iter_mut().find(|p| &p.domain == domain) {
            Some(p) => {
                if !p.tls_spki_sha256.contains(&spki_sha256) {
                    p.tls_spki_sha256.push(spki_sha256);
                }
                true
            }
            None => false,
        }
    }

    /// Stop accepting `spki_sha256` for `domain` — the second half of a rotation. Returns whether
    /// it was there.
    pub fn unpin_tls(&mut self, domain: &DomainId, spki_sha256: &[u8; 32]) -> bool {
        match self.partners.iter_mut().find(|p| &p.domain == domain) {
            Some(p) => {
                let before = p.tls_spki_sha256.len();
                p.tls_spki_sha256.retain(|p| p != spki_sha256);
                p.tls_spki_sha256.len() != before
            }
            None => false,
        }
    }

    /// Is this partner known but revoked? Distinct from unknown — see [`PartnerTrust::revoked`].
    pub fn is_revoked(&self, domain: &DomainId) -> bool {
        self.entry(domain).is_some_and(|p| p.revoked)
    }

    /// Stop accepting anything from `domain`, keeping the tombstone.
    pub fn revoke(&mut self, domain: &DomainId) {
        if let Some(p) = self.partners.iter_mut().find(|p| &p.domain == domain) {
            p.revoked = true;
        }
    }

    /// Rotate `domain` to `new_key`, accepting the previous one until `until_ms`.
    pub fn rotate(&mut self, domain: &DomainId, new_key: [u8; 32], until_ms: u64) {
        if let Some(p) = self.partners.iter_mut().find(|p| &p.domain == domain) {
            p.retiring = Some((p.key, until_ms));
            p.key = new_key;
        }
    }
}

// ── Canonical bytes ───────────────────────────────────────────────────────────────────────────

/// Append a length-prefixed byte string: `u32` little-endian length, then the bytes.
fn put_lp(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

impl DomainDescriptor {
    /// The payload a descriptor's signature covers, beginning with [`TAG_DESCRIPTOR`].
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put_lp(&mut out, TAG_DESCRIPTOR.as_bytes());
        put_lp(&mut out, self.domain.as_str().as_bytes());
        put_lp(&mut out, &self.public_key);
        out.extend_from_slice(&self.issued_at_ms.to_le_bytes());
        out.extend_from_slice(&self.policy_revision.to_le_bytes());
        out.extend_from_slice(&(self.exports.len() as u32).to_le_bytes());
        // Order is the field's order, not sorted: `exports` is a list the issuer wrote, and
        // re-ordering it here would mean two different documents signed identical bytes.
        for e in &self.exports {
            put_lp(&mut out, e.as_bytes());
        }
        out
    }

    /// Sign this descriptor with the domain's key. [`verify_descriptor`] checks it.
    #[cfg(feature = "tls")]
    pub fn sign(&self, key: &ed25519_dalek::SigningKey) -> mycelium_core::sig::Signature {
        sign_as(&mycelium_core::sig::domain::FEDERATION_DESCRIPTOR, &mycelium_core::sig::SecretKey::ed25519(key), &self.canonical_bytes())
    }
}

// ── Signing and verification ──────────────────────────────────────────────────────────────────

/// Sign one of the federation's objects: every one goes through here into the envelope.
#[cfg(feature = "tls")]
fn sign_as(
    what: &mycelium_core::sig::Domain<mycelium_core::sig::Unscoped>,
    key: &mycelium_core::sig::SecretKey,
    payload: &[u8],
) -> mycelium_core::sig::Signature {
    // Its two refusals are a key of another suite, which `SecretKey::ed25519` cannot make, and a backend that Ed25519
    // does not use.
    mycelium_core::sig::sign(what, (), key, payload).expect("an Ed25519 key signs an Ed25519 domain")
}

/// A [`TrustBundle`] with its partners' public keys read, once, for a verifier that uses them for many records: reading
/// an Ed25519 key costs about as much as verifying a signature.
///
/// **Which keys are acceptable is still the bundle's rule** ([`TrustBundle::acceptable_keys`]); this only keeps them in
/// the form [`mycelium_core::sig::verify`] takes. A key that cannot be one — not a point on the curve, or a weak one —
/// verifies nothing and is logged here. A partner left with no usable key is refused by that name rather than for a bad
/// signature; one with another key that works is judged by that key.
#[cfg(feature = "tls")]
#[derive(Clone, Debug)]
pub struct PartnerKeys {
    bundle: TrustBundle,
    read: std::collections::HashMap<[u8; 32], Result<mycelium_core::sig::PublicKey, mycelium_core::sig::KeyRefused>>,
}

/// Why a signature did not count as a partner's.
#[cfg(feature = "tls")]
#[derive(Debug)]
pub(crate) enum NotFromPartner {
    /// The bundle has no such partner, or has it revoked.
    Unknown,
    /// None of the partner's acceptable keys can be used, so nothing of its could verify.
    KeyUnusable(mycelium_core::sig::KeyRefused),
    /// No acceptable key made it.
    Signature,
}

#[cfg(feature = "tls")]
impl PartnerKeys {
    /// Read every key of `bundle`. Logs a key that cannot be used, and a partner listed more than once.
    pub fn read(bundle: TrustBundle) -> Self {
        let mut read = std::collections::HashMap::new();
        for (n, p) in bundle.partners.iter().enumerate() {
            if bundle.partners[..n].iter().any(|earlier| earlier.domain == p.domain) {
                tracing::warn!(partner = %p.domain, "federation: a partner is in the trust bundle more than once; only its first entry is used");
            }
            for key in std::iter::once(p.key).chain(p.retiring.map(|(old, _)| old)) {
                read.entry(key).or_insert_with(|| {
                    mycelium_core::sig::PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &key).inspect_err(|why| {
                        tracing::warn!(partner = %p.domain, %why, "federation: a key held for a partner cannot be used, so nothing it signs is accepted; it may be the private half");
                    })
                });
            }
        }
        Self { bundle, read }
    }

    /// The bundle the keys came from.
    pub fn bundle(&self) -> &TrustBundle {
        &self.bundle
    }

    /// [`TrustBundle::revoke`].
    pub fn revoke(&mut self, domain: &DomainId) {
        self.bundle.revoke(domain);
    }

    /// Is `signature` over `payload`, as a record of `what`, by a key acceptable for `origin` now?
    pub(crate) fn verify(
        &self,
        what: &mycelium_core::sig::Domain<mycelium_core::sig::Unscoped>,
        origin: &DomainId,
        now_ms: u64,
        payload: &[u8],
        signature: &mycelium_core::sig::Signature,
    ) -> Result<(), NotFromPartner> {
        let acceptable = self.bundle.acceptable_keys(origin, now_ms);
        if acceptable.is_empty() {
            return Err(NotFromPartner::Unknown);
        }
        let (mut keys, mut unusable) = (Vec::with_capacity(acceptable.len()), None);
        for raw in &acceptable {
            match self.read.get(raw) {
                Some(Ok(key)) => keys.push(key.clone()),
                Some(Err(why)) => unusable = Some(*why),
                None => {} // `read` holds every key of the bundle, which nothing can change but `revoke`
            }
        }
        match mycelium_core::sig::verify(what, (), &keys, payload, signature) {
            Ok(_) => Ok(()),
            // With one usable key left, a signature it did not make is a forgery's, or a changed credential's: the
            // unusable key beside it explains nothing.
            Err(_) => Err(unusable.filter(|_| keys.is_empty()).map_or(NotFromPartner::Signature, NotFromPartner::KeyUnusable)),
        }
    }
}

#[cfg(feature = "tls")]
impl From<TrustBundle> for PartnerKeys {
    fn from(bundle: TrustBundle) -> Self {
        Self::read(bundle)
    }
}

/// Verify a descriptor against a key the operator already trusts for that domain.
///
/// **The bundle decides which key, not the descriptor.** A descriptor carries a `public_key`, and
/// trusting *that* would make every self-signed document self-authorising — the signature would
/// prove only that whoever wrote it had a key. The key comes from the [`TrustBundle`], which is a
/// decision this operator made; the descriptor's own field is checked to match, and a mismatch is a
/// refusal.
#[cfg(feature = "tls")]
pub fn verify_descriptor(
    descriptor: &DomainDescriptor,
    signature: &mycelium_core::sig::Signature,
    bundle: &TrustBundle,
) -> bool {
    let Some(trusted) = bundle.key_for(&descriptor.domain) else { return false };
    if *trusted != descriptor.public_key {
        return false;
    }
    let Ok(key) = mycelium_core::sig::PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, trusted) else { return false };
    mycelium_core::sig::verify(&mycelium_core::sig::domain::FEDERATION_DESCRIPTOR, (), &[key], &descriptor.canonical_bytes(), signature).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn did(s: &str) -> DomainId {
        DomainId::new(s).unwrap()
    }

    fn descriptor() -> DomainDescriptor {
        DomainDescriptor {
            domain: did("alpha.example"),
            public_key: [7u8; 32],
            issued_at_ms: 1_789_000_000_000,
            policy_revision: 3,
            exports: vec!["invoice.submit".into(), "invoice.status".into()],
        }
    }

    fn policy() -> DomainPolicy {
        DomainPolicy {
            domain: did("alpha.example"),
            revision: 3,
            grants: vec![(did("beta.example"), "invoice.submit".into())],
        }
    }

    // ── identity ─────────────────────────────────────────────────────────────────────────────

    #[test]
    fn domain_ids_are_validated_not_normalised() {
        assert!(DomainId::new("alpha.example").is_ok());
        assert!(DomainId::new("a-b.c-d").is_ok());
        assert_eq!(DomainId::new(""), Err(DomainIdError::Length(0)));
        assert_eq!(DomainId::new("x".repeat(254)), Err(DomainIdError::Length(254)));
        // Uppercase is REJECTED rather than lowercased. Two ids differing only in case would be one
        // domain to a human and two to a map, and the place that difference surfaces is a trust
        // decision — so it is refused where it is written, not repaired where it is read.
        assert_eq!(DomainId::new("Alpha.example"), Err(DomainIdError::Charset('A')));
        assert_eq!(DomainId::new("alpha_example"), Err(DomainIdError::Charset('_')));
    }

    // ── canonical bytes ──────────────────────────────────────────────────────────────────────

    /// **The test vector.** Pinned bytes, so another implementation can check itself against this
    /// one rather than against a description of it — and so a change to the encoding shows up here
    /// as a diff instead of as a signature that stops verifying in the field.
    #[test]
    fn descriptor_canonical_bytes_are_pinned() {
        let got = descriptor().canonical_bytes();
        let hex: String = got.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "20000000\
6d7963656c69756d2e66656465726174696f6e2f64657363726970746f722f31\
0d000000616c7068612e6578616d706c65\
20000000\
0707070707070707070707070707070707070707070707070707070707070707\
00a2b588a0010000\
0300000000000000\
02000000\
0e000000696e766f6963652e7375626d6974\
0e000000696e766f6963652e737461747573",
            "descriptor canonical bytes changed — this is a wire-visible break for any signature \
             already issued, so it must be a deliberate, versioned change (bump the tag)"
        );
    }

    /// **The pin is not the only guard.**
    ///
    /// A hex vector generated from the implementation and then asserted against the implementation
    /// proves only that it is deterministic — it would happily pin a wrong encoding. (It nearly did:
    /// the first version of the vector above was hand-written and had the timestamp's little-endian
    /// bytes wrong, and the *implementation* was correct.)
    ///
    /// So the encoding is also checked **structurally**: decode the bytes back with an independent
    /// reader and require every field to reappear, with nothing left over. Together the two say
    /// "this is the right encoding" and "it has not silently changed"; neither says both alone.
    #[test]
    fn canonical_bytes_decode_back_to_exactly_the_fields_that_went_in() {
        struct Reader<'a> { b: &'a [u8], i: usize }
        impl<'a> Reader<'a> {
            fn lp(&mut self) -> &'a [u8] {
                let n = u32::from_le_bytes(self.b[self.i..self.i + 4].try_into().unwrap()) as usize;
                self.i += 4;
                let v = &self.b[self.i..self.i + n];
                self.i += n;
                v
            }
            fn u32(&mut self) -> u32 {
                let v = u32::from_le_bytes(self.b[self.i..self.i + 4].try_into().unwrap());
                self.i += 4;
                v
            }
            fn u64(&mut self) -> u64 {
                let v = u64::from_le_bytes(self.b[self.i..self.i + 8].try_into().unwrap());
                self.i += 8;
                v
            }
        }

        let d = descriptor();
        let bytes = d.canonical_bytes();
        let mut r = Reader { b: &bytes, i: 0 };

        assert_eq!(r.lp(), TAG_DESCRIPTOR.as_bytes(), "the layout's name first");
        assert_eq!(r.lp(), d.domain.as_str().as_bytes());
        assert_eq!(r.lp(), &d.public_key[..]);
        assert_eq!(r.u64(), d.issued_at_ms);
        assert_eq!(r.u64(), d.policy_revision);
        let n = r.u32() as usize;
        assert_eq!(n, d.exports.len());
        for want in &d.exports {
            assert_eq!(r.lp(), want.as_bytes(), "exports keep the issuer's order");
        }
        assert_eq!(r.i, bytes.len(), "no trailing bytes — the encoding is exactly the fields");
    }

    /// Length prefixes exist so no two distinct values can encode identically. Without them,
    /// `["ab", "c"]` and `["a", "bc"]` would be the same bytes — and an attacker choosing export
    /// names would be choosing which signature to forge.
    #[test]
    fn length_prefixes_make_the_encoding_unambiguous() {
        let mut a = descriptor();
        a.exports = vec!["ab".into(), "c".into()];
        let mut b = descriptor();
        b.exports = vec!["a".into(), "bc".into()];
        assert_ne!(
            a.canonical_bytes(),
            b.canonical_bytes(),
            "a concatenation-ambiguous encoding would let one signature cover both"
        );
    }

    /// A field change moves the bytes — otherwise the signature would not cover it.
    #[test]
    fn every_signed_field_is_actually_covered() {
        let base = descriptor().canonical_bytes();
        let mut changed = descriptor();
        changed.policy_revision += 1;
        assert_ne!(base, changed.canonical_bytes(), "policy_revision must be covered");
        let mut changed = descriptor();
        changed.exports.push("invoice.void".into());
        assert_ne!(base, changed.canonical_bytes(), "exports must be covered");
        let mut changed = descriptor();
        changed.public_key = [8u8; 32];
        assert_ne!(base, changed.canonical_bytes(), "public_key must be covered");
        let mut changed = descriptor();
        changed.issued_at_ms += 1;
        assert_ne!(base, changed.canonical_bytes(), "issued_at_ms must be covered");
    }

    // ── policy evaluation ────────────────────────────────────────────────────────────────────

    #[test]
    fn absence_is_denial_and_there_is_no_wildcard() {
        let p = policy();
        assert!(p.permits(&did("beta.example"), "invoice.submit"));
        assert!(!p.permits(&did("beta.example"), "invoice.status"), "an unlisted export is denied");
        assert!(!p.permits(&did("gamma.example"), "invoice.submit"), "an unlisted partner is denied");
        assert!(!p.permits(&did("beta.example"), "*"), "there is no wildcard to match");
    }

    // ── trust bundles ────────────────────────────────────────────────────────────────────────

    #[test]
    fn a_bundle_only_knows_partners_the_operator_put_in_it() {
        let b = TrustBundle::trusting([(did("beta.example"), [9u8; 32])]);
        assert_eq!(b.key_for(&did("beta.example")), Some(&[9u8; 32]));
        assert_eq!(b.key_for(&did("gamma.example")), None, "no implicit trust");
        assert_eq!(TrustBundle::default().key_for(&did("beta.example")), None);
    }

    // ── rotation and revocation (item 2 PR 6) ────────────────────────────────────────────────

    #[test]
    fn a_revoked_partner_has_no_acceptable_keys_and_is_distinguishable_from_an_unknown_one() {
        let mut b = TrustBundle::trusting([(did("beta.example"), [9u8; 32])]);
        b.revoke(&did("beta.example"));

        assert_eq!(b.key_for(&did("beta.example")), None, "revoked is an absence of trust");
        assert!(b.acceptable_keys(&did("beta.example"), 0).is_empty());

        // The distinction the tombstone exists for: "we used to trust them and stopped" is not the
        // same fact as "we never heard of them", and an operator reading a refusal needs to know
        // which.
        assert!(b.is_revoked(&did("beta.example")));
        assert!(!b.is_revoked(&did("gamma.example")), "never-known is not revoked");
    }

    /// **Rotation without a flag day.** For a bounded window both keys verify, so a partner can
    /// start signing with the new one before every counterparty has finished updating.
    #[test]
    fn rotation_accepts_both_keys_until_the_window_closes() {
        let old = [1u8; 32];
        let new = [2u8; 32];
        let mut b = TrustBundle::trusting([(did("beta.example"), old)]);
        b.rotate(&did("beta.example"), new, 1_000);

        let during = b.acceptable_keys(&did("beta.example"), 500);
        assert_eq!(during, vec![new, old], "current first — most traffic is signed with the new key");

        let at_deadline = b.acceptable_keys(&did("beta.example"), 1_000);
        assert_eq!(at_deadline.len(), 2, "the window is inclusive of its stated deadline");

        let after = b.acceptable_keys(&did("beta.example"), 1_001);
        assert_eq!(after, vec![new], "past the window the old key is simply gone");
    }

    /// An unbounded overlap is not a rotation — it is two keys, and the compromised one is still
    /// among them. The window closing is what makes it a rotation.
    #[test]
    fn a_retired_key_stops_being_accepted() {
        let old = [1u8; 32];
        let mut b = TrustBundle::trusting([(did("beta.example"), old)]);
        b.rotate(&did("beta.example"), [2u8; 32], 1_000);
        assert!(!b.acceptable_keys(&did("beta.example"), 9_999).contains(&old));
    }

    /// Revocation beats rotation: a revoked partner has no keys, mid-rotation or not.
    #[test]
    fn revoking_mid_rotation_accepts_neither_key() {
        let mut b = TrustBundle::trusting([(did("beta.example"), [1u8; 32])]);
        b.rotate(&did("beta.example"), [2u8; 32], 10_000);
        b.revoke(&did("beta.example"));
        assert!(b.acceptable_keys(&did("beta.example"), 500).is_empty());
    }

    // ── verification ─────────────────────────────────────────────────────────────────────────

    #[cfg(feature = "tls")]
    mod verify {
        use super::*;
        use ed25519_dalek::SigningKey;

        fn keypair() -> (SigningKey, [u8; 32]) {
            let sk = SigningKey::from_bytes(&[42u8; 32]);
            let pk = sk.verifying_key().to_bytes();
            (sk, pk)
        }

        #[test]
        fn a_descriptor_signed_by_a_trusted_key_verifies_and_a_tampered_one_does_not() {
            let (sk, pk) = keypair();
            let mut d = descriptor();
            d.public_key = pk;
            let sig = d.sign(&sk);
            let bundle = TrustBundle::trusting([(d.domain.clone(), pk)]);

            assert!(verify_descriptor(&d, &sig, &bundle), "a correctly signed descriptor verifies");

            let mut tampered = d.clone();
            tampered.exports.push("invoice.void".into());
            assert!(
                !verify_descriptor(&tampered, &sig, &bundle),
                "widening the export list must invalidate the signature — that list is the whole \
                 point of signing a descriptor"
            );
        }

        /// **The bundle decides which key.** A self-signed descriptor carrying its own key is not
        /// authorised by being internally consistent; it is authorised by the operator having put
        /// that key in the bundle.
        #[test]
        fn a_self_consistent_descriptor_from_an_untrusted_domain_is_refused() {
            let (sk, pk) = keypair();
            let mut d = descriptor();
            d.public_key = pk;
            let sig = d.sign(&sk);

            // Internally perfect, and from a domain this operator never listed.
            let empty = TrustBundle::default();
            assert!(
                !verify_descriptor(&d, &sig, &empty),
                "an unknown domain must be refused however well-formed its document is"
            );

            // Listed, but with a different key than the descriptor claims.
            let wrong = TrustBundle::trusting([(d.domain.clone(), [1u8; 32])]);
            assert!(
                !verify_descriptor(&d, &sig, &wrong),
                "a descriptor whose key disagrees with the bundle's must be refused, not preferred"
            );
        }

        /// The same key over the same bytes, as a record of another kind: refused. What separates them is the
        /// envelope, not the tag inside the payload.
        #[test]
        fn a_descriptors_bytes_signed_as_another_record_do_not_verify_a_descriptor() {
            use mycelium_core::sig::{domain, SecretKey};
            let (sk, pk) = keypair();
            let mut d = descriptor();
            d.public_key = pk;
            let bundle = TrustBundle::trusting([(d.domain.clone(), pk)]);
            assert!(verify_descriptor(&d, &d.sign(&sk), &bundle));
            for other in [&domain::FEDERATION_CALL, &domain::FEDERATION_CATALOGUE] {
                let sig = sign_as(other, &SecretKey::ed25519(&sk), &d.canonical_bytes());
                assert!(!verify_descriptor(&d, &sig, &bundle), "a signature made as {}", other.info().name);
            }
        }

        /// A key that is no usable key is refused as that, and does not take the partner's other key with it.
        #[test]
        fn a_partner_key_that_cannot_be_read_is_named_and_spares_the_other() {
            use mycelium_core::sig::{domain, KeyRefused, SecretKey};
            let (sk, pk) = keypair();
            let alpha = did("alpha.example");
            // The identity point: canonical, and of small order.
            let mut weak = [0u8; 32];
            weak[0] = 1;
            let sig = sign_as(&domain::FEDERATION_CALL, &SecretKey::ed25519(&sk), b"payload");
            let check = |keys: &PartnerKeys, now| keys.verify(&domain::FEDERATION_CALL, &alpha, now, b"payload", &sig);

            let mut bundle = TrustBundle::trusting([(alpha.clone(), weak)]);
            assert!(matches!(check(&PartnerKeys::read(bundle.clone()), 0), Err(NotFromPartner::KeyUnusable(KeyRefused::SmallOrder))));

            bundle = TrustBundle::trusting([(alpha.clone(), pk)]);
            bundle.rotate(&alpha, weak, 1_000);
            let mut keys = PartnerKeys::read(bundle);
            assert!(check(&keys, 1_000).is_ok(), "the retiring key still verifies in its window");
            assert!(matches!(check(&keys, 1_001), Err(NotFromPartner::KeyUnusable(_))));
            keys.revoke(&alpha);
            assert!(matches!(check(&keys, 0), Err(NotFromPartner::Unknown)));
        }

        /// While one acceptable key works, a signature none made is a bad signature: the partner can be told from a
        /// forger, so the unusable key beside it explains nothing. Seen failing first: the forger was answered
        /// *key unusable*.
        #[test]
        fn a_forger_is_a_forger_beside_an_unusable_key() {
            use mycelium_core::sig::{domain, SecretKey};
            let (_, pk) = keypair();
            let alpha = did("alpha.example");
            let mut weak = [0u8; 32];
            weak[0] = 1;
            let forged = sign_as(&domain::FEDERATION_CALL, &SecretKey::ed25519(&SigningKey::from_bytes(&[9; 32])), b"payload");
            for (current, retiring) in [(pk, weak), (weak, pk)] {
                let mut bundle = TrustBundle::trusting([(alpha.clone(), retiring)]);
                bundle.rotate(&alpha, current, 1_000);
                let keys = PartnerKeys::read(bundle);
                let answer = keys.verify(&domain::FEDERATION_CALL, &alpha, 0, b"payload", &forged);
                assert!(matches!(answer, Err(NotFromPartner::Signature)), "{answer:?}");
            }
        }

        /// A partner listed twice is trusted by its first entry alone, and that is said when the bundle is read.
        #[test]
        fn a_partner_listed_twice_is_warned_about() {
            let log = crate::test_util::Warnings::capture();
            let (_, pk) = keypair();
            PartnerKeys::read(TrustBundle::trusting([(did("alpha.example"), pk), (did("beta.example"), pk)]));
            assert_eq!(log.take(), Vec::<String>::new());
            PartnerKeys::read(TrustBundle::trusting([(did("alpha.example"), pk), (did("beta.example"), pk), (did("alpha.example"), [7; 32])]));
            let said = log.take();
            assert!(said.iter().any(|w| w.contains("alpha.example") && w.contains("more than once")), "{said:?}");
        }
    }
}
