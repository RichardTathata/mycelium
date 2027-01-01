//! **Issuer binding** (Boundary H plan item P1) — [`docs/design/knowledge-issuer-binding.md`](../../../docs/design/knowledge-issuer-binding.md).
//!
//! # The gap this closes
//!
//! An [`IssuerId`] was an opaque string, and a record was checked with whatever key its
//! caller passed. Nothing tied an issuer to anyone, so one admitted member could be as many issuers as it
//! cared to name, and every count the resolver makes (support, independence, challenge) could be
//! inflated from inside a single member.
//!
//! # Two admissible verification paths, and nothing else
//!
//! - **Member path.** The issuer is [`IssuerId::for_node`]: `node:{node_id}`. The key comes from the
//!   *reader's* view of that node's identity — every key it has retained for the node — never from
//!   the record or its presenter.
//! - **Configured-external path.** The issuer is one the reader has listed in
//!   [`TrustedExternalIssuers`] with its key or keys: an operator, an auditor, an outside observer.
//!   Trusted by configuration, never by default, and never inside the member namespace.
//!
//! What is signed says which path it is for: a member's record is signed for its fleet and counts in no other, an outside
//! issuer's for no fleet, so one signature of it reads everywhere. The reader takes that from the issuer's name.
//!
//! Anything else is [`Authenticity::Unverifiable`], with a reason. It is never a silent drop and
//! never a pass.
//!
//! # Authentic is not the same as current
//!
//! A signature made under a key that the issuer has since validly revoked still says *who wrote
//! this, then* — attribution outlives authority (threat model posture rule 5). It no longer says the
//! issuer stands behind it *now*. So a match under a revoked key is [`Authenticity::Revoked`], not
//! [`Authenticity::Current`] and not a failure: historical attribution holds, present eligibility
//! does not. Deciding present eligibility is the resolver's job (plan item K1b); this module reports
//! the distinction so that decision is possible.
//!
//! # What this does not do
//!
//! It does not decide whether a record is *true*, whether its issuer was *entitled* to say it, or
//! whether the reader should *count* it. It answers one question: *who, verifiably, signed these
//! bytes, and does this reader still trust that key?*

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::node_id::NodeId;
use mycelium_core::sig;

use super::{IssuerId, KnowledgeRecord};

/// The prefix that marks an issuer as an admitted member. Reserved: an external issuer can never
/// be configured under it, so the two paths cannot be confused.
pub const MEMBER_ISSUER_PREFIX: &str = "node:";

impl IssuerId {
    /// The canonical issuer for an admitted member: `node:{node_id}`.
    ///
    /// One issuer per member (plan item P1). A member may keep many streams under it, but it cannot
    /// be several issuers on the member path, because the key that verifies this issuer is the
    /// member's own identity key and nothing else.
    pub fn for_node(node: &NodeId) -> Self {
        Self(std::sync::Arc::from(format!("{MEMBER_ISSUER_PREFIX}{node}").as_str()))
    }

    /// If this issuer is on the member path, which member.
    ///
    /// `None` both for an issuer outside the member namespace and for one inside it that does not
    /// parse as a node id — see [`IssuerId::claims_member_namespace`] to tell those apart.
    pub fn member_node(&self) -> Option<NodeId> {
        self.as_str().strip_prefix(MEMBER_ISSUER_PREFIX)?.parse().ok()
    }

    /// Does this issuer claim the reserved member namespace, parseable or not?
    pub fn claims_member_namespace(&self) -> bool {
        self.as_str().starts_with(MEMBER_ISSUER_PREFIX)
    }
}

/// Which of the two admissible paths verified a record.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IssuerPath {
    /// An admitted member, verified against the reader's view of its identity keys.
    Member(NodeId),
    /// An issuer the reader configured, verified against the configured keys.
    External,
}

/// Why a record could not be attributed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnverifiableReason {
    /// A member issuer this reader holds no identity keys for — not yet learned, or never admitted.
    UnknownMember(NodeId),
    /// The issuer claims the member namespace but does not name a parseable node.
    MalformedMemberIssuer,
    /// An issuer outside the member namespace that this reader has not configured.
    UntrustedExternal,
    /// The issuer is known, but the signature verifies under none of its keys — or it was made for another fleet.
    BadSignature,
    /// This reader has no `[tls]` identity, so it is in no fleet, and a record signed for one says nothing to it.
    NoFleet,
    /// It was signed with a key that ended at `until_ms`: the member replaced it, or its certificate ended. And it is dated after that, or is a kind of statement that key can no longer
    /// make at all.
    AfterKeyEnded {
        /// When the key ended.
        until_ms: u64,
    },
}

/// What a reader can say about who signed a record. **Three outcomes, and the middle one is the
/// point.**
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Authenticity {
    /// Signed under a key this reader currently trusts for the issuer.
    Current {
        /// Which path verified it.
        path: IssuerPath,
        /// The key that verified it.
        key: [u8; 32],
    },
    /// Signed under a key the issuer held and has since **validly revoked**. The record is
    /// authentic as history — this issuer wrote it — but carries no present authority.
    Revoked {
        /// Which path verified it.
        path: IssuerPath,
        /// The revoked key that verified it.
        key: [u8; 32],
    },
    /// Signed under a key that **ended** at `until_ms`: the member replaced it, or its certificate ended. It is the member's word if it was given by then, and somebody who
    /// kept a copy of the key could have given it since. So it is no word on how things are now, as a stream's head is.
    Retired {
        /// Which path verified it.
        path: IssuerPath,
        /// The key that verified it.
        key: [u8; 32],
        /// When it ended.
        until_ms: u64,
    },
    /// Not attributable. Never a silent drop: the reason says why.
    Unverifiable(UnverifiableReason),
}

impl Authenticity {
    /// Signed under a currently trusted key.
    pub fn is_current(&self) -> bool {
        matches!(self, Authenticity::Current { .. })
    }

    /// Authentic as history: signed by this issuer, whether or not the key is still trusted.
    pub fn is_attributable(&self) -> bool {
        matches!(self, Authenticity::Current { .. } | Authenticity::Revoked { .. } | Authenticity::Retired { .. })
    }
}

/// One member's keys, as a reader currently holds them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberKeys {
    /// Every key the reader has retained for the member — current and historical. Retained keys
    /// are what let a signature made before a routine rotation still verify (threat model §6:
    /// *rotation is not revocation*).
    pub retained: Vec<[u8; 32]>,
    /// The subset of those the reader has seen **validly** revoked.
    pub revoked: HashSet<[u8; 32]>,
    /// The subset that has ended, each with the time (ms): the member replaced it, or its certificate ended. A record it signed up to then stands. It
    /// says nothing new after that, and nothing about how things are now.
    pub retired: HashMap<[u8; 32], u64>,
}

/// Where a reader's view of member identity keys comes from.
///
/// A live node supplies one with `GossipAgent::knowledge_member_keys` (the `compliance` feature,
/// because revocations live there) — a snapshot map, which implements this trait. Tests use a fixed
/// map the same way.
pub trait MemberKeySource {
    /// The reader's current view of `node`'s keys. Empty `retained` means *this reader does not
    /// know this member*, which verification reports as [`UnverifiableReason::UnknownMember`].
    fn member_keys(&self, node: &NodeId) -> MemberKeys;
}

impl MemberKeySource for HashMap<NodeId, MemberKeys> {
    fn member_keys(&self, node: &NodeId) -> MemberKeys {
        self.get(node).cloned().unwrap_or_default()
    }
}

/// Why a node refused to sign a knowledge record or a head.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignAsMemberError {
    /// The node has no `tls` identity to sign with.
    NoIdentity,
    /// The record's issuer is not this node's member issuer. A node signs **only as itself**: its
    /// signing API never produces a signature for any other issuer.
    NotThisMember {
        /// The issuer the record names.
        issuer: IssuerId,
    },
    /// The head points at another issuer's record, so no reader would take it.
    MismatchedRecord,
    /// The head does not continue the one this node signed last on the stream, at `held`: it is no later, or its `prev` is another
    /// head's. Signed, the two would be a fork of the node's own making.
    NotContinued {
        /// The sequence number of the head this node signed last.
        held: u64,
    },
    /// What this node signed last could not be read from its disk, or the head could not be written there, so it is not signed.
    NotKept(String),
}

impl std::fmt::Display for SignAsMemberError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoIdentity => write!(f, "this node has no tls identity to sign with"),
            Self::NotThisMember { issuer } => {
                write!(f, "this node signs knowledge records only as itself, not as {issuer}")
            }
            Self::MismatchedRecord => write!(f, "the head points at another issuer's record"),
            Self::NotContinued { held } => {
                write!(f, "the head does not continue the one this node signed last on the stream, which is number {held}")
            }
            Self::NotKept(e) => write!(f, "the node's own heads could not be kept, so this one is not signed: {e}"),
        }
    }
}

impl std::error::Error for SignAsMemberError {}

/// Why an external issuer could not be configured.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternalIssuerError {
    /// The name is inside the reserved member namespace. An operator cannot configure a key for
    /// `node:…`, because that would let configuration stand in for a member's own identity.
    MemberNamespace,
}

impl std::fmt::Display for ExternalIssuerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MemberNamespace => write!(
                f,
                "an external issuer cannot be configured under the reserved member namespace \
                 `{MEMBER_ISSUER_PREFIX}`"
            ),
        }
    }
}

impl std::error::Error for ExternalIssuerError {}

/// The issuers a reader trusts **by configuration** — operators, auditors, outside observers.
///
/// Empty by default: nothing outside the member path is trusted until a reader says so.
#[derive(Clone, Debug, Default)]
pub struct TrustedExternalIssuers {
    keys: BTreeMap<IssuerId, Vec<[u8; 32]>>,
    /// Client principals' current keys (identity-and-lifecycle I1), each with its certificate's issuance: fed by the
    /// node's client-certificate fold, one key per principal, replaced only by a newer issuance. Not configuration,
    /// and never an issuer's key: [`verify_signed_by`] does not read them, so a client key verifies no mandate,
    /// checkpoint, cohort declaration, head, record or removal — only a grant holder's possession proof
    /// ([`Self::verify_client`], read by `GrantVerifier::check`).
    clients: BTreeMap<IssuerId, (u64, [u8; 32])>,
}

impl TrustedExternalIssuers {
    /// No external issuers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Trust `key` for `issuer`. An issuer may have several keys. Refuses the member namespace.
    pub fn trust(&mut self, issuer: IssuerId, key: [u8; 32]) -> Result<(), ExternalIssuerError> {
        if issuer.claims_member_namespace() {
            return Err(ExternalIssuerError::MemberNamespace);
        }
        let keys = self.keys.entry(issuer).or_default();
        if !keys.contains(&key) {
            keys.push(key);
        }
        Ok(())
    }

    /// Stop trusting `issuer` altogether. For an external issuer, configuration *is* its trust, so
    /// withdrawing it is removal rather than revocation.
    pub fn untrust(&mut self, issuer: &IssuerId) {
        self.keys.remove(issuer);
    }

    fn keys_for(&self, issuer: &IssuerId) -> Option<&[[u8; 32]]> {
        self.keys.get(issuer).map(Vec::as_slice)
    }

    /// Record `key` as `issuer`'s **current client key** (identity-and-lifecycle I1), from a certificate issued at
    /// `issued`: it replaces the one held only if it is newer by the fold's own order (issuance, then key), so feeds
    /// that interleave can never write a superseded key back. Returns whether it was recorded. Refuses the member
    /// namespace.
    pub fn set_client_key(&mut self, issuer: IssuerId, issued: u64, key: [u8; 32]) -> Result<bool, ExternalIssuerError> {
        if issuer.claims_member_namespace() {
            return Err(ExternalIssuerError::MemberNamespace);
        }
        match self.clients.get(&issuer) {
            Some(held) if *held >= (issued, key) => Ok(false),
            _ => {
                self.clients.insert(issuer, (issued, key));
                Ok(true)
            }
        }
    }

    /// Withdraw `issuer`'s client key when it is exactly `(issued, key)` (identity-and-lifecycle I2): the fold's mark
    /// for it no longer stands — its certificate fails this node's roots — so it proves possession of nothing. A newer
    /// key fed since is left in place. Returns whether one was withdrawn.
    pub fn withdraw_client_key(&mut self, issuer: &IssuerId, issued: u64, key: [u8; 32]) -> bool {
        if self.clients.get(issuer) == Some(&(issued, key)) {
            self.clients.remove(issuer);
            return true;
        }
        false
    }

    /// `issuer`'s current client key, if the fold has fed one.
    pub fn client_key(&self, issuer: &IssuerId) -> Option<[u8; 32]> {
        self.clients.get(issuer).map(|(_, k)| *k)
    }

    /// Is `proof` `holder`'s proof of possession for `fleet` (`mandate/possession` over `payload`), under its **current client
    /// key**? The one reader of client keys. A member-namespace holder never has one.
    pub fn verify_client(&self, holder: &IssuerId, fleet: sig::FleetId, payload: &[u8], proof: &sig::Signature) -> bool {
        let Some(key) = self.client_key(holder).and_then(|k| KEYS_READ.ed25519(&k)) else { return false };
        sig::verify(&sig::domain::MANDATE_POSSESSION, fleet, &[key], payload, proof).is_ok()
    }
}

/// **One set of external issuers, shared** (identity-and-lifecycle I1): the execution authority, the provider's
/// cohort budget and the membership authorities each hold one of these, and a clone is the same set — so the node's
/// client-certificate fold can feed a client principal's current key to an authority built before the client's
/// certificate was published. Converts from a [`TrustedExternalIssuers`], so an embedder that built one keeps
/// compiling. One leaf lock (lock-order row 77), held only for a verification or an update; never across `await`.
#[derive(Clone, Debug, Default)]
pub struct SharedExternalIssuers(std::sync::Arc<parking_lot::RwLock<TrustedExternalIssuers>>);

impl From<TrustedExternalIssuers> for SharedExternalIssuers {
    fn from(issuers: TrustedExternalIssuers) -> Self {
        Self(std::sync::Arc::new(parking_lot::RwLock::new(issuers)))
    }
}

impl SharedExternalIssuers {
    /// Read the set, for one verification.
    pub fn read(&self) -> parking_lot::RwLockReadGuard<'_, TrustedExternalIssuers> {
        self.0.read()
    }

    /// [`TrustedExternalIssuers::trust`], on the shared set.
    pub fn trust(&self, issuer: IssuerId, key: [u8; 32]) -> Result<(), ExternalIssuerError> {
        self.0.write().trust(issuer, key)
    }

    /// [`TrustedExternalIssuers::untrust`], on the shared set.
    pub fn untrust(&self, issuer: &IssuerId) {
        self.0.write().untrust(issuer)
    }

    /// [`TrustedExternalIssuers::set_client_key`], on the shared set: decided under the write lock, so it is
    /// monotonic whatever order concurrent feeds arrive in; a key already current takes only the read lock.
    pub fn set_client_key(&self, issuer: IssuerId, issued: u64, key: [u8; 32]) -> Result<bool, ExternalIssuerError> {
        if self.0.read().clients.get(&issuer).is_some_and(|held| *held >= (issued, key)) {
            return Ok(false);
        }
        self.0.write().set_client_key(issuer, issued, key)
    }

    /// [`TrustedExternalIssuers::withdraw_client_key`], on the shared set; the write lock only when there is one to
    /// withdraw.
    pub fn withdraw_client_key(&self, issuer: &IssuerId, issued: u64, key: [u8; 32]) -> bool {
        if self.0.read().clients.get(issuer) != Some(&(issued, key)) {
            return false;
        }
        self.0.write().withdraw_client_key(issuer, issued, key)
    }

    /// Whether `self` and `other` are one set (a clone of the same handle).
    pub fn same_set(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }

    /// The handle's identity, for a registry of handles (the node's client-key sinks, registered at the gateway's
    /// execution authority).
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub(crate) fn id(&self) -> usize {
        std::sync::Arc::as_ptr(&self.0) as usize
    }
}

/// What an issuer signs in this layer. Its domain follows from **who the issuer is** — a member's are its fleet's, an outside
/// issuer's no fleet's — and never from anything the record says.
#[derive(Clone, Copy)]
pub(crate) enum Issued {
    /// A [`KnowledgeRecord`].
    Record,
    /// A stream's [`Head`](super::store::Head).
    Head,
}

impl Issued {
    fn member(self) -> &'static sig::Domain<sig::Fleet> {
        match self {
            Issued::Record => &sig::domain::KNOWLEDGE_MEMBER_RECORD,
            Issued::Head => &sig::domain::KNOWLEDGE_MEMBER_HEAD,
        }
    }

    fn external(self) -> &'static sig::Domain<sig::Unscoped> {
        match self {
            Issued::Record => &sig::domain::KNOWLEDGE_EXTERNAL_RECORD,
            Issued::Head => &sig::domain::KNOWLEDGE_EXTERNAL_HEAD,
        }
    }

    /// `payload` signed as `issuer`'s. `fleet` is the member's fleet, and an outside issuer's signature does not use it.
    pub(crate) fn sign(self, issuer: &IssuerId, payload: &[u8], key: &sig::SecretKey, fleet: Option<sig::FleetId>) -> Result<sig::Signature, SignIssuedError> {
        if issuer.claims_member_namespace() {
            return sig::sign(self.member(), fleet.ok_or(SignIssuedError::NoFleet)?, key, payload).map_err(SignIssuedError::Sign);
        }
        sig::sign(self.external(), (), key, payload).map_err(SignIssuedError::Sign)
    }

    /// Whether, and under which key, `issuer` signed `payload`: a member's in the reader's own `fleet`, an outside issuer's in
    /// none, so a reader of no fleet reads that one too.
    pub(crate) fn verify(
        self,
        issuer: &IssuerId,
        payload: &[u8],
        signature: &sig::Signature,
        fleet: Option<sig::FleetId>,
        members: &impl MemberKeySource,
        external: &TrustedExternalIssuers,
    ) -> Authenticity {
        if issuer.member_node().is_some() && fleet.is_none() {
            return Authenticity::Unverifiable(UnverifiableReason::NoFleet);
        }
        attribute(
            issuer,
            members,
            external,
            |keys| key_that_signed(self.member(), fleet?, keys, payload, signature),
            |keys| key_that_signed(self.external(), (), keys, payload, signature),
        )
    }
}

/// Why a record or a head was not signed as its issuer's.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIssuedError {
    /// The issuer is a member, and no fleet was given: a member's records are its fleet's.
    NoFleet,
    /// The key could not sign it.
    Sign(sig::SignError),
}

impl std::fmt::Display for SignIssuedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFleet => write!(f, "a member's record is signed for its fleet, and no fleet's id was given"),
            Self::Sign(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SignIssuedError {}

/// **Who, verifiably, signed this record — and does this reader still trust that key?**
///
/// Takes the key from the reader's own view (`members`, `external`), never from the record or from whoever presents it. `fleet`
/// is the reader's own (`GossipAgent::fleet_id`): a member's record made in another fleet is not attributed. An outside
/// issuer's record names no fleet and reads the same everywhere. See the module docs for the two paths and the outcomes.
///
/// **Under a key the member replaced**, a record dated up to the replacement is [`Authenticity::Current`], and a later one
/// [`UnverifiableReason::AfterKeyEnded`]. The date is its signer's word: whoever kept a copy of the key can write an earlier one, and
/// nothing in the record tells. A member that fears a copy calls the key stolen, and then nothing it signed counts.
pub fn verify_issuer(
    record: &KnowledgeRecord,
    signature: &sig::Signature,
    fleet: Option<sig::FleetId>,
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
) -> Authenticity {
    match Issued::Record.verify(record.issuer(), &record.canonical_bytes(), signature, fleet, members, external) {
        Authenticity::Retired { path, key, until_ms } if record.at_ms() <= until_ms => Authenticity::Current { path, key },
        Authenticity::Retired { until_ms, .. } => Authenticity::Unverifiable(UnverifiableReason::AfterKeyEnded { until_ms }),
        other => other,
    }
}

/// **The same two paths, for bytes signed without the envelope**: a member's removal, a capability policy, a holder's
/// possession proof. They carry their own domain-separation tag.
///
/// The caller supplies the canonical bytes; the key always comes from the reader's view. A key the member replaced counts as any other it
/// holds: these records say when they were made in ways of their own, or are read with a view that leaves such keys out.
pub fn verify_signed_by(
    issuer: &IssuerId,
    canonical_bytes: &[u8],
    signature: &[u8],
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
) -> Authenticity {
    let verifies = |key: &[u8; 32]| mycelium_core::tls::verify_bytes(key, canonical_bytes, signature);

    if issuer.claims_member_namespace() {
        let Some(node) = issuer.member_node() else {
            return Authenticity::Unverifiable(UnverifiableReason::MalformedMemberIssuer);
        };
        let keys = members.member_keys(&node);
        if keys.retained.is_empty() {
            return Authenticity::Unverifiable(UnverifiableReason::UnknownMember(node));
        }
        // A key both current and revoked cannot happen; prefer reporting a current match if the
        // retained list somehow holds duplicates.
        let mut revoked_match = None;
        for key in &keys.retained {
            if verifies(key) {
                if keys.revoked.contains(key) {
                    revoked_match = Some(*key);
                } else {
                    return Authenticity::Current { path: IssuerPath::Member(node), key: *key };
                }
            }
        }
        return match revoked_match {
            Some(key) => Authenticity::Revoked { path: IssuerPath::Member(node), key },
            None => Authenticity::Unverifiable(UnverifiableReason::BadSignature),
        };
    }

    // Configured keys only: a client key is never an issuer's (it verifies a possession proof, nothing else).
    let Some(configured) = external.keys_for(issuer) else {
        return Authenticity::Unverifiable(UnverifiableReason::UntrustedExternal);
    };
    for key in configured {
        if verifies(key) {
            return Authenticity::Current { path: IssuerPath::External, key: *key };
        }
    }
    Authenticity::Unverifiable(UnverifiableReason::BadSignature)
}

/// The keys read from raw bytes, each once: reading one costs about as much as verifying with it. It holds no trust; which
/// keys count for an issuer is asked at every call.
static KEYS_READ: std::sync::LazyLock<sig::KeyCache> = std::sync::LazyLock::new(sig::KeyCache::default);

/// **The same two paths, for a record signed in the signing envelope**: `domain`'s, in `fleet`. An authority outside the fleet
/// signs for the fleet its record is read in, too.
///
/// A record of these kinds says how things are **now**, so one under a key the member replaced is [`Authenticity::Retired`] and does not
/// count. The key comes from the reader's view, as in [`verify_signed_by`]; a key of the issuer's that it has revoked is answered
/// [`Authenticity::Revoked`].
pub fn verify_record_by(
    issuer: &IssuerId,
    domain: &sig::Domain<sig::Fleet>,
    fleet: sig::FleetId,
    payload: &[u8],
    signature: &sig::Signature,
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
) -> Authenticity {
    let by = |keys: &[[u8; 32]]| key_that_signed(domain, fleet, keys, payload, signature);
    attribute(issuer, members, external, by, by)
}

/// Has `issuer` called `key` stolen, as this reader knows it? For an outside issuer: has the reader taken the key out of its
/// configuration. A key the reader does not know is not ended: it says nothing yet.
pub(crate) fn key_is_ended(issuer: &IssuerId, key: &[u8; 32], members: &impl MemberKeySource, external: &TrustedExternalIssuers) -> bool {
    match issuer.member_node() {
        Some(node) => members.member_keys(&node).revoked.contains(key),
        None => external.keys_for(issuer).is_some_and(|keys| !keys.contains(key)),
    }
}

/// Which of `raw` made `signature` over `payload` as a record of `domain`.
fn key_that_signed<S: sig::Scope>(domain: &sig::Domain<S>, scope: S::Id, raw: &[[u8; 32]], payload: &[u8], signature: &sig::Signature) -> Option<[u8; 32]> {
    let keys: Vec<sig::PublicKey> = raw.iter().filter_map(|k| KEYS_READ.ed25519(k)).collect();
    sig::verify(domain, scope, &keys, payload, signature).ok().and_then(|k| k.as_bytes().try_into().ok())
}

/// The two paths: `issuer`'s keys from the reader's view, and which of them signed, asked of `as_member` or `as_external`.
fn attribute(
    issuer: &IssuerId,
    members: &impl MemberKeySource,
    external: &TrustedExternalIssuers,
    as_member: impl Fn(&[[u8; 32]]) -> Option<[u8; 32]>,
    as_external: impl Fn(&[[u8; 32]]) -> Option<[u8; 32]>,
) -> Authenticity {
    if issuer.claims_member_namespace() {
        let Some(node) = issuer.member_node() else {
            return Authenticity::Unverifiable(UnverifiableReason::MalformedMemberIssuer);
        };
        let keys = members.member_keys(&node);
        if keys.retained.is_empty() {
            return Authenticity::Unverifiable(UnverifiableReason::UnknownMember(node));
        }
        let (revoked, current): (Vec<_>, Vec<_>) = keys.retained.iter().copied().partition(|k| keys.revoked.contains(k));
        // A record under a current key, as a rule: the revoked ones are tried only once none of those made it.
        return match as_member(&current) {
            Some(key) => match keys.retired.get(&key) {
                Some(&until_ms) => Authenticity::Retired { path: IssuerPath::Member(node), key, until_ms },
                None => Authenticity::Current { path: IssuerPath::Member(node), key },
            },
            None => match (!revoked.is_empty()).then(|| as_member(&revoked)).flatten() {
                Some(key) => Authenticity::Revoked { path: IssuerPath::Member(node), key },
                None => Authenticity::Unverifiable(UnverifiableReason::BadSignature),
            },
        };
    }
    // Configured keys only, as above.
    let Some(configured) = external.keys_for(issuer) else {
        return Authenticity::Unverifiable(UnverifiableReason::UntrustedExternal);
    };
    match as_external(configured) {
        Some(key) => Authenticity::Current { path: IssuerPath::External, key },
        None => Authenticity::Unverifiable(UnverifiableReason::BadSignature),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::RecordKind;
    use crate::mandate::test_sign::FLEET;
    use ed25519_dalek::SigningKey;

    fn keypair(seed: u8) -> (SigningKey, [u8; 32]) {
        let sk = SigningKey::from_bytes(&[seed; 32]);
        let pk = sk.verifying_key().to_bytes();
        (sk, pk)
    }

    fn node(port: u16) -> NodeId {
        NodeId::new("127.0.0.1", port).expect("valid node id")
    }

    fn record(issuer: IssuerId) -> KnowledgeRecord {
        KnowledgeRecord::new(issuer, RecordKind::Assessment, 1_000, "release/x", b"j".to_vec(), vec![])
            .expect("well formed")
    }

    fn sign(sk: &SigningKey, r: &KnowledgeRecord) -> sig::Signature {
        Issued::Record.sign(r.issuer(), &r.canonical_bytes(), &sig::SecretKey::ed25519(sk), Some(FLEET)).unwrap()
    }

    /// `(member, retained keys, revoked keys)`.
    type MemberEntry = (NodeId, Vec<[u8; 32]>, Vec<[u8; 32]>);

    fn members(entries: Vec<MemberEntry>) -> HashMap<NodeId, MemberKeys> {
        entries
            .into_iter()
            .map(|(n, retained, revoked)| {
                (n, MemberKeys { retained, revoked: revoked.into_iter().collect(), ..Default::default() })
            })
            .collect()
    }

    #[test]
    fn a_member_issuer_round_trips_through_its_node_id() {
        let n = node(7001);
        let issuer = IssuerId::for_node(&n);
        assert_eq!(issuer.as_str(), format!("node:{n}"));
        assert_eq!(issuer.member_node(), Some(n));
        assert!(IssuerId::new("lab-a").unwrap().member_node().is_none());
    }

    /// The member path: a member's record, signed with its own identity key, verifies as current.
    #[test]
    fn a_member_signing_as_itself_verifies_as_current() {
        let (sk, pk) = keypair(1);
        let a = node(7001);
        let r = record(IssuerId::for_node(&a));
        let v = verify_issuer(&r, &sign(&sk, &r), Some(FLEET), &members(vec![(a.clone(), vec![pk], vec![])]), &TrustedExternalIssuers::new());
        assert_eq!(v, Authenticity::Current { path: IssuerPath::Member(a), key: pk });
    }

    /// **The gap P1 closes.** Member A signs a record claiming member B's issuer. The reader checks
    /// it against *B's* keys, which A does not hold, so it fails — A cannot be B.
    #[test]
    fn one_member_cannot_sign_as_another() {
        let (sk_a, pk_a) = keypair(1);
        let (_sk_b, pk_b) = keypair(2);
        let (a, b) = (node(7001), node(7002));
        let r = record(IssuerId::for_node(&b));
        let view = members(vec![(a, vec![pk_a], vec![]), (b, vec![pk_b], vec![])]);
        assert_eq!(
            verify_issuer(&r, &sign(&sk_a, &r), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Unverifiable(UnverifiableReason::BadSignature)
        );
    }

    /// **One member cannot be many issuers.** An arbitrary name on the member path must name a node
    /// the reader knows; one outside it must be configured. A member inventing `sock-puppet-7`
    /// gets neither.
    #[test]
    fn an_invented_issuer_name_is_unverifiable_not_counted() {
        let (sk, pk) = keypair(1);
        let a = node(7001);
        let view = members(vec![(a, vec![pk], vec![])]);
        let invented = record(IssuerId::new("sock-puppet-7").unwrap());
        assert_eq!(
            verify_issuer(&invented, &sign(&sk, &invented), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Unverifiable(UnverifiableReason::UntrustedExternal)
        );
        let unknown_member = record(IssuerId::for_node(&node(7999)));
        assert_eq!(
            verify_issuer(&unknown_member, &sign(&sk, &unknown_member), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Unverifiable(UnverifiableReason::UnknownMember(node(7999)))
        );
        let malformed = record(IssuerId::new("node:not-a-node").unwrap());
        assert_eq!(
            verify_issuer(&malformed, &sign(&sk, &malformed), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Unverifiable(UnverifiableReason::MalformedMemberIssuer)
        );
    }

    /// The configured-external path: an operator or auditor the reader trusts verifies; the same
    /// issuer unconfigured does not.
    #[test]
    fn a_configured_external_issuer_verifies_and_an_unconfigured_one_does_not() {
        let (sk, pk) = keypair(9);
        let auditor = IssuerId::new("auditor:acme").unwrap();
        let r = record(auditor.clone());
        let sig = sign(&sk, &r);
        let no_members = members(vec![]);

        let mut trusted = TrustedExternalIssuers::new();
        assert_eq!(
            verify_issuer(&r, &sig, Some(FLEET), &no_members, &trusted),
            Authenticity::Unverifiable(UnverifiableReason::UntrustedExternal)
        );
        trusted.trust(auditor.clone(), pk).unwrap();
        assert_eq!(
            verify_issuer(&r, &sig, Some(FLEET), &no_members, &trusted),
            Authenticity::Current { path: IssuerPath::External, key: pk }
        );
        trusted.untrust(&auditor);
        assert!(!verify_issuer(&r, &sig, Some(FLEET), &no_members, &trusted).is_attributable());
    }

    /// Configuration cannot stand in for a member's identity: the member namespace is refused.
    #[test]
    fn an_external_issuer_cannot_be_configured_in_the_member_namespace() {
        let (_sk, pk) = keypair(9);
        let mut trusted = TrustedExternalIssuers::new();
        assert_eq!(
            trusted.trust(IssuerId::for_node(&node(7001)), pk),
            Err(ExternalIssuerError::MemberNamespace)
        );
        assert_eq!(
            trusted.trust(IssuerId::new("node:anything").unwrap(), pk),
            Err(ExternalIssuerError::MemberNamespace)
        );
    }

    /// **Authentic is not current.** A record signed under a key the member has since validly
    /// revoked keeps its attribution — this member wrote it — and loses its present standing.
    #[test]
    fn a_revoked_key_keeps_attribution_and_loses_present_standing() {
        let (old_sk, old_pk) = keypair(1);
        let (_new_sk, new_pk) = keypair(2);
        let a = node(7001);
        let r = record(IssuerId::for_node(&a));
        let view = members(vec![(a.clone(), vec![new_pk, old_pk], vec![old_pk])]);

        let v = verify_issuer(&r, &sign(&old_sk, &r), Some(FLEET), &view, &TrustedExternalIssuers::new());
        assert_eq!(v, Authenticity::Revoked { path: IssuerPath::Member(a), key: old_pk });
        assert!(v.is_attributable(), "history: this member wrote it");
        assert!(!v.is_current(), "present: it carries no authority now");
    }

    /// Rotation is not revocation: a signature under a retained, unrevoked older key is current.
    #[test]
    fn a_retained_rotated_key_still_verifies_as_current() {
        let (old_sk, old_pk) = keypair(1);
        let (_new_sk, new_pk) = keypair(2);
        let a = node(7001);
        let r = record(IssuerId::for_node(&a));
        let view = members(vec![(a.clone(), vec![new_pk, old_pk], vec![])]);
        assert_eq!(
            verify_issuer(&r, &sign(&old_sk, &r), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Current { path: IssuerPath::Member(a), key: old_pk }
        );
    }

    /// A tampered record fails under the right key — the signature covers the canonical bytes.
    #[test]
    fn a_signature_over_different_content_does_not_verify() {
        let (sk, pk) = keypair(1);
        let a = node(7001);
        let signed = record(IssuerId::for_node(&a));
        let other = KnowledgeRecord::new(
            IssuerId::for_node(&a),
            RecordKind::Assessment,
            2_000,
            "release/x",
            b"j".to_vec(),
            vec![],
        )
        .unwrap();
        let view = members(vec![(a, vec![pk], vec![])]);
        assert_eq!(
            verify_issuer(&other, &sign(&sk, &signed), Some(FLEET), &view, &TrustedExternalIssuers::new()),
            Authenticity::Unverifiable(UnverifiableReason::BadSignature)
        );
    }

    const ELSEWHERE: sig::FleetId = match sig::FleetId::from_bytes([2; 32]) {
        Some(fleet) => fleet,
        None => panic!("not zero"),
    };

    /// **A member's record counts in its own fleet only.** One node name and one key in two fleets: what is signed in the one says
    /// nothing in the other. A reader of no fleet says that of itself, and not that the record is bad.
    #[test]
    fn a_members_record_does_not_count_in_another_fleet() {
        let (sk, pk) = keypair(1);
        let a = node(7001);
        let r = record(IssuerId::for_node(&a));
        let (made_here, view, none) = (sign(&sk, &r), members(vec![(a.clone(), vec![pk], vec![])]), TrustedExternalIssuers::new());
        let read = |fleet| verify_issuer(&r, &made_here, fleet, &view, &none);
        assert_eq!(read(Some(FLEET)), Authenticity::Current { path: IssuerPath::Member(a), key: pk });
        assert_eq!(read(Some(ELSEWHERE)), Authenticity::Unverifiable(UnverifiableReason::BadSignature));
        assert_eq!(read(None), Authenticity::Unverifiable(UnverifiableReason::NoFleet));
        assert_eq!(
            Issued::Record.sign(r.issuer(), &r.canonical_bytes(), &sig::SecretKey::ed25519(&sk), None),
            Err(SignIssuedError::NoFleet)
        );
    }

    /// An outside issuer is of no fleet: it signs once, and a reader in any fleet, or in none, reads it.
    #[test]
    fn an_outside_issuers_record_reads_the_same_in_every_fleet() {
        let (sk, pk) = keypair(9);
        let auditor = IssuerId::new("auditor:acme").unwrap();
        let r = record(auditor.clone());
        let mut trusted = TrustedExternalIssuers::new();
        trusted.trust(auditor, pk).unwrap();
        let signature = Issued::Record.sign(r.issuer(), &r.canonical_bytes(), &sig::SecretKey::ed25519(&sk), None).unwrap();
        for fleet in [Some(FLEET), Some(ELSEWHERE), None] {
            assert!(verify_issuer(&r, &signature, fleet, &members(vec![]), &trusted).is_current(), "{fleet:?}");
        }
    }

    /// **The issuer's name says which form its signature has, and nothing else does.** One key is a member's and an outside
    /// issuer's here, and each signs a record of its own in the other's form. A record's signature is no head's either.
    #[test]
    fn the_form_of_a_signature_follows_from_the_issuer() {
        let (sk, pk) = keypair(1);
        let key = sig::SecretKey::ed25519(&sk);
        let (a, auditor) = (node(7001), IssuerId::new("auditor:acme").unwrap());
        let view = members(vec![(a.clone(), vec![pk], vec![])]);
        let mut trusted = TrustedExternalIssuers::new();
        trusted.trust(auditor.clone(), pk).unwrap();
        let bad = Authenticity::Unverifiable(UnverifiableReason::BadSignature);

        let as_member = record(IssuerId::for_node(&a));
        let in_no_fleet = sig::sign(&sig::domain::KNOWLEDGE_EXTERNAL_RECORD, (), &key, &as_member.canonical_bytes()).unwrap();
        assert_eq!(verify_issuer(&as_member, &in_no_fleet, Some(FLEET), &view, &trusted), bad);

        let as_auditor = record(auditor);
        let in_a_fleet = sig::sign(&sig::domain::KNOWLEDGE_MEMBER_RECORD, FLEET, &key, &as_auditor.canonical_bytes()).unwrap();
        assert_eq!(verify_issuer(&as_auditor, &in_a_fleet, Some(FLEET), &view, &trusted), bad);

        for r in [as_member, as_auditor] {
            let bytes = r.canonical_bytes();
            let as_a_head = Issued::Head.sign(r.issuer(), &bytes, &key, Some(FLEET)).unwrap();
            assert_eq!(verify_issuer(&r, &as_a_head, Some(FLEET), &view, &trusted), bad);
            assert!(Issued::Head.verify(r.issuer(), &bytes, &as_a_head, Some(FLEET), &view, &trusted).is_current(), "the premise");
        }
    }

    /// **What is signed is what the reference says**: the payloads of the published vectors, laid out there without this code,
    /// are the ones made here from the same records, and their signatures read through these readers.
    #[test]
    fn the_payloads_of_the_knowledge_records_are_the_vectors() {
        use crate::control::ledger::RightsHead;
        use crate::knowledge::cohort::{CohortDeclaration, CohortOffer, CohortView, SignedCohortDeclaration};
        use crate::knowledge::store::{Head, KnowledgeStore, SignedRecord};
        use crate::knowledge::heads::SignedHead;
        use serde_json::{from_value, json, Value};
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        macro_rules! vectors {
            ($file:literal) => {
                serde_json::from_str::<Value>(include_str!(concat!("../../tests/fixtures/sig-v3/", $file, ".json"))).unwrap()
            };
        }
        let (mut view, mut trusted) = (members(vec![]), TrustedExternalIssuers::new());
        let mut store = KnowledgeStore::new();
        for (file, head) in [
            (vectors!("knowledge__member-record"), false),
            (vectors!("knowledge__external-record"), false),
            (vectors!("knowledge__member-head"), true),
            (vectors!("knowledge__external-head"), true),
            (vectors!("knowledge__cohort"), false),
            (vectors!("rights__head"), true),
        ] {
            let id: String = file["scope_id_hex"].as_str().unwrap().into();
            let fleet = id.parse::<sig::FleetId>().ok(); // absent for an outside issuer: thirty-two zeroes are no fleet
            let key = sig::PublicKey::from_bytes(sig::Suite::Ed25519, &base64::Engine::decode(&base64::engine::general_purpose::STANDARD, file["public_key"].as_str().unwrap()).unwrap()).unwrap();
            let raw: [u8; 32] = key.as_bytes().try_into().unwrap();
            view.insert("10.0.0.1:7946".parse().unwrap(), MemberKeys { retained: vec![raw], ..Default::default() });
            for outside in ["auditor:acme", "operator:acme"] {
                trusted.trust(IssuerId::new(outside).unwrap(), raw).unwrap();
            }
            for v in file["vectors"].as_array().unwrap() {
                let (states, signature) = (v["states"].clone(), v["signature"].clone());
                let domain = file["domain"].as_str().unwrap();
                let (payload, reads) = match domain {
                    "knowledge/cohort" => {
                        let d: CohortDeclaration = from_value(states.clone()).unwrap();
                        let signed: SignedCohortDeclaration = from_value(json!({ "declaration": states, "signature": signature })).unwrap();
                        let offer = CohortView::trusting([d.operator.clone()]).offer(&signed, fleet, &view, &trusted);
                        (d.canonical_bytes(), offer == CohortOffer::Accepted)
                    }
                    "rights/head" => {
                        let h: RightsHead = from_value(states).unwrap();
                        let published = crate::control::ledger::PublishedRightsHead {
                            signature: from_value::<sig::Signature>(signature).unwrap().to_bytes(),
                            head: h.clone(),
                        };
                        (h.canonical_bytes(), published.verify(&h.holder, fleet.unwrap(), std::slice::from_ref(&key)).is_ok())
                    }
                    _ if head => {
                        let signed: SignedHead = from_value(json!({ "head": states, "signature": signature })).unwrap();
                        let _: &Head = &signed.head;
                        (signed.head.canonical_bytes(), signed.authenticity(fleet, &view, &trusted).is_current())
                    }
                    _ => {
                        let signed: SignedRecord = from_value(json!({ "record": states, "signature": signature })).unwrap();
                        (signed.record.canonical_bytes(), store.put_signed(signed, fleet, &view, &trusted).is_ok())
                    }
                };
                assert_eq!(hex(&payload), v["payload_hex"].as_str().unwrap(), "{domain}");
                assert!(reads, "{domain}: the published signature is not read");
            }
        }
        assert_eq!(store.len(), 4);
    }

    /// **A record under a key its member replaced counts up to the replacement and no further.** Somebody who has left can still sign with
    /// a copy, and dates it as he likes; the later date is refused by name. What is said of the present, a head, needs the present key.
    #[test]
    fn a_replaced_keys_record_counts_up_to_the_replacement() {
        let ((old_sk, old_pk), (_, new_pk)) = (keypair(1), keypair(2));
        let a = node(7001);
        let member = IssuerId::for_node(&a);
        let mut view = members(vec![(a.clone(), vec![new_pk, old_pk], vec![])]);
        view.get_mut(&a).unwrap().retired.insert(old_pk, 5_000);
        let none = TrustedExternalIssuers::new();
        let at = |at_ms| {
            let r = KnowledgeRecord::new(member.clone(), RecordKind::Assessment, at_ms, "release/x", b"j".to_vec(), vec![]).unwrap();
            verify_issuer(&r, &sign(&old_sk, &r), Some(FLEET), &view, &none)
        };
        let counts = Authenticity::Current { path: IssuerPath::Member(a.clone()), key: old_pk };
        assert_eq!([at(1), at(5_000)], [counts.clone(), counts]);
        assert_eq!(at(5_001), Authenticity::Unverifiable(UnverifiableReason::AfterKeyEnded { until_ms: 5_000 }));
        let bytes = b"how things stand";
        let now = Issued::Head.sign(&member, bytes, &sig::SecretKey::ed25519(&old_sk), Some(FLEET)).unwrap();
        let read = Issued::Head.verify(&member, bytes, &now, Some(FLEET), &view, &none);
        assert_eq!(read, Authenticity::Retired { path: IssuerPath::Member(a), key: old_pk, until_ms: 5_000 });
        assert!(!read.is_current() && read.is_attributable());
    }
}
