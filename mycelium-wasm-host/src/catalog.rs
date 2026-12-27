//! M15 — **the selection step**: resolve a requirement against a catalog of *installable*
//! artifacts and pick which to pull, rather than pulling by hard-coded name (the OBR-resolver
//! role OSGi has and the live `resolve` does not — it matches against the *running* set).
//!
//! ## One hop, not a constraint solver (design contract)
//!
//! This resolves only **install-time artifact selection**: which artifact's *declared-provide*
//! satisfies a requirement. It deliberately does **not** compute a transitive install closure —
//! *service/capability* dependencies (skill A calls skill B) are **runtime-mesh-resolved** by the
//! live resolver, re-resolved on every relevant change, never frozen into a deployment set. A
//! component imports the mesh (see the WIT world), so anything that is a *call* bottoms out at the
//! mesh, not here. Going deeper would link-time-bind what the mesh already resolves at call time.
//! This is the architecture declining OSGi's NP-hard part because the mesh dissolved it.
//!
//! The match itself is the **same `CapFilter::matches`** the live resolver uses — pointed at the
//! `Capability` an artifact *would* provide once installed, instead of a live `cap/` entry.

use std::sync::LazyLock;

use mycelium::sig::{self, domain, FleetId, KeyId, SecretKey, Signature, Suite};
use mycelium::{CapFilter, Capability, KvHandle, PairKey};

use crate::artifact::{ArtifactId, ArtifactKind};

/// KV prefix owned by the cluster-wide installable catalog: `installable/{ns}/{name}/{artifact-hex}`.
/// Entries are gossiped like any KV value, so any node can publish an installable artifact and every
/// provisioner can build its catalog from the cluster view.
pub const INSTALLABLE_PREFIX: &str = "installable/";

/// Format version of the [`InstallableEntry`] encoding. A decoder reads this one and no other: 1 and 2 were 2.x's, signed
/// with an Ed25519 key alone, and 3.0 reads no 2.x line.
pub const ENTRY_FORMAT_VERSION: u8 = 3;

/// A signer's public key as a line carries it: a pair's, Ed25519 then ML-DSA-65.
const SIGNER_BYTES: usize = 32 + 1952;
/// A carried pair signature: suite, key hint, Ed25519, ML-DSA-65.
const SIGNATURE_BYTES: usize = 1 + 8 + 64 + 3309;

/// How long before its expiry a line is **due for renewal**, at most: a node warns about it, `mycelium-artifact list` and `verify`
/// say so, and publishing the same description again signs it anew. For a line good for less than sixty days it is half that time.
pub const RENEWAL_WINDOW_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// How long a line published without `--expires-in-days` is good for.
pub const DEFAULT_LINE_DAYS: u32 = 365;

/// The keys of the signers this process trusts, read once each.
static KEYS: LazyLock<sig::KeyCache> = LazyLock::new(sig::KeyCache::default);

/// Whether `signature` is `signer`'s over `payload` in `domain`. `id` is `signer`'s id, and the caller has checked that it
/// trusts it. The pair's ML-DSA half is looked at only where its Ed25519 half holds.
fn verified(domain: &sig::Domain<sig::Unscoped>, id: KeyId, signer: &[u8], payload: &[u8], signature: &[u8]) -> bool {
    #[cfg(test)]
    CHECKED.set(CHECKED.get() + 1);
    let Some(key) = KEYS.pair(id, signer) else { return false };
    Signature::from_bytes(signature).is_ok_and(|s| sig::verify(domain, (), std::slice::from_ref(&key), payload, &s).is_ok())
}

#[cfg(test)]
thread_local! {
    /// How many signatures this thread has checked.
    pub(crate) static CHECKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The id of the pair whose public key these bytes are, or `None` when they have not its length.
fn signer_id(signer: &[u8]) -> Option<KeyId> {
    (signer.len() == SIGNER_BYTES).then(|| KeyId::of_bytes(Suite::Pair, signer))
}

/// A key as a configuration and every message names it: `pair:<64 hex>`.
pub fn key_name(id: &KeyId) -> String {
    format!("pair:{id}")
}

/// **The fleets an acceptance is for.** A reviewer promises something about the fleets they review for, and a line is the same
/// bytes in every fleet, so the acceptance names them: without it, one fleet's review would promote the proposal wherever the
/// reviewer is listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audience(Option<Vec<FleetId>>);

impl Audience {
    /// The most fleets one acceptance names.
    pub const MAX_FLEETS: usize = 64;

    /// Every fleet that lists the reviewer. A reviewer has to ask for it.
    pub fn any_fleet() -> Self {
        Audience(None)
    }

    /// These fleets and no other: one to [`MAX_FLEETS`](Self::MAX_FLEETS), in any order, a repeated one counted once.
    pub fn fleets(fleets: impl IntoIterator<Item = FleetId>) -> Result<Self, String> {
        let mut fleets: Vec<FleetId> = fleets.into_iter().collect();
        fleets.sort_by_key(|f| *f.as_bytes());
        fleets.dedup();
        match fleets.len() {
            0 => Err("an acceptance names at least one fleet, or any fleet".into()),
            n if n > Self::MAX_FLEETS => Err(format!("an acceptance names at most {} fleets, not {n}", Self::MAX_FLEETS)),
            _ => Ok(Audience(Some(fleets))),
        }
    }

    /// The fleets named, sorted by id; `None` for any fleet.
    pub fn named(&self) -> Option<&[FleetId]> {
        self.0.as_deref()
    }

    /// Whether the acceptance is for the fleet `fleet` names. A node with no fleet (no `[tls]`) is reached by "any fleet" only.
    pub fn is_for(&self, fleet: Option<&FleetId>) -> bool {
        match &self.0 {
            None => true,
            Some(named) => fleet.is_some_and(|f| named.contains(f)),
        }
    }

    /// `[0]` for any fleet, else `[1][count][32B id]…`, the ids ascending.
    fn encode_into(&self, out: &mut Vec<u8>) {
        match &self.0 {
            None => out.push(0),
            Some(fleets) => {
                out.push(1);
                out.push(fleets.len() as u8); // at most MAX_FLEETS
                fleets.iter().for_each(|f| out.extend_from_slice(f.as_bytes()));
            }
        }
    }

    /// The inverse; any spelling [`encode_into`](Self::encode_into) does not write is refused.
    fn decode(r: &mut Reader<'_>) -> Option<Self> {
        if !r.flag()? {
            return Some(Self::any_fleet());
        }
        let n = usize::from(r.take(1)?[0]);
        let fleets = (0..n).map(|_| FleetId::from_bytes(r.array()?)).collect::<Option<Vec<_>>>()?;
        let audience = Self::fleets(fleets.iter().copied()).ok()?;
        (audience.named() == Some(&fleets)).then_some(audience)
    }
}

impl std::fmt::Display for Audience {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            None => f.write_str("any fleet"),
            Some(fleets) => {
                let ids: Vec<String> = fleets.iter().map(ToString::to_string).collect();
                write!(f, "fleet {}", ids.join(", "))
            }
        }
    }
}

/// A reviewer's acceptance of a proposed entry (plan D20): a signature over the publisher's signed content, the publisher's
/// key and the fleets it is for. A name without a signature is a claim; a signature under a key the host does not list is a
/// stranger's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acceptance {
    /// The fleets the reviewer accepts the entry for.
    pub audience:  Audience,
    /// The reviewer's public key.
    pub reviewer:  Vec<u8>,
    pub signature: Vec<u8>,
}

impl Acceptance {
    /// The id a configuration names the reviewer by. A claim until [`InstallableEntry::acceptance_standing`] has verified it.
    pub fn reviewer_id(&self) -> Option<KeyId> {
        signer_id(&self.reviewer)
    }
}

/// Where a proposal's acceptance stands on one node: which reviewers it lists and which fleet it is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AcceptanceStanding {
    /// The publisher did not propose it: it needs no acceptance.
    NotAProposal,
    /// A listed reviewer accepted it for this node's fleet.
    Accepted,
    /// A listed reviewer accepted it, **for other fleets**: here it is still a proposal (`acceptance_not_for_this_fleet`).
    NotForThisFleet,
    /// No acceptance, or none a listed reviewer made.
    NotAccepted,
}

/// Reads an encoded entry front to back.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
    /// 0 or 1, and nothing else.
    fn flag(&mut self) -> Option<bool> {
        match self.take(1)? {
            [0] => Some(false),
            [1] => Some(true),
            _ => None,
        }
    }
}

/// Publisher-declared **resource requirements** for hosting an artifact — what installing it
/// actually consumes on a node, as opposed to the *ranking hints* (`size_bytes` is transfer
/// cost). `0` = undeclared (no check). A node's provisioner refuses to self-elect for an entry
/// whose requirements exceed its headroom (`docs/design/artifact-library.md` §4.4); only the
/// publisher knows these numbers (a 4 GB quantised model can want 5 GB+ of RAM activated), so
/// they travel in the entry — **inside the provenance signature**: a requirement is an
/// install-safety claim, and a tampered one (mem lowered to 0) would make trusting nodes OOM
/// themselves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResourceRequirements {
    /// Bytes of disk the placed artifact occupies at the runtime's placement root.
    pub disk_bytes: u64,
    /// Bytes of memory hosting the artifact consumes once live (instance / activated model).
    pub mem_bytes:  u64,
}

/// One installable artifact in the catalog: the [`Capability`] it would provide once installed,
/// the [`ArtifactKind`] that selects *how* a node installs it, plus the content address
/// ([`ArtifactId`]) to pull. The declared-provide is a full `Capability` so the live resolver's
/// `CapFilter::matches` works unchanged against not-yet-installed artifacts.
// `Capability` is `PartialEq` but not `Eq`, so neither is this.
#[derive(Clone, Debug, PartialEq)]
pub struct InstallableEntry {
    /// What this artifact would advertise once installed (the resolver-matchable declared-provide).
    pub provides:          Capability,
    /// How a node installs it: instantiate (`WasmComponent`) vs place-and-probe (`Blob`).
    pub kind:              ArtifactKind,
    /// Content address of the artifact bytes to pull (hand to `WasmHost::provision`).
    pub artifact:          ArtifactId,
    /// The artifact's size in bytes, 0 = not stated. Signed: a host refuses bytes of any other size. Among a trusted
    /// publisher's lines it also ranks (the smallest first).
    pub size_bytes:        u64,
    /// Estimated install seconds, 0 = unknown. A ranking hint, and the one field **outside** the signature.
    pub est_install_secs:  u64,
    /// Publisher-declared hosting requirements (0 = undeclared). Signed — see
    /// [`ResourceRequirements`].
    pub requires:          ResourceRequirements,
    /// The line's place among its publisher's lines for this name: a later line has a higher number. Signed. Nothing compares
    /// two lines by it yet.
    pub sequence:          u64,
    /// When the line stops being good, in Unix milliseconds. Signed. From then on no node installs from it; what it installed
    /// stays. 0 = none, which only an unsigned line can have.
    pub expires_at_ms:     u64,
    /// When the publisher signed the line, by its own clock, in Unix milliseconds. Signed. With the expiry it says how long the
    /// line was made for; nothing is refused by it. 0 = not said.
    pub issued_at_ms:      u64,
    /// **Provenance**: the publisher's public key and its signature over the *entry* (domain `catalogue/entry`): what it
    /// provides, its kind, content address, size, requirements, sequence and expiry. Both empty = unsigned. The content hash
    /// gives *integrity* (the bytes are what the catalogue named); this gives *provenance* (a trusted publisher vouched for
    /// these bytes **as** this capability and kind, until then).
    pub signer:            Vec<u8>,
    pub signature:         Vec<u8>,
    /// D20: published as a *proposal* — loadable only into a shadow lane until a reviewer
    /// accepts it. Inside the publisher's signature: a proposal cannot be promoted by flipping a byte.
    pub proposed:          bool,
    /// D20: the reviewer's acceptance, if any — outside the publisher's signature, over it.
    pub acceptance:        Option<Acceptance>,
}

#[cfg(test)]
impl InstallableEntry {
    /// Signed, and good for a year unless the test said otherwise.
    pub(crate) fn signed_for_test(self, key: &PairKey) -> Self {
        let line = if self.expires_at_ms == 0 { self.valid_for_days(365) } else { self };
        line.signed_by(key).expect("a line with an expiry is signed")
    }
}

impl InstallableEntry {
    /// A catalog entry for `provides`, pulled from `artifact`. Defaults to
    /// [`ArtifactKind::WasmComponent`]; see [`with_kind`](Self::with_kind).
    pub fn new(provides: Capability, artifact: ArtifactId) -> Self {
        Self {
            provides,
            kind: ArtifactKind::WasmComponent,
            artifact,
            size_bytes: 0,
            est_install_secs: 0,
            requires: ResourceRequirements::default(),
            sequence: 0,
            expires_at_ms: 0,
            issued_at_ms: 0,
            signer: Vec::new(),
            signature: Vec::new(),
            proposed: false,
            acceptance: None,
        }
    }

    /// D20: mark the entry as a proposal (an agent-published entry that must be accepted before
    /// it loads for real). Call **before** [`signed_by`](Self::signed_by) — it is inside the
    /// signature.
    pub fn as_proposed(mut self) -> Self {
        self.proposed = true;
        self
    }

    /// Set the artifact kind (install dispatch — `docs/design/artifact-library.md` §4).
    pub fn with_kind(mut self, kind: ArtifactKind) -> Self {
        self.kind = kind;
        self
    }

    /// State the artifact's size (signed; call **before** [`signed_by`](Self::signed_by)) and the install estimate, by which
    /// [`InstallableCatalog::resolve_best`] ranks.
    pub fn with_cost(mut self, size_bytes: u64, est_install_secs: u64) -> Self {
        self.size_bytes = size_bytes;
        self.est_install_secs = est_install_secs;
        self
    }

    /// Declare hosting requirements (disk at the placement root, memory once live). Call
    /// **before** [`signed_by`](Self::signed_by) — requirements are inside the signature.
    pub fn with_requirements(mut self, disk_bytes: u64, mem_bytes: u64) -> Self {
        self.requires = ResourceRequirements { disk_bytes, mem_bytes };
        self
    }

    /// Number the line, and say when it was issued and when it stops being good. Call **before** [`signed_by`](Self::signed_by), which refuses a line
    /// with no expiry.
    pub fn with_validity(mut self, sequence: u64, issued_at_ms: u64, expires_at_ms: u64) -> Self {
        self.sequence = sequence;
        self.issued_at_ms = issued_at_ms;
        self.expires_at_ms = expires_at_ms;
        self
    }

    /// [`with_validity`](Self::with_validity) by this machine's clock: good for `days` from now, and numbered by the time, so a
    /// line made later has a higher number.
    pub fn valid_for_days(self, days: u32) -> Self {
        let now = mycelium::sim_seam::wall_now_ms();
        self.with_validity(now, now, now.saturating_add(u64::from(days) * 24 * 60 * 60 * 1000))
    }

    /// What a publisher signs: `[1B proposed][1B kind][32B artifact][8B size][8B disk][8B mem][8B sequence][8B issued][8B expiry]`, the
    /// integers little-endian, then the encoded capability to the end. The envelope adds the domain and the key.
    fn signed_payload(&self) -> Vec<u8> {
        let cap = self.provides.encode();
        let mut m = Vec::with_capacity(82 + cap.len());
        m.push(self.proposed as u8);
        m.push(self.kind.as_u8());
        m.extend_from_slice(self.artifact.as_bytes());
        for n in [self.size_bytes, self.requires.disk_bytes, self.requires.mem_bytes, self.sequence, self.issued_at_ms, self.expires_at_ms] {
            m.extend_from_slice(&n.to_le_bytes());
        }
        m.extend_from_slice(&cap);
        m
    }

    /// Sign the line as its publisher. Call it **last**: the signature covers everything but the install estimate. Refused: a
    /// line with no expiry, which no node would install.
    pub fn signed_by(mut self, publisher: &PairKey) -> Result<Self, String> {
        if self.expires_at_ms == 0 {
            return Err("a signed line says when it stops being good: call with_validity or valid_for_days before signing".into());
        }
        if self.has_nan() {
            return Err("an attribute is NaN, which equals nothing, itself included: no node reads such a line".into());
        }
        self.signature = sign(&domain::CATALOGUE_ENTRY, publisher.secret(), &self.signed_payload())?;
        self.signer = publisher.secret().public().as_bytes().to_vec();
        Ok(self)
    }

    fn has_nan(&self) -> bool {
        self.provides.attributes.values().any(|v| matches!(v, mycelium::CapValue::Float(f) if f.is_nan()))
    }

    /// Whether `other` is this line to the byte. Equality is not that: `0.0` equals `-0.0`.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self == other && self.provides.encode() == other.provides.encode()
    }

    /// Whether the line carries a publisher's key and signature. It says nothing of either being good.
    pub fn is_signed(&self) -> bool {
        self.signer.len() == SIGNER_BYTES && self.signature.len() == SIGNATURE_BYTES
    }

    /// The id a configuration names this line's signer by, `None` when unsigned. A claim until
    /// [`verify_provenance`](Self::verify_provenance) has verified it.
    pub fn signer_id(&self) -> Option<KeyId> {
        signer_id(&self.signer)
    }

    /// Verify provenance: the line is signed, by a key in `trusted`, and says what that publisher signed. An unsigned line is
    /// **not** trusted. **It does not read the expiry**: ask [`is_expired`](Self::is_expired) too.
    pub fn verify_provenance(&self, trusted: &[KeyId]) -> bool {
        self.signer_id().filter(|id| trusted.contains(id)).is_some_and(|id| {
            verified(&domain::CATALOGUE_ENTRY, id, &self.signer, &self.signed_payload(), &self.signature)
        })
    }

    /// Whether the line has stopped being good at `now_ms`. A signed line with no expiry has; an unsigned one with none never
    /// does.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        (self.is_signed() || self.expires_at_ms != 0) && now_ms >= self.expires_at_ms
    }

    /// How long the line was made for: from its issue to its expiry, whatever the clock that wrote both. A year where the line does not
    /// say, or says less than half a day or more than ten years.
    pub fn span_ms(&self) -> u64 {
        const DAY_MS: u64 = 24 * 60 * 60 * 1000;
        let span = if self.issued_at_ms == 0 { 0 } else { self.expires_at_ms.saturating_sub(self.issued_at_ms) };
        if (DAY_MS / 2..=3_650 * DAY_MS).contains(&span) { span } else { u64::from(DEFAULT_LINE_DAYS) * DAY_MS }
    }

    /// Whether the line is good at `now_ms` and will not be for long: [`RENEWAL_WINDOW_MS`] before its expiry, or half its span where
    /// that is less. The publisher should publish it again.
    pub fn is_due_for_renewal(&self, now_ms: u64) -> bool {
        let window = RENEWAL_WINDOW_MS.min(self.span_ms() / 2);
        self.expires_at_ms != 0 && !self.is_expired(now_ms) && self.expires_at_ms - now_ms <= window
    }

    /// Whether `other` is this publisher's line for the same content: everything signed but the sequence and the expiry.
    fn same_content(&self, other: &Self) -> bool {
        let undated = |e: &Self| Self { sequence: 0, issued_at_ms: 0, expires_at_ms: 0, ..e.clone() }.signed_payload();
        self.signer == other.signer && undated(self) == undated(other)
    }

    /// What a reviewer signs: the publisher's key id, the audience, and what the publisher signed. Not the publisher's
    /// signature: two signatures over one line differ, and the acceptance is of the line.
    fn accepted_payload(&self, publisher: &KeyId, audience: &Audience) -> Vec<u8> {
        let mut m = publisher.as_bytes().to_vec();
        audience.encode_into(&mut m);
        m.extend_from_slice(&self.signed_payload());
        m
    }

    /// D20: accept a proposed, signed entry as a reviewer, for the fleets `audience` names. Refused by name when the entry is
    /// not a proposal (nothing to accept) or is unsigned (the acceptance would vouch for bytes nobody claimed).
    pub fn accepted_by(mut self, reviewer: &PairKey, audience: Audience) -> Result<Self, String> {
        if !self.proposed {
            return Err("not a proposal: an entry the publisher did not mark proposed needs no acceptance".into());
        }
        let Some(publisher) = self.signer_id().filter(|_| self.is_signed()) else {
            return Err("unsigned proposal: an acceptance is of one publisher's line, and this one has none".into());
        };
        let signature = sign(&domain::CATALOGUE_ACCEPTANCE, reviewer.secret(), &self.accepted_payload(&publisher, &audience))?;
        self.acceptance = Some(Acceptance { audience, reviewer: reviewer.secret().public().as_bytes().to_vec(), signature });
        Ok(self)
    }

    /// D20: whether the acceptance is genuine: present, by a key in `reviewers`, over this publisher's line as it stands.
    /// **It does not read the audience**: [`acceptance_standing`](Self::acceptance_standing) does.
    pub fn verify_acceptance(&self, reviewers: &[KeyId]) -> bool {
        let Some((a, publisher)) = self.acceptance.as_ref().zip(self.signer_id()) else { return false };
        self.proposed
            && a.reviewer_id().filter(|id| reviewers.contains(id)).is_some_and(|id| {
                verified(&domain::CATALOGUE_ACCEPTANCE, id, &a.reviewer, &self.accepted_payload(&publisher, &a.audience), &a.signature)
            })
    }

    /// D20: where this line stands on a node that lists `reviewers` and is of `fleet` (`None`: a node with no `[tls]`).
    pub fn acceptance_standing(&self, reviewers: &[KeyId], fleet: Option<&FleetId>) -> AcceptanceStanding {
        self.standing_if(|| self.verify_acceptance(reviewers), fleet)
    }

    /// [`acceptance_standing`](Self::acceptance_standing), for a caller that knows whether the acceptance verifies.
    pub(crate) fn standing_if(&self, verifies: impl FnOnce() -> bool, fleet: Option<&FleetId>) -> AcceptanceStanding {
        match &self.acceptance {
            _ if !self.proposed => AcceptanceStanding::NotAProposal,
            Some(a) if verifies() => {
                if a.audience.is_for(fleet) { AcceptanceStanding::Accepted } else { AcceptanceStanding::NotForThisFleet }
            }
            _ => AcceptanceStanding::NotAccepted,
        }
    }

    /// D20: may a provisioner of `fleet` load this entry for real (advertise it under its own name and take demand)? An entry
    /// that is not a proposal always may; a proposal only once a listed reviewer has accepted it for that fleet. A proposal
    /// that is not loadable may still be loaded into a **shadow lane** (`Provisioner`), which takes no demand.
    pub fn is_loadable(&self, reviewers: &[KeyId], fleet: Option<&FleetId>) -> bool {
        matches!(self.acceptance_standing(reviewers, fleet), AcceptanceStanding::NotAProposal | AcceptanceStanding::Accepted)
    }

    /// Whether fetched bytes have the size the line states. Read after provenance, so a publisher's word is held to; an
    /// unsigned line's size is anybody's hint, and 0 states none.
    pub fn size_agrees(&self, fetched: u64) -> Result<(), String> {
        if self.is_signed() && self.size_bytes != 0 && self.size_bytes != fetched {
            return Err(format!("the line says {} bytes and the artifact has {fetched}", self.size_bytes));
        }
        Ok(())
    }

    /// Serialize for gossip: `[1B version][1B kind][32B artifact][8B size][8B est][8B disk][8B mem][8B sequence][8B issued][8B expiry]
    /// [1B proposed][1B signed]`, the signer's key and signature if signed, `[1B accepted]`, the audience, the reviewer's key
    /// and signature if accepted, then the capability to the end. Built on the public `Capability::encode`.
    pub fn encode(&self) -> Vec<u8> {
        let cap = self.provides.encode();
        let signed = self.is_signed();
        let mut out = Vec::with_capacity(93 + cap.len() + if signed { SIGNER_BYTES + SIGNATURE_BYTES } else { 0 });
        out.push(ENTRY_FORMAT_VERSION);
        out.push(self.kind.as_u8());
        out.extend_from_slice(self.artifact.as_bytes());
        for n in [self.size_bytes, self.est_install_secs, self.requires.disk_bytes, self.requires.mem_bytes, self.sequence, self.issued_at_ms, self.expires_at_ms] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.push(self.proposed as u8);
        out.push(signed as u8);
        if signed {
            out.extend_from_slice(&self.signer);
            out.extend_from_slice(&self.signature);
        }
        match self.acceptance.as_ref().filter(|a| a.reviewer.len() == SIGNER_BYTES && a.signature.len() == SIGNATURE_BYTES) {
            Some(a) => {
                out.push(1);
                a.audience.encode_into(&mut out);
                out.extend_from_slice(&a.reviewer);
                out.extend_from_slice(&a.signature);
            }
            None => out.push(0),
        }
        out.extend_from_slice(&cap);
        out
    }

    /// Inverse of [`encode`](Self::encode). `None` for another format version, an unknown kind or a field out of its form: a
    /// node never guesses at a line it cannot fully name.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        if r.take(1)? != [ENTRY_FORMAT_VERSION] {
            return None;
        }
        let kind = ArtifactKind::from_u8(r.take(1)?[0])?;
        let artifact = ArtifactId::from_bytes(r.array()?);
        let (size_bytes, est_install_secs) = (r.u64()?, r.u64()?);
        let requires = ResourceRequirements { disk_bytes: r.u64()?, mem_bytes: r.u64()? };
        let (sequence, issued_at_ms, expires_at_ms) = (r.u64()?, r.u64()?, r.u64()?);
        let proposed = r.flag()?;
        let (signer, signature) =
            if r.flag()? { (r.take(SIGNER_BYTES)?.to_vec(), r.take(SIGNATURE_BYTES)?.to_vec()) } else { (Vec::new(), Vec::new()) };
        let acceptance = if r.flag()? {
            Some(Acceptance {
                audience: Audience::decode(&mut r)?,
                reviewer: r.take(SIGNER_BYTES)?.to_vec(),
                signature: r.take(SIGNATURE_BYTES)?.to_vec(),
            })
        } else {
            None
        };
        let provides = Capability::decode(r.0)?;
        let line = Self {
            provides, kind, artifact, size_bytes, est_install_secs, requires, sequence, issued_at_ms, expires_at_ms, signer, signature, proposed,
            acceptance,
        };
        // One spelling: nothing after the capability, and nothing the capability's own reader passes over.
        // Nor a NaN, by which a line would not equal itself.
        (!line.has_nan() && line.encode() == bytes).then_some(line)
    }

    /// Whether these are a 2.x line's bytes: format 1 or 2. For saying so, not for reading it.
    pub(crate) fn is_2x(bytes: &[u8]) -> bool {
        matches!(bytes.first(), Some(1 | 2))
    }

    /// The line stored at `key`. A line at any key but its own is counted and passed over: its publisher's withdrawal, which
    /// tombstones [`kv_key`](Self::kv_key), does not reach a copy a member put elsewhere.
    pub(crate) fn stored_at(key: &str, bytes: &[u8]) -> Option<Self> {
        let line = Self::decode(bytes)?;
        if key != line.kv_key() {
            metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "wrong_key").increment(1);
            tracing::debug!(%key, line = %line.kv_key(), "catalogue line passed over: it is stored at another key than its own");
            return None;
        }
        Some(line)
    }

    /// The KV key this entry is published under (`installable/{ns}/{name}/{artifact-hex}`).
    pub fn kv_key(&self) -> String {
        format!(
            "{INSTALLABLE_PREFIX}{}/{}/{}",
            self.provides.namespace,
            self.provides.name,
            self.artifact.to_hex()
        )
    }
}

fn sign(domain: &sig::Domain<sig::Unscoped>, key: &SecretKey, payload: &[u8]) -> Result<Vec<u8>, String> {
    sig::sign(domain, (), key, payload).map(|s| s.to_bytes()).map_err(|e| e.to_string())
}

/// Publish an installable artifact to the cluster-wide catalog (gossiped KV). Any node may do this;
/// every provisioner that builds its catalog via [`InstallableCatalog::from_kv`] then sees it.
pub fn publish_installable(kv: &KvHandle, entry: &InstallableEntry) -> bool {
    kv.set(entry.kv_key(), entry.encode())
}

/// Conventional filename of a library's manifest inside its blob directory. Not 64-hex, so
/// `FsLibrarySource::list` never mistakes it for a blob.
pub const MANIFEST_FILE: &str = "manifest";

/// The library's own catalogue file — what makes a blob directory **self-describing**
/// (`docs/design/artifact-library.md` §2). One [`InstallableEntry`] per line, lowercase hex of
/// the canonical [`InstallableEntry::encode`] — signatures included, because entries are signed
/// when *added to the library* (by CI holding the publisher key), so librarian nodes serve
/// pre-signed entries and never hold signing keys.
///
/// The manifest is the **library's source of truth**; the gossiped `installable/` catalogue is
/// the *cluster's view* of it. A librarian keeps the view current by diffing manifest revisions
/// ([`Manifest::diff`]) — publishing added entries, tombstoning removed ones — scoped to its own
/// publisher's entries, so a library removal never clobbers another publisher's announcement.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Manifest {
    entries: Vec<InstallableEntry>,
}

impl Manifest {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: Vec<InstallableEntry>) -> Self {
        Self { entries }
    }

    pub fn entries(&self) -> &[InstallableEntry] {
        &self.entries
    }

    pub fn add(&mut self, entry: InstallableEntry) {
        self.entries.push(entry);
    }

    /// Render to the line-hex format (one encoded entry per line).
    pub fn render(&self) -> String {
        let mut out = String::new();
        for e in &self.entries {
            for b in e.encode() {
                use std::fmt::Write;
                let _ = write!(out, "{b:02x}");
            }
            out.push('\n');
        }
        out
    }

    /// Parse the line-hex format. A malformed line is an **error**, not a skip — the manifest is
    /// the library's source of truth, and silent corruption is exactly what must be detected.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let mut entries = Vec::new();
        for (lineno, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let bytes = hex_line(line).ok_or(ManifestError::BadLine(lineno + 1))?;
            if InstallableEntry::is_2x(&bytes) {
                return Err(ManifestError::OldLine(lineno + 1));
            }
            let entry =
                InstallableEntry::decode(&bytes).ok_or(ManifestError::BadLine(lineno + 1))?;
            entries.push(entry);
        }
        Ok(Self { entries })
    }

    /// Load from `path`. A missing file is an empty manifest (a new library); a malformed one is
    /// an error.
    pub fn load(path: &std::path::Path) -> Result<Self, ManifestError> {
        Ok(Self::load_present(path)?.unwrap_or_default())
    }

    /// [`load`](Self::load), telling a missing file (`None`) from an empty one — what a librarian needs,
    /// since an absent manifest is not a library that withdrew everything (ER18, R13-02).
    pub fn load_present(path: &std::path::Path) -> Result<Option<Self>, ManifestError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ManifestError::Io(e)),
        }
    }

    /// Save to `path`, complete-or-absent (temp write + rename — a concurrent reader never
    /// observes a torn manifest).
    pub fn save(&self, path: &std::path::Path) -> Result<(), ManifestError> {
        let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tmp = dir.join(format!(
            ".tmp-manifest-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::write(&tmp, self.render()).map_err(ManifestError::Io)?;
        std::fs::rename(&tmp, path).map_err(ManifestError::Io)
    }

    /// The CI **publish step**: load the manifest at `path` (missing = new library), add
    /// `entry` — replacing any existing row with the same KV key (`{ns}/{name}/{artifact-hex}`)
    /// — and save it back (torn-read-safe). Together with `FsLibrarySource::store` this is the
    /// whole publish operation; a running librarian picks the change up on its next reconcile
    /// pass. Single-publisher discipline: concurrent publishers race the load-modify-save
    /// (whole-file last-write-wins) — serialize publish jobs per library.
    pub fn append_entry(
        path: &std::path::Path,
        entry: InstallableEntry,
    ) -> Result<(), ManifestError> {
        let mut m = Self::load(path)?;
        m.upsert(entry);
        m.save(path)
    }

    /// Add `entry`, replacing any existing row with the same KV key — the in-memory half of
    /// [`append_entry`](Self::append_entry), for a manifest that lives somewhere other than a file
    /// (an object store, S2).
    pub fn upsert(&mut self, entry: InstallableEntry) {
        let key = entry.kv_key();
        if let Some(existing) = self.entries.iter_mut().find(|e| e.kv_key() == key) {
            *existing = entry;
        } else {
            self.entries.push(entry);
        }
    }

    /// [`upsert`](Self::upsert) for a **publish**: `line` is unsigned, and what the manifest then holds for it is signed by
    /// `publisher`, numbered after every line that key has for the name, and good for `days`. `None` keeps the span of the line it
    /// renews, and is a year for a new one.
    ///
    /// **The same content published again keeps the line it has** (ER21), its reviewer's acceptance with it, so running a
    /// publish job twice undoes no review. Unless `days` is given, or the line has expired or is
    /// [due for renewal](InstallableEntry::is_due_for_renewal): then it is signed anew, and the acceptance goes, since the
    /// reviewer accepted the old expiry. Any other change drops the acceptance too: the reviewer accepted other content.
    pub fn publish_line(&mut self, line: InstallableEntry, publisher: &PairKey, now_ms: u64, days: Option<u32>) -> Result<Republished, String> {
        let (key, id) = (line.kv_key(), publisher.id());
        let held = self.entries.iter().find(|e| e.kv_key() == key);
        let had_acceptance = held.is_some_and(|e| e.acceptance.is_some());
        let mut same = line.clone();
        same.signer = publisher.secret().public().as_bytes().to_vec();
        let kept = held
            .filter(|h| days.is_none() && h.same_content(&same) && h.verify_provenance(&[id]) && !h.is_expired(now_ms) && !h.is_due_for_renewal(now_ms))
            .map(|h| InstallableEntry { est_install_secs: line.est_install_secs, ..h.clone() });
        let span = match (days, held.filter(|h| h.same_content(&same) && h.verify_provenance(&[id]))) {
            (Some(days), _) => u64::from(days) * 24 * 60 * 60 * 1000,
            (None, Some(h)) => h.span_ms(),
            (None, None) => u64::from(DEFAULT_LINE_DAYS) * 24 * 60 * 60 * 1000,
        };
        let (entry, unchanged) = match kept {
            Some(kept) => (kept, true),
            None => {
                let last = self.entries.iter()
                    .filter(|e| e.provides.namespace == line.provides.namespace && e.provides.name == line.provides.name && e.signer_id() == Some(id))
                    .map(|e| e.sequence)
                    .max();
                // By the clock, so a library started again goes on counting; past the last one, so a slow clock does too.
                let sequence = last.map_or(now_ms, |last| now_ms.max(last.saturating_add(1)));
                (line.with_validity(sequence, now_ms, now_ms.saturating_add(span)).signed_by(publisher)?, false)
            }
        };
        let out = Republished { entry: entry.clone(), unchanged, acceptance_dropped: had_acceptance && !unchanged };
        // A republished row moves to the end, so the manifest's last row of a capability is the one published last —
        // what `verify --descriptions` reads as the newest, a rollback (v1, v2, v1 again) included (ER21, review round 1).
        self.entries.retain(|e| e.kv_key() != key);
        self.entries.push(entry);
        Ok(out)
    }

    /// Diff two manifest revisions into the librarian's sync actions:
    /// `(to_publish, to_tombstone)`. An entry is *published* when its KV key is new **or** its
    /// encoded value changed (LWW republish overwrites in place); *tombstoned* when its key
    /// disappeared. Keys are [`InstallableEntry::kv_key`]. A key `new` carries on more than one line is
    /// read as its **last** line, as the KV keeps the last write (ER18, R13-05): until ER18 every line was
    /// published, the KV kept the last, and the next pass saw the first differ and published again, every pass.
    pub fn diff(old: &Manifest, new: &Manifest) -> (Vec<InstallableEntry>, Vec<InstallableEntry>) {
        use std::collections::HashMap;
        let old_by_key: HashMap<String, &InstallableEntry> =
            old.entries.iter().map(|e| (e.kv_key(), e)).collect();
        let mut new_by_key: HashMap<String, &InstallableEntry> = HashMap::new();
        let mut new_order: Vec<String> = Vec::new();
        for e in &new.entries {
            if new_by_key.insert(e.kv_key(), e).is_none() {
                new_order.push(e.kv_key());
            }
        }
        let new_keys: std::collections::HashSet<&String> = new_by_key.keys().collect();

        let to_publish = new_order
            .iter()
            .map(|k| new_by_key[k])
            .filter(|e| old_by_key.get(&e.kv_key()).is_none_or(|o| o.encode() != e.encode()))
            .cloned()
            .collect();
        let to_tombstone = old
            .entries
            .iter()
            .filter(|e| !new_keys.contains(&e.kv_key()))
            .cloned()
            .collect();
        (to_publish, to_tombstone)
    }
}

/// What [`Manifest::publish_line`] left in the manifest.
#[derive(Clone, Debug)]
pub struct Republished {
    /// The line as it stands.
    pub entry: InstallableEntry,
    /// The manifest held this content under this key already, and still does: nothing was signed.
    pub unchanged: bool,
    /// The line it replaced was accepted, and this one is not: a reviewer has to accept it again.
    pub acceptance_dropped: bool,
}

/// Why a [`Manifest`] failed to load or save.
#[derive(Debug)]
pub enum ManifestError {
    /// Line `n` (1-indexed) is not a hex-encoded, decodable [`InstallableEntry`].
    BadLine(usize),
    /// Line `n` (1-indexed) is a 2.x line, signed with an Ed25519 key alone.
    OldLine(usize),
    Io(std::io::Error),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadLine(n) => write!(f, "manifest line {n} is not a valid installable entry"),
            Self::OldLine(n) => write!(
                f,
                "manifest line {n} is a 2.x line, which 3.0 does not read: move the manifest aside and publish each description again \
                 with a key from `mycelium-artifact keygen` (deprecations.md §282)"
            ),
            Self::Io(e) => write!(f, "manifest io error: {e}"),
        }
    }
}

impl std::error::Error for ManifestError {}

/// Decode one even-length lowercase/uppercase hex line, whitespace at either end ignored.
///
/// The one hex-line decoder in this crate (post-360 row J, 2026-10-12): `gateway.rs` carried its
/// own copy that trimmed, while this one did not — [`Manifest::parse`] trims each line before
/// calling it, so both callers always saw trimmed input, and the two agreed by accident of their
/// callers rather than by definition. Trimming lives here now; interior whitespace is still a
/// malformed line.
pub(crate) fn hex_line(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..b.len()).step_by(2) {
        let hi = hex_nibble(b[i])?;
        let lo = hex_nibble(b[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// A catalog of installable artifacts to resolve requirements against.
///
/// v0 is an in-memory set (an embedder populates it, or it is built from the cluster's gossiped
/// `installable` entries — that population path is the integration follow-up). The resolver logic
/// is identical regardless of how the catalog was filled.
/// The suffix the shadow lane serves a proposal under (`provisioner::shadow_name`, D20).
pub const SHADOW_SUFFIX: &str = ".shadow";

/// Does `name` end with the shadow lane's suffix (ER4-F2)? Such a name is reserved: a catalogue line providing `x.shadow`
/// would hold the name a proposal of `x` is served under, so the two would block each other. Refused at
/// [`InstallableCatalog::from_kv`] and by `provision_round`.
pub fn names_the_shadow_lane(name: &str) -> bool {
    name.ends_with(SHADOW_SUFFIX)
}

/// Is `namespace` one the shadow lane keeps its state in (SR6)? A proposal of `ns/x` in the shadow lane reads and writes
/// `comp/{node}/{ns}.shadow/…` and emits under `comp/{ns}.shadow/…` (`provisioner::shadow_namespace`), so a catalogue line
/// providing a capability in `{ns}.shadow` would share the shadow's subtree and signal family. Such a namespace is
/// reserved as the name suffix is: refused at [`InstallableCatalog::from_kv`] and by `provision_round`.
pub fn in_a_shadow_namespace(namespace: &str) -> bool {
    namespace.ends_with(SHADOW_SUFFIX)
}

#[derive(Default, Clone)]
pub struct InstallableCatalog {
    entries: Vec<InstallableEntry>,
}

impl InstallableCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a catalog entry.
    pub fn add(&mut self, entry: InstallableEntry) {
        self.entries.push(entry);
    }

    /// All catalog entries.
    pub fn entries(&self) -> &[InstallableEntry] {
        &self.entries
    }

    /// Build a catalog from the cluster's gossiped installable entries (the `installable/` KV
    /// prefix). This is the real, cluster-wide catalog: it reflects whatever any node has published
    /// via [`publish_installable`], decoded from the local gossip view.
    ///
    /// A line whose capability name ends `.shadow` is **refused here, by name** (ER4-F2): that suffix is the shadow
    /// lane's (`names_the_shadow_lane`, which this crate does not export), so such a line would hold the name a proposal of `x` is served under. It is
    /// counted (`mycelium_artifact_catalog_lines_refused_total{reason="shadow_name"}`) and logged at debug — a stem
    /// reloads the catalogue every tick — and `provision_round` refuses one in a catalogue built in code. A line whose
    /// **namespace** ends `.shadow` is refused the same way (SR6, `in_a_shadow_namespace`, not exported either): the shadow
    /// lane keeps its state in `{ns}.shadow` ([`shadow_namespace`](crate::shadow_namespace)). Counted
    /// `{reason="shadow_namespace"}`.
    pub fn from_kv(kv: &KvHandle) -> Self {
        let mut cat = Self::new();
        for (key, bytes) in kv.scan_prefix(INSTALLABLE_PREFIX) {
            if InstallableEntry::is_2x(&bytes) {
                metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "old_format").increment(1);
                tracing::debug!(key = %key, "catalogue line refused: 2.x's format; its publisher publishes it again (deprecations.md §282)");
            }
            if let Some(entry) = InstallableEntry::stored_at(&key, &bytes) {
                if names_the_shadow_lane(&entry.provides.name) {
                    metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "shadow_name").increment(1);
                    tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name, artifact = %entry.artifact,
                        "catalogue line refused: a name ending `.shadow` is the shadow lane's");
                    continue;
                }
                if in_a_shadow_namespace(&entry.provides.namespace) {
                    metrics::counter!("mycelium_artifact_catalog_lines_refused_total", "reason" => "shadow_namespace").increment(1);
                    tracing::debug!(ns = %entry.provides.namespace, name = %entry.provides.name, artifact = %entry.artifact,
                        "catalogue line refused: a namespace ending `.shadow` holds the shadow lane's state");
                    continue;
                }
                cat.add(entry);
            }
        }
        cat
    }

    /// **The M15 selection step.** Every catalog entry whose declared-provide matches `filter` —
    /// the same `CapFilter::matches` the live resolver uses, pointed at not-yet-installed artifacts.
    pub fn resolve(&self, filter: &CapFilter) -> Vec<&InstallableEntry> {
        self.entries.iter().filter(|e| filter.matches(&e.provides)).collect()
    }

    /// Resolve, then pick the single cheapest candidate: lowest `size_bytes`, then lowest
    /// `est_install_secs`. `None` if nothing satisfies the requirement.
    ///
    /// **It checks nothing** (SR8): not provenance, not a proposal's acceptance, not a name the provisioner refuses.
    /// Any admitted member can gossip a line, signed or not, so the line it returns is whichever is cheapest, a decoy
    /// included. To choose a line to *install*, use
    /// [`resolve_bound`](Self::resolve_bound), which checks before it chooses, or run a `Provisioner`. This is for
    /// asking whether the catalogue names a capability at all, and for ranking lines already checked.
    pub fn resolve_best(&self, filter: &CapFilter) -> Option<&InstallableEntry> {
        cheapest(self.resolve(filter))
    }

    /// **The chooser that checks before it chooses** (SR8): of the lines matching `filter`, keep only those a
    /// `Provisioner` holding these lists would load for real — provenance verifies under `trusted`
    /// ([`InstallableEntry::verify_provenance`]), and the line is loadable (not a proposal, or one a reviewer in
    /// `reviewers` accepted for `fleet`, the node's own ([`GossipAgent::fleet_id`](mycelium::GossipAgent::fleet_id)):
    /// [`InstallableEntry::is_loadable`]) — and whose name and namespace the provisioner does not
    /// refuse for every node: not expired by this node's clock, not the shadow lane's (a name or a namespace ending `.shadow`) and not the substrate's
    /// (`mycelium::capability::is_reserved_for_the_substrate`, SR9). Then the cheapest, ranked as
    /// [`resolve_best`](Self::resolve_best) ranks. `None` when no line passes.
    ///
    /// Checking first is the point: a choice made before the check (`resolve_best`, then `verify_provenance` on the one
    /// line it returned) lets any member's unsigned line with a smaller `size_bytes` be the one chosen, and the trusted
    /// line is never reached (#736's defect, fixed in the provisioner's presence pass the same way).
    ///
    /// **An empty `trusted` chooses nothing** — unlike a `Provisioner` with no `require_provenance`, which installs any
    /// line; a caller that means to take unsigned lines has [`resolve_best`](Self::resolve_best), which says it checks
    /// nothing. An unaccepted proposal is never returned: a provisioner loads one only into its shadow lane, which a
    /// hand-wired install does not have. **Not checked here**, because they depend on the node and not on the line: the
    /// eligibility a provisioner reads (a runtime for the line's kind, the install budget, resource headroom, the memory
    /// cap) — a hand-wired caller installs one kind on one host, so it narrows the catalogue to that
    /// [`InstallableEntry::kind`] *before* calling this (a kind checked after the choice lets a cheaper trusted line of
    /// another kind win every time).
    /// **Nor is currency:** a line its publisher has since withdrawn still verifies until it expires, any member can gossip it
    /// again, and this may then choose it. A `Provisioner` shares that residual, which is CR7 item 3's.
    ///
    /// **With the operator's publisher bindings** (SR5): a line is chosen only where its signer is bound to the line's namespace
    /// or name — a signer bound elsewhere, or **a trusted key `bindings` does not name** (refused from 2.45.0, #1060,
    /// `deprecations.md` §243: an unbound key has promised no namespace), is never chosen; and where a bound key holds a
    /// line for the filter's `ns/name`, only the lines of the bound key that comes first in `trusted` are candidates —
    /// another key's line for the name is *contested* and not chosen, whatever its hints say. (A choice among lines: what
    /// an install already running holds is not re-decided here.) Then the cheapest, as
    /// [`resolve_best`](Self::resolve_best) ranks, which is then a choice among one publisher's lines — where critique
    /// plan CR7's per-(publisher, name) sequence will be compared. The contest is decided on
    /// the lines the filter's name has, before any filter attribute: the provisioner decides it per name, so the two
    /// agree.
    pub fn resolve_bound(
        &self,
        filter: &CapFilter,
        trusted: &[KeyId],
        bindings: &PublisherBindings,
        reviewers: &[KeyId],
        fleet: Option<&FleetId>,
    ) -> Option<&InstallableEntry> {
        let now_ms = mycelium::sim_seam::wall_now_ms();
        let checked = |e: &&InstallableEntry| {
            !names_the_shadow_lane(&e.provides.name)
                && !in_a_shadow_namespace(&e.provides.namespace)
                && !mycelium::capability::is_reserved_for_the_substrate(&e.provides.namespace, &e.provides.name)
                && e.verify_provenance(trusted)
                && !e.is_expired(now_ms)
                && e.is_loadable(reviewers, fleet)
                && !bindings.standing(trusted, e).refuses()
        };
        let named = CapFilter::new(filter.namespace.clone(), filter.name.clone());
        let winner = bindings.first_bound(trusted, self.resolve(&named).into_iter().filter(checked));
        cheapest(
            self.resolve(filter)
                .into_iter()
                .filter(checked)
                .filter(|e| winner.is_none_or(|rank| bindings.standing(trusted, e) == PublisherStanding::Bound { rank })),
        )
    }
}

/// The catalogue's one ranking: lowest `size_bytes`, then lowest `est_install_secs` (cheapest to bring live).
fn cheapest<'a>(lines: impl IntoIterator<Item = &'a InstallableEntry>) -> Option<&'a InstallableEntry> {
    lines.into_iter().min_by_key(|e| (e.size_bytes, e.est_install_secs))
}

/// **Whom this node accepts for which namespace** (SR5, `docs/plans/external-security-review-2026-12-17.md`): each
/// bound publisher key with the namespaces, or `ns/name` patterns, it may provide here. A publisher's signature is its
/// promise about its own bytes ("these bytes, as `ns/name`"); it cannot grant itself a namespace. Whom the node accepts
/// for a namespace is the **operator's** promise about its own node — node-local configuration read at the receiver
/// (a stem's `[hosts].publisher_namespaces`), never a field of the signed line.
///
/// Read only for a line whose provenance verified under the node's trusted keys: a key bound here that is not trusted
/// binds nothing, and with no trust list (`accept_unsigned`) there is no verified signer to bind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublisherBindings {
    bound: Vec<(KeyId, Vec<mycelium::capability::NamespacePattern>)>,
}

/// Where a line's verified signer stands under [`PublisherBindings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PublisherStanding {
    /// The signer is not a trusted key (or no key is trusted): bindings say nothing about it.
    Untrusted,
    /// A trusted key the operator has not bound: it has promised no namespace here, so its line is refused,
    /// `namespace_not_bound`, as a [`NotBound`](Self::NotBound) line is ([`refuses`](Self::refuses); from 2.45.0,
    /// #1060, `deprecations.md` §243 — in 2.44.0 it was installed, counted and warned, §240).
    Unbound,
    /// A trusted key bound to this line's namespace or name; `rank` is its place in the trusted list, which decides
    /// between two bound keys' lines for one name (the first wins).
    Bound {
        /// The key's index in the trusted list.
        rank: usize,
    },
    /// A trusted key bound, but not to this line's namespace or name: refused, `namespace_not_bound`.
    NotBound,
}

impl PublisherStanding {
    /// Whether a line of this standing is refused `namespace_not_bound` — its signer is trusted and bound elsewhere
    /// ([`NotBound`](Self::NotBound)) or bound nowhere ([`Unbound`](Self::Unbound), from 2.45.0, `deprecations.md`
    /// §243). The one predicate every door reads: both provisioning passes, a stem's staging, the gateway's publish
    /// route and [`InstallableCatalog::resolve_bound`]. [`Untrusted`](Self::Untrusted) is not refused here: bindings
    /// say nothing about a key the node does not trust (provenance decides it, before this is read).
    pub fn refuses(self) -> bool {
        matches!(self, Self::NotBound | Self::Unbound)
    }

    /// #1060: whether `entry`, a line of this standing, is refused `namespace_not_bound` at install — its signer bound
    /// elsewhere or nowhere ([`refuses`](Self::refuses)) — **unless the line is in a substrate namespace or names a
    /// plumbing mark**, which eligibility refuses `reserved_namespace` for every publisher (SR9): the refusal no binding
    /// could lift is the one named. The one rule both provisioning passes read and `mycelium-artifact verify --unit`
    /// reports (#1081), so the offline verdict is the host's.
    pub fn refuses_install(self, entry: &InstallableEntry) -> bool {
        self.refuses() && !mycelium::capability::is_reserved_for_the_substrate(&entry.provides.namespace, &entry.provides.name)
    }
}

impl PublisherBindings {
    /// No key bound.
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind `key` to `patterns`. Refused: an empty list (a key bound to nothing would provide nothing — take it out of
    /// the trusted list instead), and a key bound twice.
    pub fn bind(&mut self, key: KeyId, patterns: Vec<mycelium::capability::NamespacePattern>) -> Result<(), &'static str> {
        if patterns.is_empty() {
            return Err("a key bound to no namespace provides nothing: leave it out of the trusted list instead");
        }
        if self.bound.iter().any(|(k, _)| *k == key) {
            return Err("a key is bound once: list every namespace it may provide in one binding");
        }
        self.bound.push((key, patterns));
        Ok(())
    }

    /// The bindings a `[hosts]` table names (`publisher_namespaces`), each key parsed as `pair:<64 hex>` and each
    /// pattern as [`mycelium::capability::NamespacePattern`]. `NodeCapabilityConfig::validate` has already refused a key
    /// outside `trusted_publishers`, one bound twice or to nothing and a malformed pattern. A table built in code and
    /// never validated gets some of those refusals here, by name — a key that does not parse, a malformed pattern, a key
    /// bound to nothing or twice — but **not** a key absent from the trusted list: that binding is never read, and the
    /// provisioner's first round warns once for it.
    pub fn from_hosts(h: &mycelium::HostsDecl) -> Result<Self, String> {
        let mut bindings = Self::new();
        for (k, patterns) in &h.publisher_namespaces {
            let key = crate::tools::publisher_from_str(k).map_err(|e| format!("hosts.publisher_namespaces: {e}"))?;
            let parsed = patterns
                .iter()
                .map(|p| mycelium::capability::NamespacePattern::parse(p).map_err(|why| format!("hosts.publisher_namespaces: {k:?}: the pattern {p:?} is refused: {why}")))
                .collect::<Result<Vec<_>, _>>()?;
            bindings.bind(key, parsed).map_err(|why| format!("hosts.publisher_namespaces: {k:?}: {why}"))?;
        }
        Ok(bindings)
    }

    /// Whether no key is bound.
    pub fn is_empty(&self) -> bool {
        self.bound.is_empty()
    }

    /// The patterns `key` is bound to, if it is bound.
    pub fn patterns(&self, key: &KeyId) -> Option<&[mycelium::capability::NamespacePattern]> {
        self.bound.iter().find(|(k, _)| k == key).map(|(_, p)| p.as_slice())
    }

    /// Every bound key with its patterns, in the order bound.
    pub fn bound(&self) -> impl Iterator<Item = (&KeyId, &[mycelium::capability::NamespacePattern])> {
        self.bound.iter().map(|(k, p)| (k, p.as_slice()))
    }

    /// The trusted keys no binding names, in trusted order — each provides nothing here: its lines are refused
    /// `namespace_not_bound` (from 2.45.0, `deprecations.md` §243).
    pub fn unbound<'a>(&'a self, trusted: &'a [KeyId]) -> impl Iterator<Item = &'a KeyId> + 'a {
        trusted.iter().filter(|k| self.patterns(k).is_none())
    }

    /// Where `entry`'s signer stands. It reads the signer field only: call it on a line whose provenance verified
    /// under `trusted` (an unverified line's signer is a claim).
    pub fn standing(&self, trusted: &[KeyId], entry: &InstallableEntry) -> PublisherStanding {
        let Some(rank) = entry.signer_id().and_then(|id| trusted.iter().position(|k| *k == id)) else {
            return PublisherStanding::Untrusted;
        };
        match self.patterns(&trusted[rank]) {
            None => PublisherStanding::Unbound,
            Some(p) if p.iter().any(|p| p.covers(&entry.provides.namespace, &entry.provides.name)) => PublisherStanding::Bound { rank },
            Some(_) => PublisherStanding::NotBound,
        }
    }

    /// Of `lines` (checked lines for one name), the rank of the first bound key holding one — the key whose line a new
    /// install takes — or `None` when no bound key does (then no line for the name is chosen: an unbound key's is
    /// refused, §243). It
    /// decides a choice, not what a node already runs: a provisioner keeps a name it holds from another key's line.
    pub fn first_bound<'a>(&self, trusted: &[KeyId], lines: impl IntoIterator<Item = &'a InstallableEntry>) -> Option<usize> {
        lines
            .into_iter()
            .filter_map(|e| match self.standing(trusted, e) {
                PublisherStanding::Bound { rank } => Some(rank),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one hex-line decoder's contract (post-360 row J): whitespace at either end is
    /// ignored — the manifest reader trims its lines and the gateway's `entry_hex` may carry a
    /// trailing newline — while interior whitespace, an odd length and a non-hex digit are each
    /// a malformed line; both cases are accepted.
    #[test]
    fn hex_line_ignores_edge_whitespace_and_refuses_everything_else() {
        assert_eq!(hex_line("0aFF"), Some(vec![0x0a, 0xff]));
        assert_eq!(hex_line("  0aff\n"), Some(vec![0x0a, 0xff]), "edge whitespace is ignored");
        assert_eq!(hex_line("\t0AFF \r\n"), Some(vec![0x0a, 0xff]));
        assert_eq!(hex_line("0a  ff"), None, "interior whitespace is malformed (even length, so not the odd-length refusal)");
        assert_eq!(hex_line("0af"), None, "odd length is malformed");
        assert_eq!(hex_line("0agg"), None, "a non-hex digit is malformed");
        assert_eq!(hex_line(""), Some(Vec::new()), "the empty line decodes to nothing; the caller refuses it");
    }

    fn cap(ns: &str, name: &str) -> Capability {
        Capability::new(ns, name)
    }
    fn art(seed: &[u8]) -> ArtifactId {
        ArtifactId::of(seed)
    }

    #[test]
    fn resolve_matches_declared_provides_by_filter() {
        let mut cat = InstallableCatalog::new();
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"summarizer.wasm")));
        cat.add(InstallableEntry::new(cap("vision", "detect"), art(b"detector.wasm")));

        let hits = cat.resolve(&CapFilter::new("llm", "summarize"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].provides.name.as_ref(), "summarize");

        // A requirement nothing in the catalog provides resolves to empty (loop simply won't fire).
        assert!(cat.resolve(&CapFilter::new("audio", "transcribe")).is_empty());
    }

    #[test]
    fn provenance_signs_and_verifies_against_trusted_keys() {
        use mycelium::PairKey;
        let sk = PairKey::for_demo(7);
        let vk = sk.id();
        let entry = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm")).signed_for_test(&sk);

        assert!(entry.verify_provenance(&[vk]), "trusted signer accepted");

        let other = PairKey::for_demo(8).id();
        assert!(!entry.verify_provenance(&[other]), "untrusted signer rejected");

        let unsigned = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm"));
        assert!(!unsigned.verify_provenance(&[vk]), "unsigned entry is never trusted");

        // A signature is over the content address — pointing the entry at different bytes breaks it.
        let mut tampered = entry.clone();
        tampered.artifact = art(b"evil.wasm");
        assert!(!tampered.verify_provenance(&[vk]), "swapped artifact fails the signature");
    }

    #[test]
    fn signed_entry_encode_decode_round_trips() {
        use mycelium::PairKey;
        let sk = PairKey::for_demo(9);
        let vk = sk.id();
        let e = InstallableEntry::new(cap("v", "d"), art(b"x")).with_cost(10, 2).signed_for_test(&sk);
        let back = InstallableEntry::decode(&e.encode()).expect("decode signed");
        assert_eq!(back.signer, e.signer);
        assert_eq!(back.signature, e.signature);
        assert_eq!(back.size_bytes, 10);
        assert!(back.verify_provenance(&[vk]), "provenance survives encode/decode");
    }

    #[test]
    fn entry_encode_decode_round_trips() {
        let e = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(4096, 42);
        let back = InstallableEntry::decode(&e.encode()).expect("decode");
        assert_eq!(back.provides.namespace.as_ref(), "llm");
        assert_eq!(back.provides.name.as_ref(), "summarize");
        assert_eq!(back.artifact, e.artifact);
        assert_eq!(back.size_bytes, 4096);
        assert_eq!(back.est_install_secs, 42);
        assert!(InstallableEntry::decode(b"too short").is_none());
    }

    #[tokio::test]
    async fn from_kv_builds_the_catalog_from_gossiped_entries() {
        use mycelium::{GossipAgent, GossipConfig, NodeId};
        use std::sync::Arc;

        let agent = {
            let mut a = None;
            for _ in 0..16 {
                let port = mycelium::test_util::alloc_port();
                let id = NodeId::new("127.0.0.1", port).unwrap();
                let mut cfg = GossipConfig::default();
                cfg.bind_port = port;
                let agent = Arc::new(GossipAgent::new(id, cfg));
                if agent.start().await.is_ok() {
                    a = Some(agent);
                    break;
                }
            }
            a.expect("bind")
        };

        // Publish two installable artifacts to the cluster catalog.
        super::publish_installable(
            &agent.kv(),
            &InstallableEntry::new(cap("llm", "summarize"), art(b"sum")).with_cost(10, 1),
        );
        super::publish_installable(
            &agent.kv(),
            &InstallableEntry::new(cap("vision", "detect"), art(b"det")),
        );

        // Build the catalog from the gossiped KV view and resolve against it.
        let cat = InstallableCatalog::from_kv(&agent.kv());
        assert_eq!(cat.entries().len(), 2);
        let hit = cat.resolve_best(&CapFilter::new("llm", "summarize")).expect("resolved");
        assert_eq!(hit.artifact, art(b"sum"));
        assert_eq!(hit.size_bytes, 10);
        assert!(cat.resolve(&CapFilter::new("audio", "x")).is_empty());

        agent.shutdown().await;
    }

    #[test]
    fn resolve_best_picks_the_cheapest_candidate() {
        let mut cat = InstallableCatalog::new();
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"big")).with_cost(9_000, 120));
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"small")).with_cost(1_000, 30));
        cat.add(InstallableEntry::new(cap("llm", "summarize"), art(b"mid")).with_cost(1_000, 90));

        let best = cat.resolve_best(&CapFilter::new("llm", "summarize")).unwrap();
        assert_eq!(best.artifact, art(b"small"), "lowest size, then lowest est time");

        assert!(cat.resolve_best(&CapFilter::new("nope", "nope")).is_none());
    }

    #[test]
    fn kind_round_trips_and_defaults_to_wasm_component() {
        use crate::artifact::ArtifactKind;
        let e = InstallableEntry::new(cap("llm", "weights"), art(b"model.onnx"));
        assert_eq!(e.kind, ArtifactKind::WasmComponent, "default kind");

        let blob = e.with_kind(ArtifactKind::Blob);
        let back = InstallableEntry::decode(&blob.encode()).expect("decode blob entry");
        assert_eq!(back.kind, ArtifactKind::Blob);
        assert_eq!(back.provides.name.as_ref(), "weights");
    }

    #[test]
    fn decode_rejects_unknown_version_and_unknown_kind() {
        let good = InstallableEntry::new(cap("v", "d"), art(b"x")).encode();

        let mut wrong_version = good.clone();
        wrong_version[0] = ENTRY_FORMAT_VERSION + 1;
        assert!(InstallableEntry::decode(&wrong_version).is_none(), "future version invisible");

        let mut wrong_kind = good;
        wrong_kind[1] = 0xEE;
        assert!(InstallableEntry::decode(&wrong_kind).is_none(), "unknown kind invisible");
    }

    #[test]
    fn provenance_binds_the_whole_entry_not_just_the_bytes() {
        use crate::artifact::ArtifactKind;
        use mycelium::PairKey;
        let sk = PairKey::for_demo(11);
        let vk = sk.id();
        let entry = InstallableEntry::new(cap("llm", "summarize"), art(b"a.wasm"))
            .with_kind(ArtifactKind::WasmComponent)
            .signed_for_test(&sk);
        assert!(entry.verify_provenance(&[vk]));

        // Re-labeling a signed artifact under a different capability must break provenance…
        let mut relabeled = entry.clone();
        relabeled.provides = cap("admin", "root-shell");
        assert!(!relabeled.verify_provenance(&[vk]), "capability re-label fails the signature");

        // …and so must flipping the kind (install method) after signing.
        let mut rekinded = entry.clone();
        rekinded.kind = ArtifactKind::Blob;
        assert!(!rekinded.verify_provenance(&[vk]), "kind flip fails the signature");

        // The install estimate is outside the signature: it ranks, and decides nothing.
        let mut rehinted = entry;
        rehinted.est_install_secs = 999;
        assert!(rehinted.verify_provenance(&[vk]), "the estimate may be updated without re-signing");
    }

    #[test]
    fn requirements_round_trip_and_are_bound_by_provenance() {
        use mycelium::PairKey;
        let sk = PairKey::for_demo(17);
        let vk = sk.id();

        let entry = InstallableEntry::new(cap("llm", "weights"), art(b"model"))
            .with_kind(crate::artifact::ArtifactKind::Blob)
            .with_requirements(4_000_000_000, 5_000_000_000)
            .signed_for_test(&sk);

        // Round trip through the wire encoding.
        let back = InstallableEntry::decode(&entry.encode()).expect("decode");
        assert_eq!(back.requires.disk_bytes, 4_000_000_000);
        assert_eq!(back.requires.mem_bytes, 5_000_000_000);
        assert!(back.verify_provenance(&[vk]), "requirements survive encode/decode signed");

        // Requirements are safety claims: lowering them after signing breaks provenance.
        let mut starved = entry.clone();
        starved.requires.mem_bytes = 0;
        assert!(!starved.verify_provenance(&[vk]), "tampered mem requirement fails the signature");
        let mut shrunk = entry;
        shrunk.requires.disk_bytes = 1;
        assert!(!shrunk.verify_provenance(&[vk]), "tampered disk requirement fails the signature");
    }

    fn scratch_manifest_path(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "mycelium-manifest-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(MANIFEST_FILE)
    }

    #[test]
    fn manifest_saves_loads_and_preserves_signatures() {
        use mycelium::PairKey;
        let sk = PairKey::for_demo(13);
        let vk = sk.id();

        let mut m = Manifest::new();
        m.add(InstallableEntry::new(cap("route", "optimize"), art(b"opt")).with_cost(10, 1).signed_for_test(&sk));
        m.add(InstallableEntry::new(cap("llm", "weights"), art(b"w"))
            .with_kind(crate::artifact::ArtifactKind::Blob));

        let path = scratch_manifest_path("roundtrip");
        m.save(&path).expect("save");
        let back = Manifest::load(&path).expect("load");
        assert_eq!(back, m, "line-hex round trip is lossless");
        assert!(back.entries()[0].verify_provenance(&[vk]), "signature survives the manifest");

        // A missing manifest is an empty (new) library; a corrupt one is an error, not a skip.
        let missing = Manifest::load(&path.with_file_name("nonexistent")).expect("missing = empty");
        assert!(missing.entries().is_empty());
        std::fs::write(&path, "deadbeef-not-an-entry\n").unwrap();
        assert!(matches!(Manifest::load(&path), Err(ManifestError::BadLine(1))));

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn manifest_append_entry_is_the_one_call_publish_step() {
        use crate::artifact::ArtifactKind;
        let path = scratch_manifest_path("append");

        // First publish into a not-yet-existing manifest (a new library).
        let v1 = InstallableEntry::new(cap("llm", "weights"), art(b"model-v1"))
            .with_kind(ArtifactKind::Blob)
            .with_requirements(4_000, 5_000);
        Manifest::append_entry(&path, v1.clone()).expect("first publish");
        let m = Manifest::load(&path).unwrap();
        assert_eq!(m.entries().len(), 1);
        assert_eq!(m.entries()[0].requires.mem_bytes, 5_000, "footprint travels in the manifest");

        // A second, different artifact appends…
        let other = InstallableEntry::new(cap("route", "optimize"), art(b"opt"));
        Manifest::append_entry(&path, other).expect("second publish");
        assert_eq!(Manifest::load(&path).unwrap().entries().len(), 2);

        // …while re-publishing the same key (same capability + artifact, new metadata)
        // replaces in place instead of duplicating.
        let v1_retuned = v1.with_requirements(4_000, 6_000);
        Manifest::append_entry(&path, v1_retuned).expect("republish");
        let m = Manifest::load(&path).unwrap();
        assert_eq!(m.entries().len(), 2, "same kv_key replaces, never duplicates");
        let row = m.entries().iter().find(|e| e.provides.name.as_ref() == "weights").unwrap();
        assert_eq!(row.requires.mem_bytes, 6_000);

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// M2 Run-38 falsification probe (Test Architecture), kept as a permanent property test:
    /// the entry decoder and manifest parser must be TOTAL over hostile input — every
    /// truncation of a valid encoding, and a spray of single-byte corruptions, must return
    /// None/Err, never panic, never misdecode into a different-but-valid entry silently
    /// accepted by provenance.
    #[test]
    fn decode_and_manifest_parse_are_total_over_adversarial_bytes() {
        use mycelium::PairKey;
        let sk = PairKey::for_demo(3);
        let vk = sk.id();
        let entry = InstallableEntry::new(cap("llm", "weights"), art(b"payload"))
            .with_kind(crate::artifact::ArtifactKind::Blob)
            .with_cost(123, 4)
            .with_requirements(1_000, 2_000)
            .signed_for_test(&sk);
        let good = entry.encode();

        // Every truncation: no panic, and never a decode that still passes provenance.
        for cut in 0..good.len() {
            if let Some(d) = InstallableEntry::decode(&good[..cut]) {
                assert!(!d.verify_provenance(&[vk]),
                    "a truncated encoding must never verify as the publisher's entry (cut={cut})");
            }
        }
        // Single-byte corruption at every offset: no panic; if it still decodes, provenance
        // must reject it (the signature covers everything but the install estimate, which may
        // change and still verify, by design).
        const HINTS: std::ops::Range<usize> = 42..50; // est_install_secs
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xA5;
            if let Some(d) = InstallableEntry::decode(&bad)
                && d.verify_provenance(&[vk])
            {
                assert!(HINTS.contains(&i),
                    "corruption at offset {i} decoded AND passed provenance outside the unsigned estimate");
            }
        }
        // Manifest lines: odd-length hex, non-hex, and corrupted-entry lines all error (never
        // panic, never silently skip).
        for text in ["abc\n", "zz zz\n", "deadbeef\n"] {
            assert!(Manifest::parse(text).is_err(), "malformed line must be an error: {text:?}");
        }
        let mut hexline = String::new();
        for b in &good { use std::fmt::Write; let _ = write!(hexline, "{b:02x}"); }
        hexline.replace_range(0..2, "ff"); // unknown format version
        assert!(Manifest::parse(&format!("{hexline}\n")).is_err(),
            "an undecodable entry line is an error, not a skip");
    }

    #[test]
    fn a_repeated_manifest_key_is_read_as_its_last_line_and_settles() {
        // ER18 (R13-05): two lines with one KV key (one artifact, two cost hints). The KV keeps the last write, so
        // the diff reads the last line too. Seen failing first: both lines were published on every pass.
        let first = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(1, 1);
        let last = InstallableEntry::new(cap("llm", "summarize"), art(b"x.wasm")).with_cost(2, 2);
        let manifest = Manifest::from_entries(vec![first.clone(), last.clone()]);
        let (publish, tombstone) = Manifest::diff(&Manifest::new(), &manifest);
        assert_eq!(publish.iter().map(|e| e.encode()).collect::<Vec<_>>(), vec![last.encode()], "one write, the last line");
        assert!(tombstone.is_empty());
        let (publish, tombstone) = Manifest::diff(&Manifest::from_entries(vec![last]), &manifest);
        assert!(publish.is_empty() && tombstone.is_empty(), "settled: the next pass writes nothing");
    }

    #[test]
    fn manifest_diff_yields_publish_and_tombstone_sets() {
        let a = InstallableEntry::new(cap("route", "optimize"), art(b"opt-v1"));
        let b = InstallableEntry::new(cap("llm", "weights"), art(b"w"));
        let c = InstallableEntry::new(cap("vision", "detect"), art(b"d"));
        let old = Manifest::from_entries(vec![a.clone(), b.clone()]);

        // c added, a's hints changed in place (same key), b removed.
        let a_rehinted = a.clone().with_cost(5_000, 2);
        let new = Manifest::from_entries(vec![a_rehinted.clone(), c.clone()]);

        let (publish, tombstone) = Manifest::diff(&old, &new);
        let publish_keys: Vec<String> = publish.iter().map(|e| e.kv_key()).collect();
        assert!(publish_keys.contains(&c.kv_key()), "new entry published");
        assert!(publish_keys.contains(&a_rehinted.kv_key()), "changed entry republished (LWW)");
        assert_eq!(publish.len(), 2);
        assert_eq!(tombstone.len(), 1);
        assert_eq!(tombstone[0].kv_key(), b.kv_key(), "removed entry tombstoned");

        // Identical revisions are a no-op sync.
        let (p2, t2) = Manifest::diff(&new, &new);
        assert!(p2.is_empty() && t2.is_empty());
    }
}

#[cfg(test)]
mod d20_tests {
    use super::*;
    use mycelium::PairKey;

    fn entry() -> InstallableEntry {
        InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(b"optimizer bytes"))
            .with_cost(10, 1)
            .with_requirements(0, 64)
    }

    #[test]
    fn a_proposal_round_trips_and_its_signature_is_its_own() {
        let publisher = PairKey::for_demo(3);
        let proposed = entry().as_proposed().signed_for_test(&publisher);
        let bytes = proposed.encode();
        assert_eq!(bytes[0], ENTRY_FORMAT_VERSION);
        let back = InstallableEntry::decode(&bytes).unwrap();
        assert_eq!(back, proposed);
        assert!(back.proposed && back.acceptance.is_none());
        assert!(back.verify_provenance(&[publisher.id()]));
        // Flipping the byte does not promote it: the publisher's signature no longer verifies.
        let mut flipped = back.clone();
        flipped.proposed = false;
        assert!(!flipped.verify_provenance(&[publisher.id()]));
    }

    #[test]
    fn acceptance_is_verifiable_by_a_listed_reviewer_and_a_forged_one_fails_by_name() {
        let publisher = PairKey::for_demo(3);
        let reviewer = PairKey::for_demo(4);
        let stranger = PairKey::for_demo(5);
        let reviewers = [reviewer.id()];

        let proposed = entry().as_proposed().signed_for_test(&publisher);
        assert!(!proposed.is_loadable(&reviewers, None), "a proposal is not loadable before acceptance");

        let accepted = proposed.clone().accepted_by(&reviewer, Audience::any_fleet()).unwrap();
        assert!(accepted.verify_acceptance(&reviewers));
        assert!(accepted.is_loadable(&reviewers, None));
        let bytes = accepted.encode();
        let back = InstallableEntry::decode(&bytes).unwrap();
        assert_eq!(back, accepted);
        assert!(back.is_loadable(&reviewers, None));
        assert!(back.verify_provenance(&[publisher.id()]), "the publisher's signature is untouched");
        assert_eq!(back.kv_key(), proposed.kv_key(), "same key: the librarian republishes in place");

        // A stranger's acceptance: verifies as a signature, fails as an acceptance.
        let by_stranger = proposed.clone().accepted_by(&stranger, Audience::any_fleet()).unwrap();
        assert!(!by_stranger.verify_acceptance(&reviewers));
        assert!(!by_stranger.is_loadable(&reviewers, None));
        // A reviewer's name without their signature.
        let mut forged = proposed.clone();
        forged.acceptance = Some(Acceptance {
            audience: Audience::any_fleet(),
            reviewer: reviewer.secret().public().as_bytes().to_vec(),
            signature: vec![7u8; SIGNATURE_BYTES],
        });
        assert!(!forged.verify_acceptance(&reviewers));
        // An acceptance moved onto a different proposal (different *signed* content).
        let other = entry().with_requirements(0, 65).as_proposed().signed_for_test(&publisher);
        let mut moved = other.clone();
        moved.acceptance = accepted.acceptance.clone();
        assert!(!moved.verify_acceptance(&reviewers), "an acceptance names one proposal");

        // Nothing to accept / nothing signed, refused by name.
        assert!(entry().signed_for_test(&publisher).accepted_by(&reviewer, Audience::any_fleet()).unwrap_err().contains("not a proposal"));
        assert!(entry().as_proposed().accepted_by(&reviewer, Audience::any_fleet()).unwrap_err().contains("unsigned proposal"));
        assert!(entry().signed_for_test(&publisher).is_loadable(&[], None), "an entry that is not a proposal always loads");
    }

    /// SR5: where a signer stands under the bindings — bound with its rank, bound elsewhere at the namespace and at the
    /// `ns/name` grain, unbound, untrusted — and a binding to nothing or a key bound twice refused.
    #[test]
    fn publisher_bindings_read_where_a_signer_stands_and_refuse_an_empty_or_repeated_binding() {
        use mycelium::capability::NamespacePattern;
        let (a, b, c) = (PairKey::for_demo(81), PairKey::for_demo(82), PairKey::for_demo(83));
        let trusted = [a.id(), b.id()];
        let mut bindings = PublisherBindings::new();
        assert!(bindings.is_empty());
        bindings.bind(trusted[0], vec![NamespacePattern::parse("route").unwrap(), NamespacePattern::parse("tool/echo").unwrap()]).unwrap();
        assert!(bindings.bind(trusted[0], vec![NamespacePattern::parse("text").unwrap()]).unwrap_err().contains("bound once"));
        assert!(bindings.bind(trusted[1], Vec::new()).unwrap_err().contains("bound to no namespace"));
        let line = |ns: &str, name: &str, k: &PairKey| InstallableEntry::new(Capability::new(ns, name), ArtifactId::of(b"x")).signed_for_test(k);
        assert_eq!(bindings.standing(&trusted, &line("route", "optimize", &a)), PublisherStanding::Bound { rank: 0 });
        assert_eq!(bindings.standing(&trusted, &line("tool", "echo", &a)), PublisherStanding::Bound { rank: 0 });
        assert_eq!(bindings.standing(&trusted, &line("tool", "grep", &a)), PublisherStanding::NotBound, "the ns/name grain");
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &a)), PublisherStanding::NotBound);
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &b)), PublisherStanding::Unbound);
        assert_eq!(bindings.standing(&trusted, &line("text", "echo", &c)), PublisherStanding::Untrusted);
        assert_eq!(bindings.unbound(&trusted).collect::<Vec<_>>(), vec![&trusted[1]]);
        // #1060: an unbound key is refused as a key bound elsewhere is; an untrusted one is provenance's to refuse.
        assert!(PublisherStanding::Unbound.refuses() && PublisherStanding::NotBound.refuses());
        assert!(!PublisherStanding::Bound { rank: 0 }.refuses() && !PublisherStanding::Untrusted.refuses());
    }

    /// SR8: the chooser checks before it chooses. Beside one line a trusted publisher signed, every cheaper line a
    /// `Provisioner` would refuse — unsigned, signed by a stranger, a trusted proposal no listed reviewer accepted,
    /// a trusted line whose provenance was tampered with — is never the one returned, however small its hint;
    /// `resolve_best` over the same catalogue picks the cheapest of them (it checks nothing). A proposal a listed
    /// reviewer accepted is loadable and so may be chosen; an empty trust list chooses nothing (fail closed); a line in
    /// a name or namespace the provisioner refuses for every node (the shadow lane's, the substrate's) is never chosen.
    /// The publisher is bound to `route`; an unbound key chooses nothing
    /// (`an_unbound_trusted_publisher_is_refused_at_every_door`).
    #[test]
    fn resolve_bound_never_returns_an_unsigned_or_unaccepted_line_even_when_cheaper() {
        let publisher = PairKey::for_demo(3);
        let reviewer = PairKey::for_demo(4);
        let stranger = PairKey::for_demo(5);
        let trusted = [publisher.id()];
        let reviewers = [reviewer.id()];
        let bind = |ns: &str| {
            let mut b = PublisherBindings::new();
            if let Ok(p) = mycelium::capability::NamespacePattern::parse(ns) {
                b.bind(trusted[0], vec![p]).expect("bound once");
            }
            b
        };
        let bindings = bind("route");
        let line = |seed: &[u8], size: u64| {
            InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(seed)).with_cost(size, 1)
        };
        let good = line(b"trusted", 1_000).signed_for_test(&publisher);
        let mut tampered = line(b"tampered", 2).signed_for_test(&publisher);
        tampered.artifact = ArtifactId::of(b"something else");

        let mut cat = InstallableCatalog::new();
        cat.add(good.clone());
        cat.add(line(b"unsigned", 1));
        cat.add(line(b"stranger", 1).signed_for_test(&stranger));
        cat.add(line(b"proposal", 1).as_proposed().signed_for_test(&publisher));
        cat.add(line(b"accepted by a stranger", 1).as_proposed().signed_for_test(&publisher).accepted_by(&stranger, Audience::any_fleet()).unwrap());
        cat.add(tampered);
        let filter = CapFilter::new("route", "optimize");

        assert_eq!(cat.resolve_best(&filter).map(|e| e.size_bytes), Some(1), "resolve_best checks nothing: a decoy wins");
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers, None), Some(&good),
            "only the trusted, loadable line is chosen, though every other line is cheaper");
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &[], None), Some(&good), "no reviewer listed: no proposal is loadable");
        assert_eq!(cat.resolve_bound(&filter, &[], &bindings, &reviewers, None), None, "an empty trust list chooses nothing");
        assert_eq!(cat.resolve_bound(&CapFilter::new("route", "other"), &trusted, &bindings, &reviewers, None), None);

        // A proposal a listed reviewer accepted is loadable, and the cheapest trusted line wins as `resolve_best` ranks.
        let accepted = line(b"accepted", 10).as_proposed().signed_for_test(&publisher).accepted_by(&reviewer, Audience::any_fleet()).unwrap();
        cat.add(accepted.clone());
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers, None), Some(&accepted));
        assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &[], None), Some(&good), "unless its reviewer is not listed");

        // Names and namespaces the provisioner refuses for every node, whoever signed the line: the shadow lane's
        // (`names_the_shadow_lane`, `in_a_shadow_namespace` — refused at `from_kv`, but a catalogue built in code
        // holds them) and the substrate's (`is_reserved_for_the_substrate`, SR9).
        for (ns, name) in [("route", "optimize.shadow"), ("route.shadow", "optimize"), ("schedule", "nightly"), ("blackboard", "x.curator")] {
            let mut cat = InstallableCatalog::new();
            cat.add(InstallableEntry::new(Capability::new(ns, name), ArtifactId::of(name.as_bytes())).signed_for_test(&publisher));
            let filter = CapFilter::new(ns, name);
            assert!(cat.resolve_best(&filter).is_some());
            assert_eq!(cat.resolve_bound(&filter, &trusted, &bindings, &reviewers, None), None, "{ns}/{name} is never chosen");
        }
    }
}

/// What a line and an acceptance sign and how they are written, pinned: the fixture is a library's manifest line, made once,
/// that every later build must still read.
#[cfg(test)]
mod pinned_line {
    use super::*;

    const FIXTURE: &str = include_str!("../tests/fixtures/catalogue/line.txt");

    fn line() -> InstallableEntry {
        InstallableEntry::new(Capability::new("llm", "summarize"), ArtifactId::from_bytes([0xaa; 32]))
            .with_kind(ArtifactKind::Blob)
            .with_cost(0x0102, 9)
            .with_requirements(0x0304, 0x0506)
            .with_validity(7, 0x0708, 0x7fff_ffff_ffff)
            .as_proposed()
    }

    fn audience() -> Audience {
        Audience::fleets([2, 1].map(|n| FleetId::from_bytes([n; 32]).unwrap())).unwrap()
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn the_signed_bytes_are_laid_out_as_documented() {
        let cap = hex(&Capability::new("llm", "summarize").encode());
        let entry = format!("0101{}{}{}{}{}{}{}{cap}", "aa".repeat(32), "0201000000000000", "0403000000000000", "0605000000000000", "0700000000000000", "0807000000000000", "ffffffffff7f0000");
        assert_eq!(hex(&line().signed_payload()), entry);
        let publisher = PairKey::for_demo(7).id();
        assert_eq!(hex(&line().accepted_payload(&publisher, &audience())), format!("{publisher}0102{}{}{entry}", "01".repeat(32), "02".repeat(32)));
        assert_eq!(hex(&line().accepted_payload(&publisher, &Audience::any_fleet())), format!("{publisher}00{entry}"));
    }

    /// To make the fixture again: delete it, touch it, run this test and copy what it prints.
    #[test]
    fn a_line_written_once_still_reads_and_verifies() {
        let (publisher, reviewer) = (PairKey::for_demo(7), PairKey::for_demo(8));
        if FIXTURE.trim().is_empty() {
            let line = line().signed_by(&publisher).unwrap().accepted_by(&reviewer, audience()).unwrap();
            panic!("the fixture is empty; its content: {}", Manifest::from_entries(vec![line]).render());
        }
        let m = Manifest::parse(FIXTURE).unwrap();
        let e = &m.entries()[0];
        assert!(e.verify_provenance(&[publisher.id()]) && e.verify_acceptance(&[reviewer.id()]));
        assert_eq!(InstallableEntry { signer: vec![], signature: vec![], acceptance: None, ..e.clone() }, line());
        assert_eq!(e.acceptance.as_ref().unwrap().audience, audience());
        assert_eq!(m.render(), FIXTURE);
    }
}

/// The three holes a line of 2.x had, and what stands in their place (`deprecations.md` §282).
#[cfg(test)]
mod signed_line_tests {
    use super::*;

    fn entry() -> InstallableEntry {
        InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(b"bytes")).with_cost(5, 1)
    }

    fn fleet(n: u8) -> FleetId {
        FleetId::from_bytes([n; 32]).unwrap()
    }

    /// Seen failing first on 2.x's form: a line signed by an Ed25519 key alone was accepted. In this form neither half is
    /// enough, in either half's place or in both, and a 2.x line is not read.
    #[test]
    fn a_line_with_one_half_of_the_pair_is_refused() {
        let key = PairKey::for_demo(7);
        let good = entry().signed_for_test(&key);
        assert!(good.verify_provenance(&[key.id()]));
        // Ed25519 good, ML-DSA not; and the reverse.
        for half in [9..9 + 64, 9 + 64..SIGNATURE_BYTES] {
            let mut bad = good.clone();
            bad.signature[half.clone()].fill(0);
            assert!(!bad.verify_provenance(&[key.id()]), "{half:?}");
        }
        // An Ed25519 key and signature of 2.x's lengths, the genuine half of the pair's, in the fields; and 2.x's formats.
        let mut alone = good.clone();
        alone.signer.truncate(32);
        alone.signature = good.signature[9..9 + 64].to_vec();
        assert!(!alone.is_signed() && alone.signer_id().is_none() && !alone.verify_provenance(&[key.id()]));
        for version in [1, 2] {
            let mut old = good.encode();
            old[0] = version;
            assert!(InstallableEntry::decode(&old).is_none() && InstallableEntry::is_2x(&old));
        }
        // A pair's line of another key, claimed under the trusted id: the id is of the key carried.
        assert!(!entry().signed_for_test(&PairKey::for_demo(8)).verify_provenance(&[key.id()]));
    }

    /// Everything a line says but its install estimate is the publisher's word.
    #[test]
    fn a_signed_line_changes_in_no_field_but_the_estimate() {
        let key = PairKey::for_demo(7);
        let good = entry().signed_for_test(&key);
        type Change = fn(&mut InstallableEntry);
        let changes: [(&str, Change); 10] = [
            ("size", |e| e.size_bytes += 1),
            ("issue", |e| e.issued_at_ms += 1),
            ("sequence", |e| e.sequence += 1),
            ("expiry", |e| e.expires_at_ms += 1),
            ("disk", |e| e.requires.disk_bytes += 1),
            ("memory", |e| e.requires.mem_bytes += 1),
            ("proposed", |e| e.proposed = true),
            ("kind", |e| e.kind = ArtifactKind::Blob),
            ("artifact", |e| e.artifact = ArtifactId::of(b"other")),
            ("capability", |e| e.provides = Capability::new("route", "other")),
        ];
        for (what, change) in changes {
            let mut e = good.clone();
            change(&mut e);
            assert!(!e.verify_provenance(&[key.id()]), "{what}");
        }
        assert!(InstallableEntry { est_install_secs: 99, ..good }.verify_provenance(&[key.id()]));
    }

    #[test]
    fn a_signed_line_has_an_expiry_and_stops_being_good_at_it() {
        let key = PairKey::for_demo(7);
        assert!(entry().signed_by(&key).unwrap_err().contains("when it stops being good"));
        let e = entry().with_validity(1, 1, 1_000).signed_by(&key).unwrap();
        assert!(!e.is_expired(999) && e.is_expired(1_000) && e.is_expired(u64::MAX));
        assert!(e.is_due_for_renewal(999) && !e.is_due_for_renewal(1_000), "due, then gone");
        assert!(!entry().is_expired(u64::MAX), "an unsigned line with none never expires");
        // No publisher signs one, but a decoder can read one: signed, and no expiry.
        assert!(InstallableEntry { expires_at_ms: 0, ..e }.is_expired(0));
    }

    /// Seen failing first on 2.x's form: an acceptance named no fleet, so one fleet's review promoted the proposal wherever the
    /// reviewer was listed.
    #[test]
    fn an_acceptance_promotes_in_the_fleets_it_names_and_no_other() {
        let (key, reviewer) = (PairKey::for_demo(7), PairKey::for_demo(8));
        let reviewers = [reviewer.id()];
        let proposal = entry().as_proposed().signed_for_test(&key);
        let here = proposal.clone().accepted_by(&reviewer, Audience::fleets([fleet(1), fleet(3)]).unwrap()).unwrap();
        for (f, standing) in [
            (Some(fleet(1)), AcceptanceStanding::Accepted),
            (Some(fleet(3)), AcceptanceStanding::Accepted),
            (Some(fleet(2)), AcceptanceStanding::NotForThisFleet),
            (None, AcceptanceStanding::NotForThisFleet),
        ] {
            assert_eq!(here.acceptance_standing(&reviewers, f.as_ref()), standing, "{f:?}");
            assert_eq!(here.is_loadable(&reviewers, f.as_ref()), standing == AcceptanceStanding::Accepted);
        }
        // The audience is signed: widening it, or naming any fleet, breaks the acceptance.
        for wider in [Audience::any_fleet(), Audience::fleets([fleet(1), fleet(2), fleet(3)]).unwrap()] {
            let mut e = here.clone();
            e.acceptance.as_mut().unwrap().audience = wider;
            assert_eq!(e.acceptance_standing(&reviewers, Some(&fleet(2))), AcceptanceStanding::NotAccepted);
        }
        let any = proposal.clone().accepted_by(&reviewer, Audience::any_fleet()).unwrap();
        assert!(any.is_loadable(&reviewers, None) && any.is_loadable(&reviewers, Some(&fleet(2))));
        // An acceptance is of one line: not of the same content signed anew with another expiry, nor of another publisher's.
        for other in [
            InstallableEntry { sequence: 0, expires_at_ms: 0, ..proposal.clone() }.with_validity(2, 1, u64::MAX).signed_by(&key).unwrap(),
            proposal.clone().signed_by(&PairKey::for_demo(9)).unwrap(),
        ] {
            let moved = InstallableEntry { acceptance: any.acceptance.clone(), ..other };
            assert!(!moved.is_loadable(&reviewers, None));
        }
        // A publisher's signature is not a reviewer's: the two are of two domains.
        let mut posing = proposal.clone();
        posing.acceptance = Some(Acceptance { audience: Audience::any_fleet(), reviewer: proposal.signer.clone(), signature: proposal.signature.clone() });
        assert!(!posing.is_loadable(&[key.id()], None));
    }

    #[test]
    fn an_audience_has_one_spelling_and_a_bound() {
        let ids = |n: u8| (1..=n).map(fleet);
        assert!(Audience::fleets([]).is_err() && Audience::fleets(ids(65)).is_err());
        let most = Audience::fleets(ids(64)).unwrap();
        assert_eq!(Audience::fleets(ids(64).chain(ids(3))).unwrap(), most, "a repeated id is one");
        let read = |b: &[u8]| {
            let mut r = Reader(b);
            Audience::decode(&mut r).filter(|_| r.0.is_empty())
        };
        for a in [Audience::any_fleet(), most, Audience::fleets([fleet(9), fleet(2)]).unwrap()] {
            let mut b = Vec::new();
            a.encode_into(&mut b);
            assert_eq!(read(&b), Some(a));
        }
        let list = |n: u8, ids: &[u8]| [vec![1, n], ids.iter().flat_map(|i| [*i; 32]).collect()].concat();
        for bad in [list(0, &[]), list(2, &[2, 1]), list(2, &[1, 1]), list(1, &[0]), list(2, &[1]), vec![2], vec![], list(65, &(1..=65).collect::<Vec<_>>())] {
            assert_eq!(read(&bad), None, "{bad:?}");
        }
    }

    /// NaN is not equal to itself, so a line that held one was new at every look. No publisher signs one, and none is read.
    #[test]
    fn a_line_with_a_nan_is_neither_signed_nor_read() {
        let nan = || InstallableEntry { provides: Capability::new("route", "optimize").with("score", mycelium::CapValue::Float(f64::NAN)), ..entry() };
        assert!(nan().with_validity(1, 1, 1_000).signed_by(&PairKey::for_demo(7)).is_err_and(|e| e.contains("NaN")));
        assert!(InstallableEntry::decode(&nan().encode()).is_none());
        let number = InstallableEntry { provides: Capability::new("route", "optimize").with("score", mycelium::CapValue::Float(1.5)), ..entry() };
        assert_eq!(InstallableEntry::decode(&number.encode()), Some(number));
    }

    /// A line has one spelling: with a byte added at its end it is not read.
    #[test]
    fn a_line_with_bytes_after_its_end_is_not_read() {
        let key = PairKey::for_demo(7);
        let signed = entry().signed_for_test(&key);
        let accepted = entry().as_proposed().signed_for_test(&key).accepted_by(&PairKey::for_demo(8), Audience::any_fleet()).unwrap();
        for e in [entry(), signed, accepted] {
            let mut bytes = e.encode();
            assert_eq!(InstallableEntry::decode(&bytes), Some(e));
            bytes.push(0);
            assert!(InstallableEntry::decode(&bytes).is_none());
        }
    }

    /// A copy of a line at another key is passed over, so the line goes when its publisher withdraws it.
    #[test]
    fn a_line_counts_at_its_own_key_only() {
        let agent = mycelium::GossipAgent::new(mycelium::NodeId::new("127.0.0.1", 1).unwrap(), mycelium::GossipConfig::default());
        let (kv, line) = (agent.kv(), entry().signed_for_test(&PairKey::for_demo(7)));
        assert!(publish_installable(&kv, &line) && kv.set("installable/zz/other/copy", line.encode()));
        assert_eq!(InstallableCatalog::from_kv(&kv).entries(), std::slice::from_ref(&line));
        assert!(kv.delete(line.kv_key()));
        assert!(InstallableCatalog::from_kv(&kv).entries().is_empty());
    }

    /// A renewal is good for as long as the line it renews: a short line stays short, and is due halfway through its time.
    #[test]
    fn a_renewed_line_keeps_its_span() {
        const DAY: u64 = 86_400_000;
        let (key, now) = (PairKey::for_demo(7), 1_800_000_000_000);
        let mut m = Manifest::new();
        let first = m.publish_line(entry(), &key, now, Some(14)).unwrap();
        assert_eq!(first.entry.expires_at_ms, now + 14 * DAY);
        assert!(m.publish_line(entry(), &key, now + 6 * DAY, None).unwrap().unchanged);
        let renewed = m.publish_line(entry(), &key, now + 7 * DAY, None).unwrap();
        assert!(!renewed.unchanged);
        assert_eq!(renewed.entry.expires_at_ms, now + 21 * DAY);
        // Asked for, it changes; other content starts with a year.
        assert_eq!(m.publish_line(entry(), &key, now + 8 * DAY, Some(90)).unwrap().entry.span_ms(), 90 * DAY);
        let other = InstallableEntry::new(Capability::new("route", "other"), ArtifactId::of(b"other"));
        assert_eq!(m.publish_line(other, &key, now, None).unwrap().entry.expires_at_ms, now + 365 * DAY);

        // A clock that ran thirteen days ahead and was put right: the next renewal is for the fourteen days again.
        let mut m = Manifest::new();
        m.publish_line(entry(), &key, now + 13 * DAY, Some(14)).unwrap();
        let again = m.publish_line(entry(), &key, now, Some(14)).unwrap().entry;
        assert!(again.sequence > now + 13 * DAY && again.span_ms() == 14 * DAY, "numbered after the last, and fourteen days");
        for day in (2..60).step_by(2) {
            let r = m.publish_line(entry(), &key, now + day * DAY, None).unwrap();
            assert!(r.unchanged || r.entry.expires_at_ms == now + (day + 14) * DAY, "day {day}: {:?}", r.entry.span_ms() / DAY);
        }
    }

    #[test]
    fn a_signed_size_is_held_to_and_an_unsigned_one_is_a_hint() {
        let signed = entry().signed_for_test(&PairKey::for_demo(7));
        assert!(signed.size_agrees(5).is_ok() && signed.size_agrees(6).is_err() && entry().size_agrees(6).is_ok());
        assert!(entry().with_cost(0, 0).signed_for_test(&PairKey::for_demo(7)).size_agrees(6).is_ok(), "0 states none");
    }

    /// The remembered signatures are remembered by everything they were checked over.
    #[test]
    fn a_verified_signature_vouches_for_nothing_else() {
        let (key, other) = (PairKey::for_demo(0x31), PairKey::for_demo(0x32));
        let e = entry().signed_for_test(&key);
        for _ in 0..2 {
            assert!(e.verify_provenance(&[key.id()]) && !e.verify_provenance(&[other.id()]) && !e.verify_provenance(&[]));
            let mut claimed = e.clone();
            claimed.signer = other.secret().public().as_bytes().to_vec();
            assert!(!claimed.verify_provenance(&[other.id()]));
        }
    }

    #[test]
    fn the_chooser_passes_over_an_expired_line_and_one_accepted_elsewhere() {
        let (key, reviewer) = (PairKey::for_demo(7), PairKey::for_demo(8));
        let mut bindings = PublisherBindings::new();
        bindings.bind(key.id(), vec![mycelium::capability::NamespacePattern::parse("route").unwrap()]).unwrap();
        let line = |seed: &[u8], size| InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(seed)).with_cost(size, 1);
        let good = line(b"good", 100).signed_for_test(&key);
        let mut cat = InstallableCatalog::new();
        cat.add(line(b"expired", 1).with_validity(1, 1, 1).signed_by(&key).unwrap());
        cat.add(line(b"elsewhere", 2).as_proposed().signed_for_test(&key).accepted_by(&reviewer, Audience::fleets([fleet(1)]).unwrap()).unwrap());
        cat.add(good.clone());
        let choose = |f: Option<&FleetId>| cat.resolve_bound(&CapFilter::new("route", "optimize"), &[key.id()], &bindings, &[reviewer.id()], f).map(|e| e.size_bytes);
        assert_eq!((choose(Some(&fleet(2))), choose(None), choose(Some(&fleet(1)))), (Some(100), Some(100), Some(2)));
    }
}
