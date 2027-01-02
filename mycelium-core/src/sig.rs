//! **The signing envelope** (`mycelium/sig/v3`) and the registry of domains: the one place that builds signed bytes,
//! signs them and verifies them. Reference: `docs/reference/signatures.md`.
//!
//! ```text
//! offset  size  field
//! 0       16    "mycelium/sig/v3" 0x00
//! 16      1     suite          0x01 Ed25519 | 0x02 ECDSA P-256 SHA-256 | 0x03 Ed25519 AND ML-DSA-65
//! 17      1     d = length of the domain name (1..=255)
//! 18      d     domain name, ASCII
//! 18+d    1     scope kind     0x00 none | 0x01 fleet | 0x02 origin
//! 19+d    32    scope id       zeros | the verifier's own fleet id | the fleet id the record states
//! 51+d    32    key id         SHA-256("mycelium/key/v3" 0x00 || suite || public key bytes)
//! 83+d    8     n = payload length, u64 little-endian
//! 91+d    n     payload
//! ```
//!
//! A record carries a [`Signature`]: suite (1) ‖ key hint (8, the first bytes of the key id) ‖ the signature bytes.
//!
//! # What the types hold
//!
//! - A caller names a domain from [`domain`]; nothing outside this module can make one.
//! - The scope is part of the domain's type. Signing or verifying in a [`Fleet`] domain takes a [`FleetId`], in an
//!   [`Origin`] domain an [`OriginFleet`], in an [`Unscoped`] one `()`. Leaving it out does not compile:
//!
//! ```compile_fail,E0308
//! use mycelium_core::sig::{domain, sign, SecretKey};
//! let key = SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
//! let _ = sign(&domain::IDENTITY_ROLE, (), &key, b"claim"); // a fleet record without a fleet
//! ```
//!
//! ```compile_fail,E0308
//! use mycelium_core::sig::{domain, sign, FleetId, SecretKey};
//! let key = SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
//! let fleet = FleetId::from_bytes([1; 32]).unwrap();
//! let _ = sign(&domain::FACTS_DOCUMENT, fleet, &key, b"{}"); // an origin is stated, not assumed
//! ```
//!
//! ```
//! use mycelium_core::sig::{domain, sign, verify, FleetId, SecretKey};
//! let key = SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[7; 32]));
//! let fleet = FleetId::from_bytes([1; 32]).unwrap();
//! let signature = sign(&domain::IDENTITY_ROLE, fleet, &key, b"claim").unwrap();
//! assert!(verify(&domain::IDENTITY_ROLE, fleet, &[key.public().clone()], b"claim", &signature).is_ok());
//! ```
//!
//! The module of deliberately wrong signatures, `forge`, is in test builds only:
//!
#![cfg_attr(not(feature = "test-support"), doc = "```compile_fail,E0432")]
#![cfg_attr(feature = "test-support", doc = "```")]
//! use mycelium_core::sig::forge;
//! ```
//!
//! # What a verifier does
//!
//! The domain fixes exactly one suite. The suite byte a record carries selects nothing: it can only cause a refusal,
//! and does so before any cryptography. Candidate keys are the ones the caller allows for the author the record names;
//! there is no way to look a key up by its hint. Every refusal has a name ([`Refusal::code`]) and, in a build with
//! `metrics`, is counted by domain and name (`mycelium_signatures_refused_total`).
//!
//! **Signature bytes are never an identity.** ECDSA and ML-DSA sign the same message differently each time: de-duplicate
//! and replay-check on the payload.
//!
//! # What is not here
//!
//! Of the substrate's records, the CA's endorsement of a node's key and its revocation of one, a node's revocation of its own, the consensus
//! messages, a gateway's caller envelope with its window, a grant, its use and an authority's checkpoint, the federation's
//! statements (`mycelium::federation`), AgentFacts (`mycelium-agentfacts`), the contract net's (`mycelium-commitment`), and the
//! knowledge layer's records, heads and cohorts with the rights ledger's head are signed in this form. Each other kind moves here in a
//! change of its own, and `scripts/signature-sites-baseline.txt` lists every place that still signs or verifies by hand.

use aws_lc_rs::signature::{EcdsaKeyPair, KeyPair, PqdsaKeyPair, UnparsedPublicKey};
use ed25519_dalek::{SigningKey, VerifyingKey};
use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

/// What every message signed here begins with, whatever the version of the format.
/// [`is_enveloped`] is the test for it.
pub const PREFIX_FAMILY: &[u8] = b"mycelium/sig/";
const PREFIX: &[u8; 16] = b"mycelium/sig/v3\0";
const KEY_PREFIX: &[u8; 16] = b"mycelium/key/v3\0";

const ED25519_KEY: usize = 32;
const ED25519_SIG: usize = 64;
const P256_POINT: usize = 65;
/// The longest DER encoding of a P-256 signature: a SEQUENCE of two 33-byte INTEGERs.
const P256_SIG_MAX: usize = 72;
/// The shortest: a SEQUENCE of two one-byte INTEGERs.
const P256_SIG_MIN: usize = 8;
const ML_DSA_65_KEY: usize = 1952;
const ML_DSA_65_SIG: usize = 3309;
const PAIR_KEY: usize = ED25519_KEY + ML_DSA_65_KEY;
const PAIR_SIG: usize = ED25519_SIG + ML_DSA_65_SIG;
const HINT: usize = 8;
const HEADER: usize = 1 + HINT;
/// The longest carried signature [`Signature::from_bytes`] keeps: the header and two ML-DSA halves. The longest one that
/// can verify is a pair, `HEADER + PAIR_SIG`; the room above it is so that a pair with its larger half repeated is refused
/// by that name.
const MAX_CARRIED: usize = HEADER + 2 * ML_DSA_65_SIG;

/// How many keys that fit the hint [`verify`] tries: the cap on a node's kept keys.
pub const MAX_KEYS_TRIED: usize = 16;

/// Does `msg` begin as a message of this module's format does? For an application that signs bytes it is given with a key of its own, which
/// refuses such a message, so that it can never produce a signature this module would accept. This library has no such function.
pub fn is_enveloped(msg: &[u8]) -> bool {
    msg.starts_with(PREFIX_FAMILY)
}

// ── Suites ───────────────────────────────────────────────────────────────────────────────────

/// Which algorithm, or pair of algorithms, a domain's signatures are made with. One per domain, fixed in the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Suite {
    /// Ed25519, verified strictly.
    Ed25519,
    /// ECDSA over P-256 with SHA-256, strict DER, with the lower of the two values of `s` that verify.
    P256,
    /// Ed25519 **and** ML-DSA-65 over the same bytes. Both must verify.
    Pair,
}

impl Suite {
    /// The byte that names the suite, in a signature and in the signed bytes.
    pub const fn byte(self) -> u8 {
        match self {
            Suite::Ed25519 => 1,
            Suite::P256 => 2,
            Suite::Pair => 3,
        }
    }

    const fn from_byte(b: u8) -> Option<Suite> {
        match b {
            1 => Some(Suite::Ed25519),
            2 => Some(Suite::P256),
            3 => Some(Suite::Pair),
            _ => None,
        }
    }
}

// ── Scopes ───────────────────────────────────────────────────────────────────────────────────

mod sealed {
    pub trait Sealed {
        fn scope_id(id: &Self::Id) -> [u8; 32]
        where
            Self: super::Scope;
    }
}

/// Whose records a domain's signatures belong to. Implemented by [`Fleet`], [`Origin`] and [`Unscoped`] only.
pub trait Scope: sealed::Sealed + 'static {
    /// What a caller must state to sign or verify in this scope.
    type Id: Copy;
}

/// A record of one fleet. The verifier uses **its own** fleet's id, never one the record states.
#[derive(Debug, Clone, Copy)]
pub enum Fleet {}

/// A record that states the fleet it comes from, for a reader that may be in none.
#[derive(Debug, Clone, Copy)]
pub enum Origin {}

/// A record that belongs to no fleet: its payload names whoever it is for.
#[derive(Debug, Clone, Copy)]
pub enum Unscoped {}

impl sealed::Sealed for Fleet {
    fn scope_id(id: &FleetId) -> [u8; 32] {
        id.0
    }
}
impl Scope for Fleet {
    type Id = FleetId;
}
impl sealed::Sealed for Origin {
    fn scope_id(id: &OriginFleet) -> [u8; 32] {
        id.0.0
    }
}
impl Scope for Origin {
    type Id = OriginFleet;
}
impl sealed::Sealed for Unscoped {
    fn scope_id((): &()) -> [u8; 32] {
        [0; 32]
    }
}
impl Scope for Unscoped {
    type Id = ();
}

/// The scope kind as data, for the registry's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScopeKind {
    /// [`Unscoped`].
    Unscoped,
    /// [`Fleet`].
    Fleet,
    /// [`Origin`].
    Origin,
}

impl ScopeKind {
    /// The byte that names the scope kind in the signed bytes.
    pub const fn byte(self) -> u8 {
        match self {
            ScopeKind::Unscoped => 0,
            ScopeKind::Fleet => 1,
            ScopeKind::Origin => 2,
        }
    }
}

/// A fleet's 32-byte id.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FleetId([u8; 32]);

impl FleetId {
    /// `None` for all zeros, which is what "no fleet" is written as and what a buffer nobody filled holds.
    pub const fn from_bytes(id: [u8; 32]) -> Option<FleetId> {
        let mut i = 0;
        while i < 32 {
            if id[i] != 0 {
                return Some(FleetId(id));
            }
            i += 1;
        }
        None
    }

    /// The id's bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Display for FleetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(f, &self.0)
    }
}

/// Why a text is no fleet's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotAFleetId;

impl fmt::Display for NotAFleetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a fleet's id: 64 lowercase hex digits, not all zero, as `mycelium tls show` gives it")
    }
}

impl std::error::Error for NotAFleetId {}

/// From the text [`Display`](fmt::Display) writes, and from no other.
impl std::str::FromStr for FleetId {
    type Err = NotAFleetId;

    fn from_str(text: &str) -> Result<FleetId, NotAFleetId> {
        let digit = |b: u8| match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            _ => Err(NotAFleetId),
        };
        let text: &[u8; 64] = text.as_bytes().try_into().map_err(|_| NotAFleetId)?;
        let mut id = [0u8; 32];
        for (byte, pair) in id.iter_mut().zip(text.chunks_exact(2)) {
            *byte = digit(pair[0])? << 4 | digit(pair[1])?;
        }
        FleetId::from_bytes(id).ok_or(NotAFleetId)
    }
}

impl fmt::Debug for FleetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FleetId({self})")
    }
}

/// The fleet a record **says** it comes from. A type of its own, so that a reader cannot pass a stated fleet where its
/// own belongs, or the reverse. A reader inside a fleet compares it with its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OriginFleet(pub FleetId);

// ── Domains ──────────────────────────────────────────────────────────────────────────────────

/// How a signing key's validity is judged when a record of the domain is read. Registry data: nothing reads it yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyJudging {
    /// The key's certificate must be valid now.
    Live,
    /// Judged as history: the record is linked to one a currently trusted key signed.
    History,
    /// A key placed in configuration, the CA's, or the caller's own: certificate dates play no part.
    Configured,
    /// [`Live`](Self::Live), or as a stored statement.
    LiveOrStored,
    /// The domain has a rule of its own.
    OwnRule,
}

/// One row of the registry, as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct DomainInfo {
    /// The name inside the signed bytes.
    pub name: &'static str,
    /// The one suite the domain is signed with.
    pub suite: Suite,
    /// Whose records these are.
    pub scope: ScopeKind,
    /// How the signing key is judged at read.
    pub judging: KeyJudging,
}

/// What a signature is about. The only values are the constants in [`domain`].
pub struct Domain<S: Scope> {
    info: DomainInfo,
    scope: PhantomData<fn() -> S>,
}

impl<S: Scope> Domain<S> {
    /// The registry's row.
    pub const fn info(&self) -> &DomainInfo {
        &self.info
    }
}

macro_rules! registry {
    ($( $(#[$doc:meta])* $id:ident = $name:literal, $suite:ident, $scope:ident, $judging:ident; )*) => {
        /// **The registry of domains.** One constant per kind of record; a name is never reused for another meaning, and
        /// a change of suite is a new name.
        pub mod domain {
            use super::{Domain, DomainInfo, Fleet, KeyJudging, Origin, ScopeKind, Suite, Unscoped};
            use std::marker::PhantomData;
            $(
                $(#[$doc])*
                pub const $id: Domain<$scope> = Domain {
                    info: DomainInfo { name: $name, suite: Suite::$suite, scope: ScopeKind::$scope, judging: KeyJudging::$judging },
                    scope: PhantomData,
                };
            )*
            /// Every domain above, in order: made from the same lines, so a new one is in it.
            pub(super) const ALL: &[DomainInfo] = &[$( *$id.info() ),*];
        }
    };
}

registry! {
    /// The CA's endorsement of a node's keys.
    CA_KEY_ENDORSEMENT = "ca/key-endorsement", Pair, Fleet, Configured;
    /// The CA's revocation of one of a node's keys.
    CA_KEY_REVOCATION = "ca/key-revocation", Pair, Fleet, Configured;
    /// A CA's commitment to its successor.
    CA_SUCCESSION = "ca/succession", Pair, Fleet, Configured;
    /// A node's revocation of one of its keys.
    IDENTITY_REVOCATION = "identity/revocation", Pair, Fleet, OwnRule;
    /// An operator's removal of a member.
    MEMBERSHIP_REMOVAL = "membership/removal", Pair, Fleet, Configured;
    /// A node's role claim.
    IDENTITY_ROLE = "identity/role", Ed25519, Fleet, Live;
    /// The name of a node's process.
    IDENTITY_PROCESS = "identity/process", Ed25519, Fleet, Live;
    /// The calls a node that is full did not run.
    CALL_BUSY = "call/busy", Ed25519, Fleet, Live;
    /// One audit record.
    AUDIT_RECORD = "audit/record", Ed25519, Fleet, History;
    /// A checkpoint of an audit stream.
    AUDIT_CHECKPOINT = "audit/checkpoint", Pair, Fleet, History;
    /// A policy over who may provide or call a capability.
    CAPABILITY_POLICY = "capability/policy", Pair, Fleet, Configured;
    /// A consensus message.
    CONSENSUS_MESSAGE = "consensus/message", Ed25519, Fleet, Live;
    /// A gateway's statement of whose call it carries.
    CALL_ENVELOPE = "call/envelope", Ed25519, Fleet, Live;
    /// A client's own signature on a call.
    CALL_CLIENT = "call/client", Ed25519, Fleet, Live;
    /// The window a gateway opens for a call.
    CALL_WINDOW = "call/window", Ed25519, Fleet, Live;
    /// A grant request, by the node that asked.
    GRANT_REQUEST = "grant/request", Ed25519, Fleet, Live;
    /// A decision on a grant request, made by a service.
    GRANT_DECISION_SERVICE = "grant/decision-service", Ed25519, Fleet, Live;
    /// A decision on a grant request, made with a person's consent key.
    GRANT_DECISION_CONSENT = "grant/decision-consent", P256, Fleet, Live;
    /// A record that a grant was used or released.
    GRANT_USE = "grant/use", Ed25519, Fleet, Live;
    /// A node's refusal of a grant request.
    GRANT_REFUSAL = "grant/refusal", Ed25519, Fleet, Live;
    /// A mandate's grant.
    MANDATE_GRANT = "mandate/grant", Ed25519, Fleet, Live;
    /// A holder's proof that it holds a grant's key.
    MANDATE_POSSESSION = "mandate/possession", Ed25519, Fleet, Live;
    /// An authority's checkpoint of what it has revoked.
    MANDATE_CHECKPOINT = "mandate/checkpoint", Ed25519, Fleet, Live;
    /// A call from one administrative domain to another.
    FEDERATION_CALL = "federation/call", Ed25519, Unscoped, Configured;
    /// The catalogue one administrative domain answers another with.
    FEDERATION_CATALOGUE = "federation/catalogue", Ed25519, Unscoped, Configured;
    /// An administrative domain's descriptor.
    FEDERATION_DESCRIPTOR = "federation/descriptor", Ed25519, Unscoped, Configured;
    /// A knowledge record a member issued.
    KNOWLEDGE_MEMBER_RECORD = "knowledge/member-record", Ed25519, Fleet, LiveOrStored;
    /// The head of a member's knowledge stream.
    KNOWLEDGE_MEMBER_HEAD = "knowledge/member-head", Ed25519, Fleet, LiveOrStored;
    /// A knowledge record an outside issuer made.
    KNOWLEDGE_EXTERNAL_RECORD = "knowledge/external-record", Ed25519, Unscoped, Configured;
    /// The head of an outside issuer's knowledge stream.
    KNOWLEDGE_EXTERNAL_HEAD = "knowledge/external-head", Ed25519, Unscoped, Configured;
    /// An operator's declaration of a cohort.
    KNOWLEDGE_COHORT = "knowledge/cohort", Ed25519, Fleet, Configured;
    /// The head of a rights ledger.
    RIGHTS_HEAD = "rights/head", Ed25519, Fleet, Configured;
    /// An AgentFacts document.
    FACTS_DOCUMENT = "facts/document", Ed25519, Origin, Live;
    /// One field of AgentFacts.
    FACTS_FIELD = "facts/field", Ed25519, Origin, Live;
    /// A commitment's announcement, by its declarer.
    COMMITMENT_ANNOUNCEMENT = "commitment/announcement", Ed25519, Fleet, Configured;
    /// A commitment's offer.
    COMMITMENT_OFFER = "commitment/offer", Ed25519, Fleet, Configured;
    /// The close of a commitment's offers.
    COMMITMENT_CLOSE = "commitment/close", Ed25519, Fleet, Configured;
    /// A commitment's award.
    COMMITMENT_AWARD = "commitment/award", Ed25519, Fleet, Configured;
    /// The awardee's report on a commitment.
    COMMITMENT_REPORT = "commitment/report", Ed25519, Fleet, Configured;
    /// The assessment of a commitment.
    COMMITMENT_ASSESSMENT = "commitment/assessment", Ed25519, Fleet, Configured;
    /// A publisher's line in the artifact catalogue.
    CATALOGUE_ENTRY = "catalogue/entry", Pair, Unscoped, Configured;
    /// A reviewer's acceptance of a catalogue line.
    CATALOGUE_ACCEPTANCE = "catalogue/acceptance", Pair, Unscoped, Configured;
}

/// Every domain of the registry. Application domains (`app/…`) are not in it.
pub const fn registry() -> &'static [DomainInfo] {
    domain::ALL
}

/// Names set aside for records that do not exist in this form yet. Not domains: nothing can sign under one.
pub const RESERVED_DOMAIN_NAMES: &[&str] = &[
    "kv/entry",
    "mesh/message",
    "mesh/bulk-ticket",
    "swim/datagram",
    "group/join",
    "catalogue/withdrawal",
    "operator/setting",
    "audit/anchor",
];

/// The name an application gives its own kind of record: 1 to 64 of `a-z`, `0-9`, `.` and `-`. It is signed as
/// `app/{name}`, and no domain of the registry begins with `app/`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppName(String);

impl AppName {
    /// `None` when `name` is not 1 to 64 of the characters allowed.
    pub fn new(name: &str) -> Option<AppName> {
        let ok = (1..=64).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'));
        ok.then(|| AppName(name.to_string()))
    }

    /// The name, without `app/`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn domain(&self) -> String {
        format!("app/{}", self.0)
    }
}

// ── Keys ─────────────────────────────────────────────────────────────────────────────────────

/// Why a public key cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyRefused {
    /// Not the length the suite's keys have.
    Length,
    /// Not the one encoding of a point on the curve.
    Encoding,
    /// An Ed25519 point of small order, under which one signature fits many messages.
    SmallOrder,
    /// An Ed25519 point with a part of small order: verifiers disagree on what it signed.
    MixedOrder,
}

impl KeyRefused {
    /// The refusal's stable name.
    pub const fn code(self) -> &'static str {
        match self {
            KeyRefused::Length => "length",
            KeyRefused::Encoding => "encoding",
            KeyRefused::SmallOrder => "small_order",
            KeyRefused::MixedOrder => "mixed_order",
        }
    }
}

impl fmt::Display for KeyRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeyRefused::Length => "the public key has the wrong length for its suite",
            KeyRefused::Encoding => "the public key is not the canonical encoding of a point on its curve",
            KeyRefused::SmallOrder => "the public key is a point of small order",
            KeyRefused::MixedOrder => "the public key has a part of small order",
        })
    }
}
impl std::error::Error for KeyRefused {}

/// The SHA-256 of `"mycelium/key/v3" 0x00 ‖ suite ‖ public key bytes`. The suite is inside it, so a node's Ed25519 key
/// alone and as half of a pair are two ids.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId([u8; 32]);

impl KeyId {
    fn of(suite: Suite, key: &[u8]) -> KeyId {
        let mut h = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
        h.update(KEY_PREFIX);
        h.update(&[suite.byte()]);
        h.update(key);
        let mut id = [0; 32];
        id.copy_from_slice(h.finish().as_ref());
        KeyId(id)
    }

    /// The id a configuration names: these 32 bytes as they are.
    pub const fn from_bytes(id: [u8; 32]) -> KeyId {
        KeyId(id)
    }

    /// The id of the key these bytes would be in `suite`, without reading them as one. For choosing the key to read: a
    /// record carries its signer's key, and the reader first asks whether it is one it trusts.
    pub fn of_bytes(suite: Suite, key: &[u8]) -> KeyId {
        KeyId::of(suite, key)
    }

    /// The id's bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Read an id as [`Display`](fmt::Display) writes it: 64 lower-case hex digits.
    pub fn from_hex(text: &str) -> Option<KeyId> {
        let mut id = [0; 32];
        if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        for (i, b) in id.iter_mut().enumerate() {
            *b = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(KeyId(id))
    }

    fn hint(&self) -> [u8; HINT] {
        let mut hint = [0; HINT];
        hint.copy_from_slice(&self.0[..HINT]);
        hint
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_hex(f, &self.0)
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({self})")
    }
}

/// A public key and the suite it is for.
///
/// Its bytes are the raw 32-byte key (Ed25519), the 65-byte uncompressed X9.63 point (P-256), or
/// `ed25519 (32) ‖ ml-dsa-65 (1952)` (the pair).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PublicKey {
    suite: Suite,
    bytes: Box<[u8]>,
    id: KeyId,
}

impl PublicKey {
    /// Read a key of `suite`. An Ed25519 key, alone or in a pair, must be canonically encoded and in the group's
    /// prime-order part, which every key made from a seed is; a P-256 key must be an uncompressed point on the curve.
    ///
    /// Reading an Ed25519 key costs about as much as a verification, so keep the value rather than read it for each record.
    pub fn from_bytes(suite: Suite, bytes: &[u8]) -> Result<PublicKey, KeyRefused> {
        match suite {
            Suite::Ed25519 => check_ed25519_key(bytes)?,
            Suite::P256 => {
                if bytes.len() != P256_POINT {
                    return Err(KeyRefused::Length);
                }
                // Of 65 bytes only the uncompressed form parses.
                if p256::PublicKey::from_sec1_bytes(bytes).is_err() {
                    return Err(KeyRefused::Encoding);
                }
            }
            Suite::Pair => {
                if bytes.len() != PAIR_KEY {
                    return Err(KeyRefused::Length);
                }
                check_ed25519_key(&bytes[..ED25519_KEY])?;
            }
        }
        Ok(PublicKey::of(suite, bytes))
    }

    fn of(suite: Suite, bytes: &[u8]) -> PublicKey {
        PublicKey { suite, bytes: bytes.into(), id: KeyId::of(suite, bytes) }
    }

    /// Which suite's key this is.
    pub fn suite(&self) -> Suite {
        self.suite
    }

    /// The key's bytes, as [`from_bytes`](Self::from_bytes) reads them.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The key's id.
    pub fn id(&self) -> &KeyId {
        &self.id
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({:?}, {})", self.suite, self.id)
    }
}

fn check_ed25519_key(bytes: &[u8]) -> Result<(), KeyRefused> {
    let raw: &[u8; ED25519_KEY] = bytes.try_into().map_err(|_| KeyRefused::Length)?;
    let key = VerifyingKey::from_bytes(raw).map_err(|_| KeyRefused::Encoding)?;
    // `from_bytes` also reads a y-coordinate at or above the field's prime; written again, that is another string.
    if key.to_edwards().compress().as_bytes() != raw {
        return Err(KeyRefused::Encoding);
    }
    if key.is_weak() {
        return Err(KeyRefused::SmallOrder);
    }
    if !key.to_edwards().is_torsion_free() {
        return Err(KeyRefused::MixedOrder);
    }
    Ok(())
}

/// The keys a reader has read, kept: reading one costs about as much as verifying with it. For keys that come from
/// a trusted set, which is small; past [`KeyCache::MAX`] of a kind it starts again.
#[derive(Default)]
pub struct KeyCache {
    ed25519: papaya::HashMap<[u8; ED25519_KEY], Option<PublicKey>>,
    pairs: papaya::HashMap<KeyId, Option<PublicKey>>,
}

impl KeyCache {
    /// How many keys of each kind it keeps.
    pub const MAX: usize = 4096;

    /// `raw` as an Ed25519 key, or `None` when it is not one ([`PublicKey::from_bytes`]).
    pub fn ed25519(&self, raw: &[u8; ED25519_KEY]) -> Option<PublicKey> {
        Self::kept(&self.ed25519, *raw, Suite::Ed25519, raw)
    }

    /// `raw` as a pair, or `None` when it is not one. `id` is its id ([`KeyId::of_bytes`]), which a caller has at hand.
    pub fn pair(&self, id: KeyId, raw: &[u8]) -> Option<PublicKey> {
        Self::kept(&self.pairs, id, Suite::Pair, raw).filter(|k| k.as_bytes() == raw)
    }

    fn kept<K: std::hash::Hash + Eq>(map: &papaya::HashMap<K, Option<PublicKey>>, at: K, suite: Suite, raw: &[u8]) -> Option<PublicKey> {
        let kept = map.pin();
        if let Some(key) = kept.get(&at) {
            return key.clone();
        }
        let key = PublicKey::from_bytes(suite, raw).ok();
        if kept.len() >= Self::MAX {
            kept.clear();
        }
        kept.insert(at, key.clone());
        key
    }
}

enum Secret {
    Ed25519(SigningKey),
    P256(EcdsaKeyPair),
    Pair(SigningKey, PqdsaKeyPair),
}

/// A signing key and the suite it is for.
pub struct SecretKey {
    secret: Secret,
    public: PublicKey,
}

impl SecretKey {
    /// An Ed25519 key.
    pub fn ed25519(key: &SigningKey) -> SecretKey {
        let public = PublicKey::of(Suite::Ed25519, key.verifying_key().as_bytes());
        SecretKey { secret: Secret::Ed25519(key.clone()), public }
    }

    /// A P-256 key from its PKCS#8 encoding. `None` when it is not one.
    pub fn p256_pkcs8(pkcs8: &[u8]) -> Option<SecretKey> {
        let pair = EcdsaKeyPair::from_pkcs8(&aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8).ok()?;
        let public = PublicKey::from_bytes(Suite::P256, pair.public_key().as_ref()).ok()?;
        Some(SecretKey { secret: Secret::P256(pair), public })
    }

    /// A pair: the Ed25519 key, and the ML-DSA-65 key that `ml_dsa_seed` expands to (FIPS 204's 32-byte seed). `None`
    /// when the backend cannot expand it.
    pub fn pair(ed25519: &SigningKey, ml_dsa_seed: &[u8; 32]) -> Option<SecretKey> {
        let ml_dsa = PqdsaKeyPair::from_seed(&aws_lc_rs::signature::ML_DSA_65_SIGNING, ml_dsa_seed).ok()?;
        let mut bytes = ed25519.verifying_key().as_bytes().to_vec();
        bytes.extend_from_slice(ml_dsa.public_key().as_ref());
        let public = PublicKey::from_bytes(Suite::Pair, &bytes).ok()?;
        Some(SecretKey { secret: Secret::Pair(ed25519.clone(), ml_dsa), public })
    }

    /// The public half.
    pub fn public(&self) -> &PublicKey {
        &self.public
    }

    /// The raw signature bytes over `msg`, as the suite lays them out.
    fn sign_raw(&self, msg: &[u8]) -> Result<Vec<u8>, SignError> {
        let bytes = match &self.secret {
            Secret::Ed25519(key) => ed25519_sign(key, msg),
            Secret::P256(key) => {
                let sig = self.randomised("sig/ecdsa-p256", msg, || {
                    #[allow(clippy::disallowed_methods)] // the one place
                    let sig = key.sign(&aws_lc_rs::rand::SystemRandom::new(), msg).ok()?;
                    Some(sig.as_ref().to_vec())
                })?;
                let (r, s) = p256_read(&sig).ok_or(SignError::Backend)?;
                if p256_is_high(&s) { p256_write(&r, &p256_negate(&s)) } else { sig }
            }
            Secret::Pair(ed25519, ml_dsa) => {
                let mut both = ed25519_sign(ed25519, msg);
                let sig = self.randomised("sig/ml-dsa-65", msg, || {
                    let mut out = vec![0; ML_DSA_65_SIG];
                    #[allow(clippy::disallowed_methods)] // the one place
                    let written = ml_dsa.sign(msg, &mut out).ok()?;
                    (written == ML_DSA_65_SIG).then_some(out)
                })?;
                if sig.len() != ML_DSA_65_SIG {
                    return Err(SignError::Backend);
                }
                both.extend_from_slice(&sig);
                both
            }
        };
        Ok(bytes)
    }

    /// A signature whose algorithm draws randomness inside the backend: through the simulation seam, which records the
    /// signature and hands it back on replay. The request names the key and the message, so a replay that signs
    /// something else stops there.
    fn randomised(&self, seam: &str, msg: &[u8], sign: impl FnOnce() -> Option<Vec<u8>>) -> Result<Vec<u8>, SignError> {
        let request = || {
            let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, msg);
            let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
            format!("key={} msg={hex}", self.public.id)
        };
        crate::sim_seam::input_bytes(seam, request, sign).ok_or(SignError::Backend)
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey({:?}, {})", self.public.suite, self.public.id)
    }
}

// ── What a record carries ────────────────────────────────────────────────────────────────────

/// A signature as a record carries it: suite (1) ‖ key hint (8) ‖ signature bytes. In JSON, one base64 string (standard
/// alphabet, padded); in a binary encoding, bytes.
///
/// Reading one checks only that it can be one. [`verify`] checks the rest.
#[derive(Clone, PartialEq, Eq)]
pub struct Signature {
    suite: Suite,
    hint: [u8; HINT],
    bytes: Vec<u8>,
}

impl Signature {
    /// Read a carried signature: refused when its suite byte names no suite or no signature has its length.
    pub fn from_bytes(carried: &[u8]) -> Result<Signature, Refusal> {
        let refused = |r| Err(counted("unread", r));
        let Some(&suite) = carried.first() else { return refused(Refusal::SignatureLength) };
        let Some(suite) = Suite::from_byte(suite) else { return refused(Refusal::SuiteUnknown) };
        if carried.len() <= HEADER || carried.len() > MAX_CARRIED {
            return refused(Refusal::SignatureLength);
        }
        let mut hint = [0; HINT];
        hint.copy_from_slice(&carried[1..HEADER]);
        Ok(Signature { suite, hint, bytes: carried[HEADER..].to_vec() })
    }

    /// The suite it says it is of.
    pub fn suite(&self) -> Suite {
        self.suite
    }

    /// Whether it is as long as a signature of its suite is. [`from_bytes`](Self::from_bytes) does not look, and [`verify`] does: this is
    /// for a reader that keeps one which it does not verify.
    pub fn is_whole(&self) -> bool {
        match self.suite {
            Suite::Ed25519 => self.bytes.len() == 64,
            // DER: two numbers of up to 33 bytes.
            Suite::P256 => (8..=72).contains(&self.bytes.len()),
            Suite::Pair => self.bytes.len() == 64 + ML_DSA_65_SIG,
        }
    }

    /// The carried bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.bytes.len());
        out.push(self.suite.byte());
        out.extend_from_slice(&self.hint);
        out.extend_from_slice(&self.bytes);
        out
    }

    /// Read the base64 form. Only the one canonical spelling is read.
    pub fn from_base64(text: &str) -> Result<Signature, Refusal> {
        use base64::Engine;
        if text.len() > MAX_CARRIED.div_ceil(3) * 4 {
            return Err(counted("unread", Refusal::SignatureLength));
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(text).map_err(|_| counted("unread", Refusal::Encoding))?;
        Signature::from_bytes(&bytes)
    }

    /// The base64 form.
    pub fn to_base64(&self) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(self.to_bytes())
    }
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signature({:?}, key ", self.suite)?;
        write_hex(f, &self.hint)?;
        write!(f, "…, {} bytes)", self.bytes.len())
    }
}

impl serde::Serialize for Signature {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if s.is_human_readable() { s.serialize_str(&self.to_base64()) } else { s.serialize_bytes(&self.to_bytes()) }
    }
}

impl<'de> serde::Deserialize<'de> for Signature {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Signature, D::Error> {
        struct Bytes;
        impl<'de> serde::de::Visitor<'de> for Bytes {
            type Value = Signature;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a signature: suite, key hint, signature bytes")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Signature, E> {
                Signature::from_base64(v).map_err(E::custom)
            }
            fn visit_bytes<E: serde::de::Error>(self, v: &[u8]) -> Result<Signature, E> {
                Signature::from_bytes(v).map_err(E::custom)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _: A) -> Result<Signature, A::Error> {
                Err(serde::de::Error::custom(
                    "this is a list of numbers, as Mycelium 2.x wrote a signature: 3.0 reads one base64 string, and what 2.x signed has to be signed again",
                ))
            }
        }
        // `any`, not `str`: so that a list reaches the visitor, which says what it is.
        if d.is_human_readable() { d.deserialize_any(Bytes) } else { d.deserialize_bytes(Bytes) }
    }
}

// ── Refusals ─────────────────────────────────────────────────────────────────────────────────

/// Why a signature was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Refusal {
    /// The suite byte names no suite.
    SuiteUnknown,
    /// A suite, but not the domain's.
    SuiteUnexpected,
    /// Not a length the domain's suite has.
    SignatureLength,
    /// Not canonical base64.
    Encoding,
    /// One half of a pair, alone.
    PairHalfMissing,
    /// One half of a pair, twice.
    PairHalfRepeated,
    /// Both halves, in the wrong order.
    PairHalvesSwapped,
    /// The caller holds no key for the author.
    NoKey,
    /// The caller holds keys for the author, none of the domain's suite.
    KeyKind,
    /// No allowed key's id begins with the hint.
    KeyHint,
    /// More than [`MAX_KEYS_TRIED`] keys fit the hint, and none of those tried verified.
    TooManyKeys,
    /// A P-256 signature with the higher of the two values of `s` that verify.
    P256HighS,
    /// A pair whose ML-DSA half verifies and whose Ed25519 half does not.
    PairEd25519Half,
    /// A pair whose Ed25519 half verifies and whose ML-DSA half does not.
    PairMlDsaHalf,
    /// The signature is not this key's over these bytes: another payload, domain, scope, fleet or key.
    Signature,
}

impl Refusal {
    /// The name a refusal is counted and reported under.
    pub const fn code(self) -> &'static str {
        match self {
            Refusal::SuiteUnknown => "suite_unknown",
            Refusal::SuiteUnexpected => "suite_unexpected",
            Refusal::SignatureLength => "signature_length",
            Refusal::Encoding => "signature_encoding",
            Refusal::PairHalfMissing => "pair_half_missing",
            Refusal::PairHalfRepeated => "pair_half_repeated",
            Refusal::PairHalvesSwapped => "pair_halves_swapped",
            Refusal::NoKey => "no_key",
            Refusal::KeyKind => "key_kind",
            Refusal::KeyHint => "key_hint",
            Refusal::TooManyKeys => "too_many_keys",
            Refusal::P256HighS => "p256_high_s",
            Refusal::PairEd25519Half => "pair_ed25519_half",
            Refusal::PairMlDsaHalf => "pair_ml_dsa_half",
            Refusal::Signature => "signature",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the signature is refused: {}", self.code())
    }
}
impl std::error::Error for Refusal {}

/// Count a refusal and hand it back. An application's names are its own and unbounded, so they share one label, `app`.
fn counted(domain: &'static str, refusal: Refusal) -> Refusal {
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_signatures_refused_total", "domain" => domain, "reason" => refusal.code()).increment(1);
    tracing::debug!(domain, reason = refusal.code(), "a signature was refused");
    refusal
}

/// Why nothing was signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SignError {
    /// The key is not of the domain's suite.
    KeyKind,
    /// The cryptographic backend failed.
    Backend,
}

impl fmt::Display for SignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SignError::KeyKind => "the key is not of the suite the domain is signed with",
            SignError::Backend => "the cryptographic backend could not sign",
        })
    }
}
impl std::error::Error for SignError {}

// ── The envelope ─────────────────────────────────────────────────────────────────────────────

/// What the signed bytes say beside the key and the payload.
struct Context<'a> {
    suite: u8,
    domain: Cow<'a, str>,
    scope_kind: u8,
    scope_id: [u8; 32],
}

impl Context<'_> {
    /// **The signed bytes.** The one place that lays them out.
    fn signed_bytes(&self, key: &KeyId, payload: &[u8]) -> Vec<u8> {
        let name = self.domain.as_bytes();
        // The registry's names and an application's are at most 68 bytes; the registry's tests hold it.
        let len = u8::try_from(name.len()).expect("a domain name is at most 255 bytes");
        let mut out = Vec::with_capacity(91 + name.len() + payload.len());
        out.extend_from_slice(PREFIX);
        out.push(self.suite);
        out.push(len);
        out.extend_from_slice(name);
        out.push(self.scope_kind);
        out.extend_from_slice(&self.scope_id);
        out.extend_from_slice(&key.0);
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }
}

fn context<S: Scope>(domain: &Domain<S>, scope: &S::Id) -> Context<'static> {
    let info = domain.info;
    Context {
        suite: info.suite.byte(),
        domain: Cow::Borrowed(info.name),
        scope_kind: info.scope.byte(),
        scope_id: <S as sealed::Sealed>::scope_id(scope),
    }
}

fn app_context(fleet: &FleetId, name: &AppName) -> Context<'static> {
    Context { suite: Suite::Ed25519.byte(), domain: Cow::Owned(name.domain()), scope_kind: ScopeKind::Fleet.byte(), scope_id: fleet.0 }
}

/// Sign `payload` as a record of `domain`, in `scope`.
pub fn sign<S: Scope>(domain: &Domain<S>, scope: S::Id, key: &SecretKey, payload: &[u8]) -> Result<Signature, SignError> {
    sign_in(domain.info.suite, &context(domain, &scope), key, payload)
}

/// Sign an application's own data, under `app/{name}` and `fleet`. The key is an Ed25519 one.
pub fn sign_app(fleet: FleetId, name: &AppName, key: &SecretKey, payload: &[u8]) -> Result<Signature, SignError> {
    sign_in(Suite::Ed25519, &app_context(&fleet, name), key, payload)
}

fn sign_in(suite: Suite, context: &Context<'_>, key: &SecretKey, payload: &[u8]) -> Result<Signature, SignError> {
    if key.public.suite != suite {
        return Err(SignError::KeyKind);
    }
    let bytes = key.sign_raw(&context.signed_bytes(&key.public.id, payload))?;
    Ok(Signature { suite, hint: key.public.id.hint(), bytes })
}

/// Verify `signature` over `payload` as a record of `domain`, in `scope`, and return the key that made it.
///
/// `candidates` are the keys **allowed for the author the record names** — a node's trusted keys, an issuer's configured
/// ones — never a set gathered by the hint. Those of the domain's suite whose id begins with the hint are each tried, up
/// to [`MAX_KEYS_TRIED`]; two keys can be made to share a hint, so the first is not assumed to be the one.
pub fn verify<'k, S: Scope>(
    domain: &Domain<S>,
    scope: S::Id,
    candidates: &'k [PublicKey],
    payload: &[u8],
    signature: &Signature,
) -> Result<&'k PublicKey, Refusal> {
    verify_in(domain.info.suite, &context(domain, &scope), candidates, payload, signature).map_err(|r| counted(domain.info.name, r))
}

/// Verify a signature [`sign_app`] made, as [`verify`] does.
pub fn verify_app<'k>(
    fleet: FleetId,
    name: &AppName,
    candidates: &'k [PublicKey],
    payload: &[u8],
    signature: &Signature,
) -> Result<&'k PublicKey, Refusal> {
    verify_in(Suite::Ed25519, &app_context(&fleet, name), candidates, payload, signature).map_err(|r| counted("app", r))
}

fn verify_in<'k>(suite: Suite, context: &Context<'_>, candidates: &'k [PublicKey], payload: &[u8], signature: &Signature) -> Result<&'k PublicKey, Refusal> {
    if signature.suite != suite {
        return Err(Refusal::SuiteUnexpected);
    }
    check_length(suite, signature.bytes.len())?;
    if candidates.is_empty() {
        return Err(Refusal::NoKey);
    }
    if !candidates.iter().any(|k| k.suite == suite) {
        return Err(Refusal::KeyKind);
    }
    let mut tried: Vec<&KeyId> = Vec::new();
    let mut last = Refusal::KeyHint;
    for key in candidates.iter().filter(|k| k.suite == suite && k.id.hint() == signature.hint) {
        if tried.contains(&&key.id) {
            continue; // the same key, listed twice
        }
        if tried.len() == MAX_KEYS_TRIED {
            return Err(Refusal::TooManyKeys);
        }
        tried.push(&key.id);
        match verify_raw(key, &context.signed_bytes(&key.id, payload), &signature.bytes) {
            Ok(()) => return Ok(key),
            Err(refusal) => last = refusal,
        }
    }
    Err(last)
}

fn check_length(suite: Suite, len: usize) -> Result<(), Refusal> {
    const TWO_ED25519: usize = 2 * ED25519_SIG;
    const TWO_ML_DSA: usize = 2 * ML_DSA_65_SIG;
    match (suite, len) {
        (Suite::Ed25519, ED25519_SIG) | (Suite::P256, P256_SIG_MIN..=P256_SIG_MAX) | (Suite::Pair, PAIR_SIG) => Ok(()),
        (Suite::Pair, ED25519_SIG | ML_DSA_65_SIG) => Err(Refusal::PairHalfMissing),
        (Suite::Pair, TWO_ED25519 | TWO_ML_DSA) => Err(Refusal::PairHalfRepeated),
        _ => Err(Refusal::SignatureLength),
    }
}

/// Does `sig`, of a length its suite has, verify over `msg` under `key`?
fn verify_raw(key: &PublicKey, msg: &[u8], sig: &[u8]) -> Result<(), Refusal> {
    match key.suite {
        Suite::Ed25519 => ed25519_verify(&key.bytes, msg, sig).then_some(()).ok_or(Refusal::Signature),
        Suite::P256 => {
            let (_, s) = p256_read(sig).ok_or(Refusal::Signature)?;
            if p256_is_high(&s) {
                return Err(Refusal::P256HighS);
            }
            #[allow(clippy::disallowed_methods)] // the one place
            let ok = UnparsedPublicKey::new(&aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1, &key.bytes).verify(msg, sig).is_ok();
            ok.then_some(()).ok_or(Refusal::Signature)
        }
        Suite::Pair => {
            let (ed25519_key, ml_dsa_key) = key.bytes.split_at(ED25519_KEY);
            let (ed25519_sig, ml_dsa_sig) = sig.split_at(ED25519_SIG);
            // Both, always: which half failed is in the refusal's name.
            let ed25519 = ed25519_verify(ed25519_key, msg, ed25519_sig);
            #[allow(clippy::disallowed_methods)] // the one place
            let ml_dsa = UnparsedPublicKey::new(&aws_lc_rs::signature::ML_DSA_65, ml_dsa_key).verify(msg, ml_dsa_sig).is_ok();
            match (ed25519, ml_dsa) {
                (true, true) => Ok(()),
                (false, true) => Err(Refusal::PairEd25519Half),
                (true, false) => Err(Refusal::PairMlDsaHalf),
                (false, false) if ed25519_verify(ed25519_key, msg, &sig[ML_DSA_65_SIG..]) => Err(Refusal::PairHalvesSwapped),
                (false, false) => Err(Refusal::Signature),
            }
        }
    }
}

/// Half of the P-256 group's order, rounded down: the highest `s` made or read here.
const P256_HALF_ORDER: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0x80, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xde, 0x73, 0x7d, 0x56, 0xd3, 0x8b, 0xcf, 0x42, 0x79, 0xdc,
    0xe5, 0x61, 0x7e, 0x31, 0x92, 0xa8,
];
const P256_ORDER: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9,
    0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
];

/// `(r, s)` of a DER signature, big-endian. `None` for anything but the one DER encoding of two integers of 1 to 32 bytes
/// that are not negative; whether they are in range is the verifier's to say.
fn p256_read(der: &[u8]) -> Option<([u8; 32], [u8; 32])> {
    fn integer(der: &[u8]) -> Option<([u8; 32], &[u8])> {
        let (&[tag, len], rest) = der.split_first_chunk::<2>()?;
        let (body, rest) = rest.split_at_checked(len as usize)?;
        let digits = match body {
            [0, next, ..] if *next < 0x80 => return None, // a zero nothing needs
            [0, digits @ ..] if !digits.is_empty() => digits,
            [first, ..] if *first < 0x80 => body,
            _ => return None,
        };
        let mut out = [0; 32];
        let at = out.len().checked_sub(digits.len())?;
        out[at..].copy_from_slice(digits);
        (tag == 2).then_some((out, rest))
    }
    let (&[tag, len], body) = der.split_first_chunk::<2>()?;
    if tag != 0x30 || len as usize != body.len() {
        return None;
    }
    let (r, rest) = integer(body)?;
    let (s, rest) = integer(rest)?;
    rest.is_empty().then_some((r, s))
}

fn p256_write(r: &[u8; 32], s: &[u8; 32]) -> Vec<u8> {
    let mut out = vec![0x30, 0];
    for n in [r, s] {
        let digits = &n[n.iter().position(|b| *b != 0).unwrap_or(31)..];
        let pad = usize::from(digits[0] >= 0x80);
        out.extend_from_slice(&[2, (digits.len() + pad) as u8, 0][..2 + pad]);
        out.extend_from_slice(digits);
    }
    out[1] = (out.len() - 2) as u8;
    out
}

fn p256_is_high(s: &[u8; 32]) -> bool {
    *s > P256_HALF_ORDER
}

/// The order less `s`, for an `s` below it.
fn p256_negate(s: &[u8; 32]) -> [u8; 32] {
    let (mut out, mut borrow) = ([0; 32], 0);
    for i in (0..32).rev() {
        let d = i16::from(P256_ORDER[i]) - i16::from(s[i]) - borrow;
        out[i] = d.rem_euclid(256) as u8;
        borrow = i16::from(d < 0);
    }
    out
}

fn ed25519_sign(key: &SigningKey, msg: &[u8]) -> Vec<u8> {
    use ed25519_dalek::Signer;
    #[allow(clippy::disallowed_methods)] // the one place
    key.sign(msg).to_bytes().to_vec()
}

/// Strict: `S` below the group's order, `R` and the key not of small order, `R` canonically encoded, no cofactor.
fn ed25519_verify(key: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    let (Ok(key), Ok(sig)) = (<&[u8; ED25519_KEY]>::try_from(key), <&[u8; ED25519_SIG]>::try_from(sig)) else { return false };
    let Ok(key) = VerifyingKey::from_bytes(key) else { return false };
    #[allow(clippy::disallowed_methods)] // the one place
    key.verify_strict(msg, &ed25519_dalek::Signature::from_bytes(sig)).is_ok()
}

fn write_hex(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    bytes.iter().try_for_each(|b| write!(f, "{b:02x}"))
}

/// **Tests only:** signatures the functions above will not make, for the tests that they are refused.
#[cfg(any(test, feature = "test-support"))]
pub mod forge {
    use super::{Context, KeyId, SecretKey, Signature, Suite, HINT};
    use std::borrow::Cow;

    /// Every field of the signed bytes and of the carried header, free to be wrong.
    #[derive(Debug, Clone)]
    pub struct Forged<'a> {
        /// The suite byte inside the signed bytes.
        pub suite: u8,
        /// The domain name, any string of at most 255 bytes.
        pub domain: &'a str,
        /// The scope kind byte.
        pub scope_kind: u8,
        /// The scope id.
        pub scope_id: [u8; 32],
        /// The key id inside the signed bytes; `None` for the signing key's own.
        pub key_id: Option<[u8; 32]>,
        /// The payload.
        pub payload: &'a [u8],
    }

    impl Forged<'_> {
        /// The bytes that are signed.
        pub fn signed_bytes(&self, key: &SecretKey) -> Vec<u8> {
            let id = self.key_id.map_or(key.public.id, KeyId);
            Context { suite: self.suite, domain: Cow::Borrowed(self.domain), scope_kind: self.scope_kind, scope_id: self.scope_id }
                .signed_bytes(&id, self.payload)
        }

        /// Sign them, and carry the result under the key's own suite and hint.
        pub fn sign(&self, key: &SecretKey) -> Signature {
            let bytes = raw(key, &self.signed_bytes(key));
            carry(key.public.suite, key.public.id.hint(), &bytes)
        }
    }

    /// The suite's raw signature over exactly `msg`, with no envelope.
    pub fn raw(key: &SecretKey, msg: &[u8]) -> Vec<u8> {
        key.sign_raw(msg).expect("the backend signs")
    }

    /// Carry any bytes as a signature.
    pub fn carry(suite: Suite, hint: [u8; HINT], bytes: &[u8]) -> Signature {
        Signature { suite, hint, bytes: bytes.to_vec() }
    }
}

#[cfg(test)]
mod envelope_tests;
