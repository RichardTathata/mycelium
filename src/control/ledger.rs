//! The rights ledger (item 4 PR 3) — §4 of
//! [`docs/design/adaptive-stability.md`](../../../docs/design/adaptive-stability.md).
//!
//! # What a right is, and why it cannot live in the medium
//!
//! Everything a governor reads today is soft state that **evaporates** — a capability advertisement,
//! a load report, an intent. That is the right shape for an observation: a provider that vanishes
//! should stop being offered. It is the wrong shape for a right. An allocation that vanished with
//! its holder's discovery entry would be **issued twice** — once to the holder that is still, in
//! fact, running, and once to whoever is next — and an LWW medium lets a later writer overwrite one
//! with a bigger claim. So the ledger is a **node-local, append-only, fsynced journal that is never
//! gossiped** (the crate-private `agent::journal`, the mechanism the AE evidence journal already uses), and
//! what may leave this node is a bounded signed [`RightsHead`] under `rights/head/{holder}`.
//!
//! # The three rules the type enforces
//!
//! - **Persisted before acting.** Every mutation is appended and fsynced *first*, and applied to the
//!   in-memory view only on an `OnDisk` receipt. After a change whose record **may or may not** have reached
//!   the disk, the ledger changes nothing more until it is opened again and has read what is there
//!   ([`LedgerRefusal::Unsettled`]): units given out in doubt could otherwise be given out twice.
//! - **Never reclaimed because an owner vanished from discovery.** There is no method on this type
//!   that takes a peer set, a membership table or a heartbeat. A right leaves the ledger by its
//!   holder's release, its term's expiry, or its allocator's revocation — and by nothing else.
//! - **`admission.rejected` is a first-class outcome.** A budget that refuses work records that it
//!   refused work, beside the completions, so a refusal is visible as a refusal and not as silence.
//!
//! # What this PR does not do
//!
//! Reservation and reconciliation — the *reserve → act → reconcile* flow that consumes units
//! against a right and settles them — is PR 4, on this ledger. Publishing the head into the medium
//! is PR 4 too. This is the ledger and the head's shape; a `Right`'s units are capacity, and
//! [`admit`](RightsLedger::admit) checks a request against capacity without consuming it.
//!
//! # Encoding
//!
//! Records and the head go through [`mycelium_core::serde_fixint`] — fixed-width, little-endian,
//! golden-pinned, and already the byte layer the audit chain and consensus signatures are computed
//! over. A record the ledger cannot decode **fails the open**: a ledger it cannot read is not a
//! ledger it can act on, and starting with an empty view over a full file would readmit nothing and
//! reissue everything.

use crate::agent::journal::{Appended, Journal, JournalError};
use crate::mandate::{PrincipalId, TermId};
use mycelium_core::receipt::LocalDurability;
use mycelium_core::serde_fixint;
#[cfg(feature = "tls")]
use mycelium_core::sig;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// The replay-seam stream this ledger's journal records under — per destination, and not the AE
/// journal's.
const STREAM: &str = "rights/journal";

/// Where a right's units are. **Every state counts** — a unit in `Installing` is as consumed as one
/// in `Serving`, and `Unknown` is a state, not a zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RightState {
    /// Being installed.
    Installing,
    /// Installed, not yet serving.
    Warming,
    /// Serving.
    Serving,
    /// Being withdrawn.
    Draining,
    /// The ledger does not know — after a crash mid-transition, or a reconcile that timed out.
    Unknown,
}

/// Every state, for counting.
pub const ALL_STATES: [RightState; 5] = [
    RightState::Installing,
    RightState::Warming,
    RightState::Serving,
    RightState::Draining,
    RightState::Unknown,
];

/// One allocated right — an appointment to consume `units` of `resource`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Right {
    /// Who holds it.
    pub holder: PrincipalId,
    /// What it is a right to. A name; the ledger does not interpret it.
    pub resource: String,
    /// How much — in the resource's **native** units. Never money.
    pub units: u64,
    /// Who allocated it. An allocation without an allocator is an assertion.
    pub allocated_by: PrincipalId,
    /// **Which** appointment this is — item 5's term identity, so "the same holder, re-allocated
    /// after a gap" is distinguishable from "never lapsed".
    pub term: TermId,
    /// Where the units are.
    pub state: RightState,
    /// When the term ends, epoch milliseconds. The ledger records expiry when told; it does not
    /// keep a clock.
    pub valid_until_ms: u64,
}

/// A right's identity in the ledger: one holder, one term.
pub type RightKey = (PrincipalId, TermId);

impl Right {
    fn key(&self) -> RightKey {
        (self.holder.clone(), self.term.clone())
    }
}

/// One journal record. Append-only; the view is a fold over these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerEvent {
    /// A right was allocated.
    Allocated(Right),
    /// A right's units moved between states.
    StateChanged {
        /// Whose.
        holder: PrincipalId,
        /// Which appointment.
        term: TermId,
        /// To where.
        to: RightState,
    },
    /// The holder gave it up.
    Released {
        /// Whose.
        holder: PrincipalId,
        /// Which appointment.
        term: TermId,
    },
    /// The term ended.
    Expired {
        /// Whose.
        holder: PrincipalId,
        /// Which appointment.
        term: TermId,
        /// When, as the caller observed it.
        at_ms: u64,
    },
    /// The allocator withdrew it.
    Revoked {
        /// Whose.
        holder: PrincipalId,
        /// Which appointment.
        term: TermId,
        /// Who withdrew it.
        by: PrincipalId,
    },
    /// Work was refused for want of capacity. **Recorded beside completions**, never silent.
    AdmissionRejected {
        /// Who asked.
        holder: PrincipalId,
        /// For what.
        resource: String,
        /// How much.
        requested: u64,
        /// How much was there.
        available: u64,
    },
}

/// Why the ledger refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LedgerRefusal {
    /// The record is not known to be on disk, and the view is unchanged. Carries the journal's own reason. A **full queue**
    /// wrote nothing. Any other reason leaves a change of rights in doubt: it may be found at the next open, and until then
    /// every further change is [`Unsettled`](Self::Unsettled).
    NotDurable(JournalError),
    /// An earlier change is in doubt, so what is allocated is not known here, and nothing more is changed: open the ledger again,
    /// which reads what reached the disk.
    Unsettled,
    /// This `(holder, term)` is already live. A term is an appointment; allocating it twice is the
    /// double issue the ledger exists to prevent.
    Duplicate {
        /// Whose.
        holder: PrincipalId,
        /// Which.
        term: TermId,
    },
    /// No live right by that key.
    Unknown {
        /// Whose.
        holder: PrincipalId,
        /// Which.
        term: TermId,
    },
    /// The request exceeds the holder's live units for that resource. Already recorded as an
    /// [`AdmissionRejected`](LedgerEvent::AdmissionRejected) event by the time this is returned.
    Rejected {
        /// How much was asked.
        requested: u64,
        /// How much was there.
        available: u64,
    },
    /// The record could not be encoded — a defect, not a runtime condition.
    Encoding(String),
}

impl std::fmt::Display for LedgerRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotDurable(e) => write!(f, "not known to be recorded: {e}"),
            Self::Unsettled => write!(
                f,
                "an earlier change may or may not have reached the disk: open the ledger again before changing more"
            ),
            Self::Duplicate { holder, term } => {
                write!(f, "right {holder}/{term} is already live; a term is allocated once")
            }
            Self::Unknown { holder, term } => write!(f, "no live right {holder}/{term}"),
            Self::Rejected { requested, available } => {
                write!(f, "admission rejected: {requested} requested, {available} available")
            }
            Self::Encoding(e) => write!(f, "could not encode the record: {e}"),
        }
    }
}

/// The in-memory fold of the journal. Derived state only; the journal is the truth.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LedgerView {
    live:       BTreeMap<RightKey, Right>,
    retired:    BTreeSet<RightKey>,
    rejections: u64,
}

impl LedgerView {
    /// A live right, if any.
    pub fn right(&self, holder: &PrincipalId, term: &TermId) -> Option<&Right> {
        self.live.get(&(holder.clone(), term.clone()))
    }

    /// The holder's live units of `resource`, **counted across every state** — installing, warming,
    /// serving, draining and unknown alike.
    pub fn held_units(&self, holder: &PrincipalId, resource: &str) -> u64 {
        self.live
            .values()
            .filter(|r| &r.holder == holder && r.resource == resource)
            .map(|r| r.units)
            .sum()
    }

    /// Live units of `resource` by state, for the holder.
    pub fn units_by_state(&self, holder: &PrincipalId, resource: &str) -> BTreeMap<RightState, u64> {
        let mut out = BTreeMap::new();
        for r in self.live.values().filter(|r| &r.holder == holder && r.resource == resource) {
            *out.entry(r.state).or_insert(0) += r.units;
        }
        out
    }

    /// Rights that were released, expired or revoked — and could be allocated again.
    pub fn retired(&self) -> &BTreeSet<RightKey> {
        &self.retired
    }

    /// How many admissions were refused. Beside the completions, never instead of them.
    pub fn rejections(&self) -> u64 {
        self.rejections
    }

    /// Live units per resource for one holder, sorted by resource — what the head carries.
    fn totals(&self, holder: &PrincipalId) -> Vec<(String, u64)> {
        let mut by: BTreeMap<String, u64> = BTreeMap::new();
        for r in self.live.values().filter(|r| &r.holder == holder) {
            *by.entry(r.resource.clone()).or_insert(0) += r.units;
        }
        by.into_iter().collect()
    }

    fn apply(&mut self, ev: &LedgerEvent) {
        match ev {
            LedgerEvent::Allocated(r) => {
                let key = r.key();
                self.retired.remove(&key);
                self.live.insert(key, r.clone());
            }
            LedgerEvent::StateChanged { holder, term, to } => {
                if let Some(r) = self.live.get_mut(&(holder.clone(), term.clone())) {
                    r.state = *to;
                }
            }
            LedgerEvent::Released { holder, term }
            | LedgerEvent::Expired { holder, term, .. }
            | LedgerEvent::Revoked { holder, term, .. } => {
                let key = (holder.clone(), term.clone());
                if self.live.remove(&key).is_some() {
                    self.retired.insert(key);
                }
            }
            LedgerEvent::AdmissionRejected { .. } => self.rejections += 1,
        }
    }
}

/// **The bounded signed head** — a holder's claim of what it holds, and the only part of the
/// ledger that may enter the medium (`rights/head/{holder}`, reserved at PR 1). Checkable against
/// the allocator's own journal, which is the authority for how many rights exist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RightsHead {
    /// Whose claim.
    pub holder: PrincipalId,
    /// The journal sequence of the last event this head reflects.
    pub seq: u64,
    /// Live units per resource, sorted by resource.
    pub totals: Vec<(String, u64)>,
}

impl RightsHead {
    /// The bytes a signature covers, as the payload of the signing envelope.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        serde_fixint::to_vec(self).unwrap_or_default()
    }

    /// This head without a signature: a claim nobody can check.
    pub fn unsigned(self) -> PublishedRightsHead {
        PublishedRightsHead { head: self, signature: Vec::new() }
    }

    /// This head signed with the holder's `key` as `rights/head`, for `fleet` (`GossipAgent::fleet_id`): it verifies in no other.
    #[cfg(feature = "tls")]
    pub fn sign(self, key: &sig::SecretKey, fleet: sig::FleetId) -> Result<PublishedRightsHead, sig::SignError> {
        let signature = sig::sign(&sig::domain::RIGHTS_HEAD, fleet, key, &self.canonical_bytes())?.to_bytes();
        Ok(PublishedRightsHead { head: self, signature })
    }
}

/// Why [`PublishedRightsHead::verify`] refused a head.
#[cfg(feature = "tls")]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightsHeadRefused {
    /// It carries no signature: a claim without proof, and not a forged one.
    Unsigned,
    /// It is the head of another holder than the one asked about.
    AnotherHolder,
    /// Its 64 bytes are a signature as Mycelium 2.x made it. The holder's node has to be upgraded.
    Release2x,
    /// None of the keys given signed it, for this fleet.
    Signature(sig::Refusal),
}

#[cfg(feature = "tls")]
impl std::fmt::Display for RightsHeadRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsigned => write!(f, "the head is unsigned: a claim without proof"),
            Self::AnotherHolder => write!(f, "the head is another holder's"),
            Self::Release2x => write!(f, "the head is signed as Mycelium 2.x did: upgrade the holder's node"),
            Self::Signature(r) => write!(f, "{r}"),
        }
    }
}

#[cfg(feature = "tls")]
impl std::error::Error for RightsHeadRefused {}

/// What actually enters the medium at `rights/head/{holder}` (item 4 PR 4c): the head and the
/// holder's signature over [`RightsHead::canonical_bytes`] — **empty when the holder signed none**,
/// in which case the head is a claim without proof and a reader must say so rather
/// than treat absence as validity. Encoded with `serde_fixint`, the byte layer under every other
/// signed document here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedRightsHead {
    /// The claim.
    pub head: RightsHead,
    /// The signature ([`RightsHead::sign`]) as the envelope's 73 bytes, or empty.
    pub signature: Vec<u8>,
}

impl PublishedRightsHead {
    /// The bytes written to the medium.
    pub fn encode(&self) -> Vec<u8> {
        serde_fixint::to_vec(self).unwrap_or_default()
    }

    /// Decode what a reader found at `rights/head/{holder}`; `None` on any malformation.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        serde_fixint::from_slice(bytes).ok()
    }

    /// Whether the holder signed at all. `false` means *unproven*, not *forged*.
    pub fn is_signed(&self) -> bool {
        !self.signature.is_empty()
    }

    /// Is this the head of `holder`, signed for `fleet` with one of `keys`? `holder` is the name in the key it was found under,
    /// `fleet` the reader's own (`GossipAgent::fleet_id`), and `keys` what the reader trusts for that holder.
    #[cfg(feature = "tls")]
    pub fn verify(&self, holder: &PrincipalId, fleet: sig::FleetId, keys: &[sig::PublicKey]) -> Result<(), RightsHeadRefused> {
        if &self.head.holder != holder {
            return Err(RightsHeadRefused::AnotherHolder);
        }
        match self.signature.len() {
            0 => return Err(RightsHeadRefused::Unsigned),
            64 => return Err(RightsHeadRefused::Release2x),
            _ => {}
        }
        let signature = sig::Signature::from_bytes(&self.signature).map_err(RightsHeadRefused::Signature)?;
        sig::verify(&sig::domain::RIGHTS_HEAD, fleet, keys, &self.head.canonical_bytes(), &signature)
            .map(|_| ())
            .map_err(RightsHeadRefused::Signature)
    }
}

/// The ledger: a journal and the view folded from it. **Single-owner** (`&mut self`); how it is
/// shared between a governor and its actuator is PR 4's question, and this type adds no lock.
pub struct RightsLedger {
    journal:  Arc<Journal>,
    view:     LedgerView,
    last_seq: Option<u64>,
    /// A change of rights was handed to the journal and its fate is not known: the view may lack a right that is on disk.
    in_doubt: bool,
}

impl RightsLedger {
    /// Open (or create) the ledger at `path`, folding every record already on disk.
    ///
    /// A record that does not decode is an error, not a skip — see the module docs.
    pub fn open(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let journal = Journal::open(path, STREAM)?;
        let mut view = LedgerView::default();
        let mut last_seq = None;
        // Fold from where the journal says it lives, not from the argument: the journal is the
        // truth about its own file, and this is the one path every build reads.
        for (i, bytes) in crate::agent::journal::read_journal(journal.path())?.into_iter().enumerate() {
            let ev: LedgerEvent = serde_fixint::from_slice(&bytes).map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("rights ledger record {i} does not decode: {e:?}"),
                )
            })?;
            view.apply(&ev);
            last_seq = Some(i as u64);
        }
        Ok(Self { journal, view, last_seq, in_doubt: false })
    }

    /// A ledger over a journal supplied by the test — how a stalled writer is arranged.
    #[cfg(test)]
    pub(crate) fn with_journal(journal: Arc<Journal>) -> Self {
        Self { journal, view: LedgerView::default(), last_seq: None, in_doubt: false }
    }

    /// The folded view.
    pub fn view(&self) -> &LedgerView {
        &self.view
    }

    /// **Persist, then apply.** The one place the view changes, and it changes only after the
    /// journal says `OnDisk`.
    async fn record(&mut self, ev: LedgerEvent) -> Result<Appended, LedgerRefusal> {
        let bytes = serde_fixint::to_vec(&ev).map_err(|e| LedgerRefusal::Encoding(format!("{e:?}")))?;
        // A refusal's record changes no right: whether it landed is not a doubt about what is allocated.
        let changes_rights = !matches!(ev, LedgerEvent::AdmissionRejected { .. });
        if changes_rights {
            self.settled()?;
            // Before the wait: a caller that stops waiting leaves the record's fate unknown too.
            self.in_doubt = true;
        }
        let appended = match self.journal.append(bytes).await {
            Ok(appended) => appended,
            Err(e) => {
                if changes_rights && e == JournalError::Saturated {
                    self.in_doubt = false; // never queued, so never written
                }
                return Err(LedgerRefusal::NotDurable(e));
            }
        };
        if appended.durability != LocalDurability::OnDisk {
            return Err(LedgerRefusal::NotDurable(JournalError::Failed(format!(
                "receipt was {:?}, not OnDisk",
                appended.durability
            ))));
        }
        self.view.apply(&ev);
        self.last_seq = Some(appended.seq);
        if changes_rights {
            self.in_doubt = false;
        }
        Ok(appended)
    }

    /// Allocate a right. Refused as [`Duplicate`](LedgerRefusal::Duplicate) if the same
    /// `(holder, term)` is live — a term is allocated once.
    pub async fn allocate(&mut self, right: Right) -> Result<Appended, LedgerRefusal> {
        self.settled()?;
        if self.view.live.contains_key(&right.key()) {
            return Err(LedgerRefusal::Duplicate { holder: right.holder, term: right.term });
        }
        self.record(LedgerEvent::Allocated(right)).await
    }

    /// Move a live right's units to another state.
    pub async fn transition(
        &mut self,
        holder: &PrincipalId,
        term: &TermId,
        to: RightState,
    ) -> Result<Appended, LedgerRefusal> {
        self.require_live(holder, term)?;
        self.record(LedgerEvent::StateChanged { holder: holder.clone(), term: term.clone(), to }).await
    }

    /// The holder gives the right up.
    pub async fn release(&mut self, holder: &PrincipalId, term: &TermId) -> Result<Appended, LedgerRefusal> {
        self.require_live(holder, term)?;
        self.record(LedgerEvent::Released { holder: holder.clone(), term: term.clone() }).await
    }

    /// The term ended, as observed by the caller at `at_ms`.
    pub async fn expire(
        &mut self,
        holder: &PrincipalId,
        term: &TermId,
        at_ms: u64,
    ) -> Result<Appended, LedgerRefusal> {
        self.require_live(holder, term)?;
        self.record(LedgerEvent::Expired { holder: holder.clone(), term: term.clone(), at_ms }).await
    }

    /// The allocator withdraws the right.
    pub async fn revoke(
        &mut self,
        holder: &PrincipalId,
        term: &TermId,
        by: &PrincipalId,
    ) -> Result<Appended, LedgerRefusal> {
        self.require_live(holder, term)?;
        self.record(LedgerEvent::Revoked { holder: holder.clone(), term: term.clone(), by: by.clone() })
            .await
    }

    /// May `holder` be admitted for `requested` units of `resource`? Pure: `Ok(available)` or
    /// `Err(available)`. Consumes nothing — capacity accounting is PR 4.
    pub fn may_admit(&self, holder: &PrincipalId, resource: &str, requested: u64) -> Result<u64, u64> {
        let available = self.view.held_units(holder, resource);
        if requested <= available { Ok(available) } else { Err(available) }
    }

    /// Admit, or **record the rejection** and refuse. A rejection that is not recorded is a silence,
    /// and a silence is indistinguishable from work that was never asked for.
    pub async fn admit(
        &mut self,
        holder: &PrincipalId,
        resource: &str,
        requested: u64,
    ) -> Result<u64, LedgerRefusal> {
        match self.may_admit(holder, resource, requested) {
            Ok(available) => Ok(available),
            Err(available) => {
                self.record(LedgerEvent::AdmissionRejected {
                    holder: holder.clone(),
                    resource: resource.to_string(),
                    requested,
                    available,
                })
                .await?;
                Err(LedgerRefusal::Rejected { requested, available })
            }
        }
    }

    /// The holder's head over the current view.
    pub fn head(&self, holder: &PrincipalId) -> RightsHead {
        RightsHead {
            holder: holder.clone(),
            seq: self.last_seq.unwrap_or(0),
            totals: self.view.totals(holder),
        }
    }

    fn settled(&self) -> Result<(), LedgerRefusal> {
        if self.in_doubt { Err(LedgerRefusal::Unsettled) } else { Ok(()) }
    }

    fn require_live(&self, holder: &PrincipalId, term: &TermId) -> Result<(), LedgerRefusal> {
        self.settled()?;
        if self.view.live.contains_key(&(holder.clone(), term.clone())) {
            Ok(())
        } else {
            Err(LedgerRefusal::Unknown { holder: holder.clone(), term: term.clone() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PrincipalId {
        PrincipalId::new(s).unwrap()
    }
    fn t(s: &str) -> TermId {
        TermId::new(s).unwrap()
    }
    fn right(holder: &str, term: &str, resource: &str, units: u64) -> Right {
        Right {
            holder: p(holder),
            resource: resource.into(),
            units,
            allocated_by: p("allocator"),
            term: t(term),
            state: RightState::Installing,
            valid_until_ms: u64::MAX,
        }
    }
    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rights-{name}-{}", fastrand::u64(..)));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("rights.log")
    }

    /// **The gate that matters, half one.** A holder that vanishes from discovery keeps its right.
    /// There is no method on this type that takes a peer set, so "vanishing" is not an operation the
    /// ledger can even be told about — and re-allocating the same term, which is what a reissue *is*,
    /// is refused while the right is live.
    #[tokio::test]
    async fn a_right_whose_holder_vanished_from_discovery_is_not_reissued() {
        let mut l = RightsLedger::open(temp("vanish")).unwrap();
        l.allocate(right("a", "term-1", "gpu-slots", 4)).await.expect("allocated");

        // The holder stops being heard. Nothing here observes that; nothing here can.
        assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 4);
        assert_eq!(
            l.allocate(right("a", "term-1", "gpu-slots", 4)).await.unwrap_err(),
            LedgerRefusal::Duplicate { holder: p("a"), term: t("term-1") },
            "the same term cannot be issued twice while it is live"
        );
        assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 4, "and the refused reissue changed nothing");
    }

    /// **Half two.** A right that is released, expired or revoked *is* reissuable — the units are
    /// free, and the term may be allocated again. A ledger that passed only half one would never free
    /// anything.
    #[tokio::test]
    async fn a_released_expired_or_revoked_right_is_reissuable() {
        for (label, retire) in [("release", 0u8), ("expire", 1), ("revoke", 2)] {
            let mut l = RightsLedger::open(temp(label)).unwrap();
            l.allocate(right("a", "term-1", "gpu-slots", 4)).await.expect("allocated");
            match retire {
                0 => l.release(&p("a"), &t("term-1")).await.expect("released"),
                1 => l.expire(&p("a"), &t("term-1"), 9_000).await.expect("expired"),
                _ => l.revoke(&p("a"), &t("term-1"), &p("allocator")).await.expect("revoked"),
            };
            assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 0, "{label}: the units are free");
            assert!(l.view().retired().contains(&(p("a"), t("term-1"))));
            l.allocate(right("a", "term-1", "gpu-slots", 4)).await.expect("reissued after {label}");
            assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 4, "{label}: reissued");
        }
    }

    /// **Persisted before acting.** A record that does not reach disk allocates nothing: the view is
    /// unchanged and the refusal carries the journal's own reason.
    #[tokio::test]
    async fn an_allocation_that_did_not_reach_disk_is_not_an_allocation() {
        let mut l = RightsLedger::with_journal(Journal::stalled("rights/journal"));
        assert_eq!(
            l.allocate(right("a", "term-1", "gpu-slots", 4)).await.unwrap_err(),
            LedgerRefusal::NotDurable(JournalError::DeliveryUnknown)
        );
        assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 0, "nothing was recorded, so nothing was done");
        assert_eq!(l.head(&p("a")).seq, 0);
    }

    /// **Units whose allocation is in doubt are not given out twice** (#1191). The disk answers late: the allocator is told
    /// `DeliveryUnknown`, and the record lands. Until the ledger is opened again and has read what is there, it changes nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn units_whose_allocation_is_in_doubt_are_not_given_out_twice() {
        use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
        let path = temp("doubt");
        let hold = Arc::new(AtomicU8::new(crate::agent::journal::HELD));
        let journal = Journal::open_with_held_sync(&path, STREAM, Arc::clone(&hold)).unwrap();
        journal.set_ack_timeout_ms(50);
        let mut l = RightsLedger::with_journal(Arc::clone(&journal));
        assert_eq!(l.allocate(right("a", "term-1", "gpu-slots", 4)).await.unwrap_err(), LedgerRefusal::NotDurable(JournalError::DeliveryUnknown));
        // The disk answers after all, and the allocator, told the first was not done, gives the units to another.
        hold.store(0, SeqCst);
        journal.set_ack_timeout_ms(5_000);
        assert_eq!(l.release(&p("a"), &t("term-1")).await, Err(LedgerRefusal::Unsettled), "not `Unknown`: it may be live");
        let second = l.allocate(right("b", "term-1", "gpu-slots", 4)).await;
        drop((l, journal));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let again = loop {
            match RightsLedger::open(&path) {
                Ok(l) => break l,
                Err(e) => assert!(std::time::Instant::now() < deadline, "{e}"),
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        };
        let held = (again.view().held_units(&p("a"), "gpu-slots"), again.view().held_units(&p("b"), "gpu-slots"));
        assert_eq!(held, (4, 0), "four units, given out once (the second answer was {second:?})");
        assert_eq!(second, Err(LedgerRefusal::Unsettled));
    }

    /// What puts it in doubt, and what does not: a queue that was full wrote nothing, and a refusal's own record changes no
    /// right, so neither stops the next allocation.
    #[tokio::test]
    async fn only_a_change_of_rights_whose_fate_is_unknown_stops_the_ledger() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        let stall = Arc::new(AtomicU32::new(1));
        let mut l = RightsLedger::with_journal(Journal::open_with_hooks(temp("doubt-kinds"), STREAM, None, Some(Arc::clone(&stall))).unwrap());
        let unknown = || LedgerRefusal::NotDurable(JournalError::DeliveryUnknown);
        assert_eq!(l.admit(&p("a"), "gpu-slots", 1).await, Err(unknown()), "the refusal's record is in doubt");
        l.allocate(right("a", "term-1", "gpu-slots", 4)).await.expect("no right is");
        stall.store(1, SeqCst);
        assert_eq!(l.transition(&p("a"), &t("term-1"), RightState::Serving).await, Err(unknown()));
        assert_eq!(l.allocate(right("b", "term-1", "gpu-slots", 1)).await, Err(LedgerRefusal::Unsettled));
        assert_eq!(l.admit(&p("a"), "gpu-slots", 5).await, Err(LedgerRefusal::Rejected { requested: 5, available: 4 }), "and a refusal is still recorded");
        assert_eq!(l.view().rejections(), 1);

        // A queue with no room.
        let mut full = RightsLedger::with_journal(Journal::full(STREAM));
        for _ in 0..2 {
            assert_eq!(full.allocate(right("a", "term-1", "gpu-slots", 4)).await, Err(LedgerRefusal::NotDurable(JournalError::Saturated)));
        }
    }

    /// An allocation whose caller stopped waiting is in doubt too: nobody heard its answer.
    #[tokio::test]
    async fn an_allocation_its_caller_dropped_is_in_doubt() {
        let mut l = RightsLedger::with_journal(Journal::stalled(STREAM));
        {
            let mut first = Box::pin(l.allocate(right("a", "term-1", "gpu-slots", 4)));
            let polled = std::future::poll_fn(|cx| std::task::Poll::Ready(first.as_mut().poll(cx).is_pending())).await;
            assert!(polled, "the premise: handed to the journal, and not answered");
        }
        assert_eq!(l.allocate(right("b", "term-1", "gpu-slots", 4)).await, Err(LedgerRefusal::Unsettled));
    }

    /// **`admission.rejected` beside the completions.** An over-request is refused *and recorded*,
    /// and the record survives a reopen.
    #[tokio::test]
    async fn an_over_request_is_recorded_as_a_rejection_beside_completions() {
        let path = temp("reject");
        let mut l = RightsLedger::open(&path).unwrap();
        l.allocate(right("a", "term-1", "gpu-slots", 5)).await.expect("allocated");

        assert_eq!(l.admit(&p("a"), "gpu-slots", 3).await, Ok(5), "within capacity");
        assert_eq!(
            l.admit(&p("a"), "gpu-slots", 6).await.unwrap_err(),
            LedgerRefusal::Rejected { requested: 6, available: 5 }
        );
        assert_eq!(l.view().rejections(), 1, "the refusal is a record, not a silence");

        drop(l);
        let reopened = RightsLedger::open(&path).unwrap();
        assert_eq!(reopened.view().rejections(), 1, "and it is on disk");
    }

    /// **Every state counts**, `Unknown` included.
    #[tokio::test]
    async fn units_are_counted_across_all_five_states() {
        let mut l = RightsLedger::open(temp("states")).unwrap();
        for (i, state) in ALL_STATES.iter().enumerate() {
            let term = format!("term-{i}");
            l.allocate(right("a", &term, "gpu-slots", 1)).await.expect("allocated");
            l.transition(&p("a"), &t(&term), *state).await.expect("moved");
        }
        assert_eq!(l.view().held_units(&p("a"), "gpu-slots"), 5, "one unit in each of five states");
        let by = l.view().units_by_state(&p("a"), "gpu-slots");
        assert_eq!(by.get(&RightState::Unknown), Some(&1), "unknown is a state, not a zero");
        assert_eq!(by.len(), 5);
    }

    /// The journal is the truth: reopening folds it back to the same view.
    #[tokio::test]
    async fn reopening_folds_the_journal_back_to_the_same_view() {
        let path = temp("reopen");
        let mut l = RightsLedger::open(&path).unwrap();
        l.allocate(right("a", "term-1", "gpu-slots", 4)).await.unwrap();
        l.allocate(right("a", "term-2", "gpu-slots", 2)).await.unwrap();
        l.allocate(right("b", "term-1", "disk-gb", 100)).await.unwrap();
        l.transition(&p("a"), &t("term-1"), RightState::Serving).await.unwrap();
        l.release(&p("a"), &t("term-2")).await.unwrap();
        let _ = l.admit(&p("b"), "disk-gb", 500).await;
        let before = l.view().clone();
        let head_before = l.head(&p("a"));
        drop(l);

        let reopened = RightsLedger::open(&path).unwrap();
        assert_eq!(reopened.view(), &before);
        assert_eq!(reopened.head(&p("a")), head_before, "the head reflects the same last event");
    }

    /// A journal the ledger cannot read fails the open rather than starting empty over a full file.
    #[tokio::test]
    async fn a_corrupt_journal_fails_closed_on_open() {
        let path = temp("corrupt");
        {
            let raw = Journal::open(&path, "test/journal").unwrap();
            raw.append(b"not a ledger event".to_vec()).await.unwrap();
        }
        let err = RightsLedger::open(&path).err().expect("must not open over undecodable records");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
    }

    /// The head is a claim over the live totals, sorted by resource, at the last recorded sequence.
    #[tokio::test]
    async fn the_head_carries_sorted_live_totals_at_the_last_sequence() {
        let mut l = RightsLedger::open(temp("head")).unwrap();
        l.allocate(right("a", "term-1", "gpu-slots", 4)).await.unwrap();
        l.allocate(right("a", "term-2", "disk-gb", 100)).await.unwrap();
        l.allocate(right("b", "term-1", "gpu-slots", 9)).await.unwrap();
        let h = l.head(&p("a"));
        assert_eq!(h.holder, p("a"));
        assert_eq!(h.seq, 2);
        assert_eq!(h.totals, vec![("disk-gb".to_string(), 100), ("gpu-slots".to_string(), 4)]);
        assert_ne!(h.canonical_bytes(), l.head(&p("b")).canonical_bytes());
    }

    /// **A published head is the holder's, for this fleet, or the refusal says what it is.** Before, it was a `bool`, and one key in
    /// two fleets proved in the one what it held in the other.
    #[cfg(feature = "tls")]
    #[test]
    fn a_published_head_is_refused_by_name() {
        use mycelium_core::sig::{FleetId, Refusal, SecretKey};
        let key = |seed| SecretKey::ed25519(&ed25519_dalek::SigningKey::from_bytes(&[seed; 32]));
        let (mine, other) = (key(1), key(2));
        let (here, elsewhere) = (FleetId::from_bytes([1; 32]).unwrap(), FleetId::from_bytes([2; 32]).unwrap());
        let head = RightsHead { holder: p("a"), seq: 3, totals: vec![("gpu-slots".into(), 4)] };
        let keys = [mine.public().clone()];
        // As a reader finds it, at the key of `a`.
        let read = |published: PublishedRightsHead| PublishedRightsHead::decode(&published.encode()).unwrap().verify(&p("a"), here, &keys);

        let good = head.clone().sign(&mine, here).unwrap();
        assert_eq!((good.signature.len(), read(good.clone())), (73, Ok(())));
        assert_eq!(read(head.clone().unsigned()), Err(RightsHeadRefused::Unsigned));
        assert_eq!(read(head.clone().sign(&mine, elsewhere).unwrap()), Err(RightsHeadRefused::Signature(Refusal::Signature)));
        assert!(matches!(read(head.clone().sign(&other, here).unwrap()), Err(RightsHeadRefused::Signature(_))));
        let more = RightsHead { totals: vec![("gpu-slots".into(), 40)], ..head.clone() };
        assert_eq!(read(PublishedRightsHead { head: more, ..good }), Err(RightsHeadRefused::Signature(Refusal::Signature)));
        let bs = RightsHead { holder: p("b"), ..head.clone() };
        assert_eq!(read(bs.sign(&mine, here).unwrap()), Err(RightsHeadRefused::AnotherHolder), "b's head, copied to a's key");
        assert_eq!(read(PublishedRightsHead { signature: vec![7; 64], head: head.clone() }), Err(RightsHeadRefused::Release2x));
        assert!(matches!(read(PublishedRightsHead { signature: vec![7; 65], head }), Err(RightsHeadRefused::Signature(_))));
    }
}
